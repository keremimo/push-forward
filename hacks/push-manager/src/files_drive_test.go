package main

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"maps"
	"mime/multipart"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"testing"

	"golang.org/x/sys/unix"
)

// A stick that is pulled out right after the answer: the image of a mounted
// drive is copied as it is on the disk, and read like a new drive.
// Run: make -C hacks/push-manager test-drives

func run(t *testing.T, name string, args ...string) {
	t.Helper()
	if out, err := exec.Command(name, args...).CombinedOutput(); err != nil {
		t.Fatalf("%s %v: %v %s", name, args, err, out)
	}
}

// useDrive: an empty drive at media/stick. Its image is img.
func useDrive(t *testing.T, img string) filesBox {
	kind := os.Getenv("PUSH_TEST_DRIVE")
	if kind == "" {
		t.Skip("no PUSH_TEST_DRIVE")
	}
	b := useFiles(t)
	if img == "" {
		img = b.at("img")
	}
	f, err := os.Create(img)
	if err != nil {
		t.Fatal(err)
	}
	if err := errors.Join(f.Truncate(64<<20), f.Close(), os.RemoveAll(b.at("media/stick")), os.Mkdir(b.at("media/stick"), 0o755)); err != nil {
		t.Fatal(err)
	}
	args := map[string][]string{"vfat": {img}, "ext4": {"-q", "-F", img}}[kind]
	run(t, "mkfs."+kind, args...)
	b.loop(kind, "rw", img, "media/stick")
	return b
}

func (b filesBox) loop(kind, how, img, to string) {
	b.Helper()
	run(b.T, "mount", "-t", kind, "-o", "loop,"+how, img, b.at(to))
	b.Cleanup(func() { _ = exec.Command("umount", "-d", b.at(to)).Run() })
}

// tree: each path with its text, or what is wrong with it.
func tree(top string) map[string]string {
	all := map[string]string{}
	_ = filepath.Walk(top, func(p string, fi os.FileInfo, err error) error {
		rel, _ := filepath.Rel(top, p)
		if rel == "lost+found" {
			return filepath.SkipDir
		}
		if err != nil {
			all[rel] = "BROKEN"
			return nil
		}
		if fi.IsDir() {
			all[rel] = "folder"
			return nil
		}
		text, err := os.ReadFile(p)
		all[rel] = string(text)
		if err != nil {
			all[rel] = "BROKEN"
		}
		return nil
	})
	return all
}

// pull gives the tree of the drive as it is on the disk now.
func (b filesBox) pull() map[string]string {
	b.Helper()
	img, err := os.ReadFile(b.at("img"))
	if err == nil {
		err = os.WriteFile(b.at("pulled.img"), img, 0o600)
	}
	if err == nil {
		err = os.MkdirAll(b.at("pulled"), 0o755)
	}
	if err != nil {
		b.Fatal(err)
	}
	if to := os.Getenv("PUSH_TEST_KEEP"); to != "" { // for fsck
		_ = os.WriteFile(filepath.Join(to, fmt.Sprintf("%d.img", unix.Getpid()*1000+keep)), img, 0o600)
		keep++
	}
	run(b.T, "mount", "-t", os.Getenv("PUSH_TEST_DRIVE"), "-o", "loop,rw", b.at("pulled.img"), b.at("pulled"))
	defer run(b.T, "umount", "-d", b.at("pulled"))
	return tree(b.at("pulled"))
}

var keep int

func short(s string) string { return fmt.Sprintf("%.6q", s) }

// safe: the pulled drive has what the mounted one shows.
func (b filesBox) safe(what string) {
	b.Helper()
	want, got := tree(b.at("media/stick")), b.pull()
	var bad []string
	for p := range maps.Keys(want) {
		if text, ok := got[p]; !ok {
			bad = append(bad, p+" is missing")
		} else if text != want[p] {
			bad = append(bad, fmt.Sprintf("%s is %s, not %s", p, short(text), short(want[p])))
		}
	}
	for p := range got {
		if _, ok := want[p]; !ok {
			bad = append(bad, p+" is still there")
		}
	}
	slices.Sort(bad)
	if len(bad) > 0 {
		b.Errorf("%s: %d of %d wrong: %s", what, len(bad), len(want), strings.Join(bad, ", "))
	}
}

func many(s string) string { return strings.Repeat(s, 20000) }

func (b filesBox) flush() {
	b.Helper()
	dir, err := os.Open(b.at("media/stick"))
	if err == nil {
		err = errors.Join(unix.Syncfs(int(dir.Fd())), dir.Close())
	}
	if err != nil {
		b.Fatal(err)
	}
}

func TestPulledAfterTheAnswer(t *testing.T) {
	for what, act := range map[string]func(b filesBox){
		"upload, new": func(b filesBox) {
			for i := range 8 {
				b.code("upload", 200)(b.upload("media/stick", fmt.Sprint("new", i), "", many("n")))
			}
		},
		"upload, new folders": func(b filesBox) {
			b.code("upload", 200)(b.upload("media/stick", "x", "one/two/x", many("n")))
		},
		"upload, replaced": func(b filesBox) {
			for i := range 8 {
				b.code("upload", 200)(b.upload("media/stick", fmt.Sprint("old", i), "", many("n")))
			}
		},
		"copy file":   func(b filesBox) { b.code("copy", 200)(b.copy("data/music/a.txt", "media/stick/a")) },
		"copy folder": func(b filesBox) { b.code("copy", 200)(b.copy("media/stick/set", "media/stick/set2")) },
		"rename file": func(b filesBox) {
			b.code("rename", 200)(b.rename("media/stick/old3", "media/stick/a long new name.wav"))
		},
		"move file":     func(b filesBox) { b.code("rename", 200)(b.rename("media/stick/old3", "media/stick/set/deep/moved")) },
		"rename folder": func(b filesBox) { b.code("rename", 200)(b.rename("media/stick/set", "media/stick/old/set")) },
		"delete file":   func(b filesBox) { b.code("delete", 200)(b.ask(handleDelete, "media/stick/old3", "", "", "")) },
		"delete folder": func(b filesBox) {
			b.code("delete", 200)(b.ask(handleDelete, "media/stick/set", "&recursive=true", "", ""))
		},
	} {
		t.Run(what, func(t *testing.T) {
			b := useDrive(t, "")
			for i := range 8 {
				b.write(fmt.Sprint("media/stick/old", i), many("o"))
				b.write(fmt.Sprint("media/stick/set/deep/", i), many("s"))
			}
			_ = os.Mkdir(b.at("media/stick/old"), 0o755)
			b.flush()
			b.safe("before") // the test itself
			act(b)
			b.safe("after")
		})
	}
}

// form: all files in one request.
func (b filesBox) form(dir string, names []string, text string) (int, string) {
	var body bytes.Buffer
	m := multipart.NewWriter(&body)
	for _, n := range names {
		f, _ := m.CreateFormFile(n, n)
		_, _ = io.WriteString(f, text)
	}
	m.Close()
	return b.ask(handleUpload, dir, "", m.FormDataContentType(), body.String())
}

// Pulled in the middle of a request, before its last sync: a file that was
// replaced is the old or the new one, whole.
func TestPulledBeforeTheAnswer(t *testing.T) {
	b := useDrive(t, "")
	var names []string
	for i := range 8 {
		names = append(names, fmt.Sprint("old", i))
		b.write("media/stick/"+names[i], many("o"))
	}
	b.flush()
	defer func(old func(*os.File) error) { saveDisk = old }(saveDisk)
	n := 0
	saveDisk = func(*os.File) error {
		n++
		got := b.pull()
		for _, name := range names {
			if got[name] != many("o") && got[name] != many("n") {
				t.Errorf("%s is %s", name, short(got[name]))
			}
		}
		return nil
	}
	b.code("form", 200)(b.form("media/stick", names, many("n")))
	if n != 1 {
		t.Errorf("%d syncs", n)
	}
}

// The disk fails when the data goes out, long after write() said yes.
// /small: a full disk under the image.
func TestDriveErrorIsTold(t *testing.T) {
	small := os.Getenv("PUSH_TEST_SMALL")
	if small == "" {
		t.Skip("no PUSH_TEST_SMALL")
	}
	defer os.Remove(small + "/img")
	b := useDrive(t, small+"/img")
	big := strings.Repeat("x", 1000000)
	bad := 0
	for i := range 12 {
		code, body := b.upload("media/stick", fmt.Sprint(i), "", big)
		if code != 200 {
			bad++
			if code != 500 || !strings.Contains(body, "The drive reported an error while saving") {
				t.Logf("%d %s", code, body) // the disk can also fail earlier
			}
		}
	}
	if bad == 0 {
		t.Error("12 MB on a disk of 4 MB, and no error")
	}
}

// No drive needed: data counts as another disk when there is no /data.
func TestOneSyncForEachRequest(t *testing.T) {
	b := useFiles(t)
	data, n := advancedRoot, 0
	defer func(old func(*os.File) error) { saveDisk = old }(saveDisk)
	saveDisk = func(*os.File) error { n++; return nil }
	fresh := func() {
		t.Helper()
		if err := os.RemoveAll(b.at("other")); err != nil {
			t.Fatal(err)
		}
		for _, p := range []string{"a", "o.txt", "tree/1", "tree/in/2"} {
			b.write("other/"+p, "x")
		}
	}
	all := func(want int) {
		t.Helper()
		for what, act := range map[string]func() (int, string){
			"form":   func() (int, string) { return b.form("other", []string{"a", "b", "c"}, "x") },
			"copy":   func() (int, string) { return b.copy("other/tree", "other/tree2") },
			"rename": func() (int, string) { return b.rename("other/o.txt", "other/o2") },
			"delete": func() (int, string) { return b.ask(handleDelete, "other/a", "", "", "") },
		} {
			fresh()
			n = 0
			b.code(what, 200)(act())
			if n != want {
				t.Errorf("%s: %d syncs, not %d", what, n, want)
			}
		}
	}
	all(0) // the disk of /data
	advancedRoot = b.at("none")
	all(1)
	saveDisk = func(*os.File) error { return syscall.EIO }
	for what, act := range map[string]func() (int, string){
		"form":        func() (int, string) { return b.form("other", []string{"a"}, "x") },
		"copy":        func() (int, string) { return b.copy("other/tree", "other/tree2") },
		"rename":      func() (int, string) { return b.rename("other/o.txt", "other/o2") },
		"delete":      func() (int, string) { return b.ask(handleDelete, "other/a", "", "", "") },
		"delete tree": func() (int, string) { return b.ask(handleDelete, "other/tree", "&recursive=true", "", "") },
	} {
		fresh()
		if code, body := act(); code != 500 || !strings.Contains(body, "The drive reported an error while saving") {
			t.Errorf("%s: %d %s", what, code, body)
		}
	}
	// The sync after the rename of a replaced file: its new name is there, its data maybe not
	saveDisk = func(*os.File) error { return nil }
	fresh()
	n = 0
	defer func(old func(*os.File) error) { syncFile = old }(syncFile)
	syncFile = func(f *os.File) error {
		if n++; n == 2 {
			return syscall.EIO
		}
		return f.Sync()
	}
	if code, body := b.upload("other", "o.txt", "", "2"); code != 500 || n != 2 || !strings.Contains(body, "The change may be lost or not complete") {
		t.Errorf("second sync: %d %s, %d syncs", code, body, n)
	}
	advancedRoot = data
}
