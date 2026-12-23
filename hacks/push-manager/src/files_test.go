package main

import (
	"archive/zip"
	"bytes"
	"errors"
	"fmt"
	"io"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"golang.org/x/sys/unix"
)

// filesBox: roots music, other and media (one drive "stick"), and a folder
// outside with a secret. All in the test's own folder.
type filesBox struct {
	*testing.T
	top string
}

func useFiles(t *testing.T) filesBox {
	b := filesBox{t, t.TempDir()}
	oldOps, oldConfig, oldMedia, oldAdvanced := fileOps, config, mediaRoot, advancedRoot
	t.Cleanup(func() { fileOps, config, mediaRoot, advancedRoot = oldOps, oldConfig, oldMedia, oldAdvanced })
	mediaRoot, advancedRoot = b.at("media"), b.at("data")
	config = HackConfig{AllowedRoots: []string{b.at("data/music"), b.at("other"), mediaRoot}}
	config.Settings.MaxUploadSizeMB = 1
	fileOps = NewFileOps(config.AllowedRoots, false)
	b.write("data/music/a.txt", "a")
	b.write("data/music/set/kick.wav", "kick")
	b.write("data/private.txt", "private")
	b.write("other/o.txt", "o")
	b.write("media/stick/song/s.wav", "s")
	b.write("outside/secret", "secret")
	b.write("outside/folder/deep", "deep")
	return b
}

func (b filesBox) at(p string) string { return filepath.Join(b.top, p) }

func (b filesBox) write(p, text string) {
	b.Helper()
	if err := errors.Join(os.MkdirAll(filepath.Dir(b.at(p)), 0o755), os.WriteFile(b.at(p), []byte(text), 0o644)); err != nil {
		b.Fatal(err)
	}
}

func (b filesBox) link(target, p string) {
	b.Helper()
	if err := os.Symlink(target, b.at(p)); err != nil {
		b.Fatal(err)
	}
}

// has: the text of a file. "-": nothing there.
func (b filesBox) has(p, want string) {
	b.Helper()
	got, err := os.ReadFile(b.at(p))
	if err != nil {
		got = []byte("-")
	}
	if string(got) != want {
		b.Errorf("%s: %q, not %q (%v)", p, got, want, err)
	}
}

// same: nothing outside changed, no leftover anywhere.
func (b filesBox) same() {
	b.Helper()
	b.has("outside/secret", "secret")
	b.has("outside/folder/deep", "deep")
	n := 0
	_ = filepath.Walk(b.at("outside"), func(string, os.FileInfo, error) error { n++; return nil })
	if n != 4 {
		b.Errorf("outside has %d entries, not 4", n)
	}
	_ = filepath.Walk(b.top, func(p string, _ os.FileInfo, _ error) error {
		if strings.HasPrefix(filepath.Base(p), ".push-upload-") {
			b.Errorf("left over: %s", p)
		}
		return nil
	})
}

func (b filesBox) ask(h http.HandlerFunc, path, more, ctype, body string) (int, string) {
	r := httptest.NewRequest("POST", "/x?path="+url.QueryEscape(b.at(path))+more, strings.NewReader(body))
	r.Header.Set("Content-Type", ctype)
	w := httptest.NewRecorder()
	h(w, r)
	return w.Code, w.Body.String()
}

func (b filesBox) upload(dir, name, rel, text string) (int, string) {
	var body bytes.Buffer
	m := multipart.NewWriter(&body)
	f, _ := m.CreateFormFile("file", name)
	_, _ = io.WriteString(f, text)
	if rel != "" {
		_ = m.WriteField("relativePath", rel)
	}
	m.Close()
	return b.ask(handleUpload, dir, "", m.FormDataContentType(), body.String())
}

func (b filesBox) two(h http.HandlerFunc, k1, p1, k2, p2 string) (int, string) {
	return b.ask(h, "", "", "application/json", fmt.Sprintf(`{%q:%q,%q:%q}`, k1, b.at(p1), k2, b.at(p2)))
}
func (b filesBox) copy(src, dst string) (int, string) {
	return b.two(handleCopy, "src", src, "dst", dst)
}
func (b filesBox) rename(old, new string) (int, string) {
	return b.two(handleRename, "old", old, "new", new)
}

func (b filesBox) code(what string, want int) func(int, string) {
	b.Helper()
	return func(got int, body string) {
		b.Helper()
		if got != want {
			b.Errorf("%s: %d, not %d: %s", what, got, want, body)
		}
	}
}

// G1
func TestLinksOutRefused(t *testing.T) {
	b := useFiles(t)
	b.link(b.at("outside"), "data/music/out")
	b.link("../../outside", "data/music/rel")
	b.link(b.at("outside/secret"), "data/music/file")
	b.link(b.at("data"), "data/music/up")
	const says = "leads out of the folders"
	for _, l := range []string{"out", "rel"} {
		p := "data/music/" + l
		for what, got := range map[string]func() (int, string){
			"list":            func() (int, string) { return b.ask(handleList, p, "", "", "") },
			"list, advanced":  func() (int, string) { return b.ask(handleList, p, "&advanced=1", "", "") },
			"list deep":       func() (int, string) { return b.ask(handleList, p+"/folder", "", "", "") },
			"download":        func() (int, string) { return b.ask(handleDownload, p+"/secret", "", "", "") },
			"download, adv.":  func() (int, string) { return b.ask(handleDownload, p+"/secret", "&advanced=1", "", "") },
			"ZIP":             func() (int, string) { return b.ask(handleDownload, p, "", "", "") },
			"upload":          func() (int, string) { return b.upload(p, "secret", "", "x") },
			"upload, folders": func() (int, string) { return b.upload("data/music", "x", l+"/new/x", "x") },
			"delete":          func() (int, string) { return b.ask(handleDelete, p+"/secret", "", "", "") },
			"delete all":      func() (int, string) { return b.ask(handleDelete, p+"/folder", "&recursive=true", "", "") },
			"copy from":       func() (int, string) { return b.copy(p+"/secret", "data/music/got") },
			"copy to":         func() (int, string) { return b.copy("data/music/a.txt", p+"/new") },
			"rename from":     func() (int, string) { return b.rename(p+"/secret", "data/music/got") },
			"rename to":       func() (int, string) { return b.rename("data/music/a.txt", p+"/new") },
		} {
			if code, body := got(); code != 403 || !strings.Contains(body, says) {
				t.Errorf("%s %s: %d %s", l, what, code, body)
			}
		}
	}
	if code, body := b.ask(handleDownload, "data/music/file", "", "", ""); code != 403 || !strings.Contains(body, says) {
		t.Errorf("file: %d %s", code, body)
	}
	b.code("up", 403)(b.ask(handleList, "data/music/up", "", "", ""))
	b.code("up, advanced", 200)(b.ask(handleList, "data/music/up", "&advanced=1", "", ""))
	b.code("ZIP of up, advanced", 403)(b.ask(handleDownload, "data/music/up", "&advanced=1", "", ""))
	b.has("data/music/a.txt", "a")
	b.has("data/music/got", "-")
	b.same()
}

// The link itself goes, never its target.
func TestDeleteAndRenameTakeTheLink(t *testing.T) {
	b := useFiles(t)
	for i, target := range []string{b.at("outside"), b.at("outside/secret"), b.at("nowhere"), b.at("media/stick")} {
		for _, more := range []string{"", "&recursive=true"} {
			b.link(target, "data/music/l")
			b.code("rename", 200)(b.rename("data/music/l", "data/music/l2"))
			b.code(fmt.Sprint("delete ", i, more), 200)(b.ask(handleDelete, "data/music/l2", more, "", ""))
			if _, err := os.Lstat(b.at("data/music/l2")); err == nil {
				t.Errorf("%d%s: still there", i, more)
			}
		}
	}
	b.link(b.at("outside"), "data/music/set/in")
	b.code("tree with a link", 200)(b.ask(handleDelete, "data/music/set", "&recursive=true", "", ""))
	b.has("data/music/set/kick.wav", "-")
	b.has("media/stick/song/s.wav", "s")
	b.same()
}

// A name that is a link: a new file does not go through it.
func TestWriteOverLink(t *testing.T) {
	b := useFiles(t)
	b.link(b.at("outside/secret"), "data/music/l")
	b.code("copy", 500)(b.copy("data/music/a.txt", "data/music/l"))
	b.code("rename", 500)(b.rename("data/music/a.txt", "data/music/l"))
	b.link(b.at("outside/not-yet"), "data/music/broken")
	b.code("copy", 500)(b.copy("data/music/a.txt", "data/music/broken"))
	b.code("rename", 500)(b.rename("data/music/a.txt", "data/music/broken"))
	b.code("upload", 200)(b.upload("data/music", "l", "", "new"))
	b.has("data/music/l", "new")
	b.has("data/music/a.txt", "a")
	b.same()
}

func TestLinksInTrees(t *testing.T) {
	b := useFiles(t)
	b.link(b.at("other/o.txt"), "data/music/set/good")
	b.code("copy with a good link", 200)(b.copy("data/music/set", "data/music/set2"))
	b.has("data/music/set2/good", "o")
	b.has("data/music/set2/kick.wav", "kick")
	for name, target := range map[string]string{"secret": "outside/secret", "folder": "outside/folder", "own": "other", "gone": "nowhere"} {
		b.link(b.at(target), "data/music/set/z")
		if code, body := b.copy("data/music/set", "data/music/set3"); code == 200 || !strings.Contains(body, "z") {
			t.Errorf("copy with %s: %d %s", name, code, body)
		}
		b.has("data/music/set3/kick.wav", "-") // before it writes
		code, body := b.ask(handleDownload, "data/music/set", "", "", "")
		z, err := zip.NewReader(strings.NewReader(body), int64(len(body)))
		if code != 200 || err != nil {
			t.Fatalf("ZIP with %s: %d %v", name, code, err)
		}
		var names []string
		for _, f := range z.File {
			names = append(names, f.Name)
		}
		if !slices.Equal(names, []string{"good", "kick.wav"}) {
			t.Errorf("ZIP with %s: %v", name, names)
		}
		os.Remove(b.at("data/music/set/z"))
	}
	b.same()
}

func TestLinksBetweenRootsWork(t *testing.T) {
	b := useFiles(t)
	b.link(b.at("other"), "data/music/l")
	b.link("../media/stick", "other/stick")
	b.code("list", 200)(b.ask(handleList, "data/music/l", "", "", ""))
	if code, body := b.ask(handleDownload, "data/music/l/o.txt", "", "", ""); code != 200 || body != "o" {
		t.Errorf("%d %s", code, body)
	}
	b.code("upload", 200)(b.upload("data/music/l", "x", "new/deep/x", "x"))
	b.has("other/new/deep/x", "x")
	b.code("copy", 200)(b.copy("data/music/a.txt", "data/music/l/stick/song/a"))
	b.has("media/stick/song/a", "a")
	b.code("rename across roots", 200)(b.rename("data/music/a.txt", "other/a2"))
	b.has("other/a2", "a")
	b.code("delete", 200)(b.ask(handleDelete, "data/music/l/o.txt", "", "", ""))
	b.has("other/o.txt", "-")
	// a root that is a link itself
	b.link(b.at("other"), "root")
	fileOps = NewFileOps([]string{b.at("root")}, false)
	b.code("list", 200)(b.ask(handleList, "root/new", "", "", ""))
	b.code("delete root", 500)(b.ask(handleDelete, "root", "&recursive=true", "", ""))
	b.has("other/a2", "a")
	b.same()
}

// Somebody swaps a folder and a link while all actions run.
func TestSwapWhileInUse(t *testing.T) {
	b := useFiles(t)
	_ = os.Mkdir(b.at("data/music/swap"), 0o755)
	b.link(b.at("outside"), "data/music/away")
	stop, done := make(chan bool), make(chan bool)
	go func() {
		defer close(done)
		for {
			select {
			case <-stop:
				return
			default:
			}
			// both names are always there: else an upload makes the folder and we hang
			if err := unix.Renameat2(unix.AT_FDCWD, b.at("data/music/swap"), unix.AT_FDCWD, b.at("data/music/away"), unix.RENAME_EXCHANGE); err != nil {
				t.Error(err)
				return
			}
			time.Sleep(20 * time.Microsecond)
		}
	}()
	for end := time.Now().Add(3 * time.Second); time.Now().Before(end); {
		b.upload("data/music", "x", "swap/new/x", "x")
		b.upload("data/music/swap", "secret", "", "x")
		b.copy("data/music/a.txt", "data/music/swap/copy")
		b.ask(handleDelete, "data/music/swap/folder", "&recursive=true", "", "")
		b.ask(handleDelete, "data/music/swap/secret", "", "", "")
		b.rename("data/music/swap/folder", "data/music/taken")
		for _, h := range []http.HandlerFunc{handleDownload, handleList} {
			if code, body := b.ask(h, "data/music/swap", "", "", ""); code == 200 && strings.Contains(body, "deep") {
				t.Fatalf("read outside: %s", body)
			}
		}
		if _, body := b.ask(handleDownload, "data/music/swap/secret", "", "", ""); body == "secret" {
			t.Fatal("read outside")
		}
	}
	close(stop)
	<-done
	b.same()
}

// G2
func TestTemporaryNameIsFree(t *testing.T) {
	b := useFiles(t)
	b.write("data/music/up.tmp", "mine")
	b.write("data/music/copy.tmp", "mine")
	b.link(b.at("outside/secret"), "data/music/evil.tmp")
	b.code("upload", 200)(b.upload("data/music", "up", "", "x"))
	b.code("upload", 200)(b.upload("data/music", "evil", "", "x"))
	b.code("copy", 200)(b.copy("data/music/a.txt", "data/music/copy"))
	b.has("data/music/up.tmp", "mine")
	b.has("data/music/copy.tmp", "mine")
	b.has("data/music/evil", "x")
	if fi, err := os.Stat(b.at("data/music/up")); err != nil || fi.Mode() != 0o644 {
		t.Errorf("%v %v", fi.Mode(), err)
	}
	_ = os.Mkdir(b.at("data/music/dir"), 0o755)
	b.code("upload over a folder", 500)(b.upload("data/music", "dir", "", "x"))
	b.same()
}

// G3
func TestRootsAndDrivesStay(t *testing.T) {
	b := useFiles(t)
	_ = os.Mkdir(b.at("media/empty"), 0o755)
	b.link(b.at("media"), "data/music/drives")
	for _, p := range []string{"data/music", "other", "media", "media/stick", "media/empty", "media/x/../stick", "data/music/drives/stick"} {
		b.code("delete "+p, 500)(b.ask(handleDelete, p, "", "", ""))
		b.code("delete all "+p, 500)(b.ask(handleDelete, p, "&recursive=true", "", ""))
		b.code("rename "+p, 500)(b.rename(p, "other/new"))
	}
	raw := httptest.NewRequest("DELETE", "/x?recursive=true&path="+url.QueryEscape(b.at("media")+"//stick/."), nil)
	w := httptest.NewRecorder()
	handleDelete(w, raw)
	b.code("raw", 500)(w.Code, w.Body.String())
	b.has("media/stick/song/s.wav", "s")
	b.has("data/music/a.txt", "a")
	b.has("other/o.txt", "o")

	// Files tab: DELETE pressed twice on the drive
	fp := &FilePanel{entries: []filePanelEntry{{name: "stick", path: b.at("media/stick"), isDir: true, isUSB: true}}}
	fp.mu.Lock()
	fp.deleteEntry()
	fp.deleteEntry()
	fp.mu.Unlock()
	until(t, "answer", func() bool {
		fp.mu.Lock()
		defer fp.mu.Unlock()
		return strings.HasPrefix(fp.status, "Delete error: ")
	})
	b.has("media/stick/song/s.wav", "s")
	b.code("folder on the drive", 200)(b.ask(handleDelete, "media/stick/song", "&recursive=true", "", ""))
	b.has("media/stick/song/s.wav", "-")
}

// G4: longer than the server's limit while data comes. No data: ends.
func TestSlowUpload(t *testing.T) {
	b := useFiles(t)
	defer func(d time.Duration) { filesStall = d }(filesStall)
	filesStall = 400 * time.Millisecond
	srv := httptest.NewUnstartedServer(http.HandlerFunc(handleUpload))
	srv.Config.ReadTimeout, srv.Config.WriteTimeout = 300*time.Millisecond, 300*time.Millisecond // as core/httpx, but short
	srv.Start()
	defer srv.Close()
	var body bytes.Buffer
	m := multipart.NewWriter(&body)
	f, _ := m.CreateFormFile("file", "slow")
	_, _ = f.Write(bytes.Repeat([]byte("x"), 1000))
	m.Close()
	send := func(parts int) (int, error) {
		pr, pw := io.Pipe()
		go func() {
			step := body.Len()/10 + 1
			for i := range parts {
				_, _ = pw.Write(body.Bytes()[i*step : min((i+1)*step, body.Len())])
				time.Sleep(100 * time.Millisecond)
			}
			if parts == 10 {
				pw.Close()
			}
		}()
		defer pr.Close()
		res, err := http.Post(srv.URL+"/?path="+url.QueryEscape(b.at("data/music")), m.FormDataContentType(), pr)
		if err != nil {
			return 0, err
		}
		defer res.Body.Close()
		return res.StatusCode, nil
	}
	if code, err := send(10); code != 200 {
		t.Errorf("slow: %d %v", code, err)
	}
	b.has("data/music/slow", strings.Repeat("x", 1000))
	os.Remove(b.at("data/music/slow"))
	start := time.Now()
	if code, err := send(5); code == 200 || time.Since(start) > 3*time.Second {
		t.Errorf("stalled: %d %v after %v", code, err, time.Since(start))
	}
	b.has("data/music/slow", "-")
}

// G5. Needs root: run in a container.
func TestNewFoldersHaveTheOwner(t *testing.T) {
	if os.Getuid() != 0 {
		t.Skip("not root")
	}
	b := useFiles(t)
	defer syscall.Umask(syscall.Umask(0o077))
	if err := os.Chown(b.at("data/music/set"), 1234, 1235); err != nil {
		t.Fatal(err)
	}
	b.code("upload", 200)(b.upload("data/music", "x", "set/one/two/x", "x"))
	b.code("copy", 200)(b.copy("data/music/a.txt", "data/music/set/three/a"))
	b.write("other/tree/in/f", "f")
	b.code("copy tree", 200)(b.copy("other/tree", "data/music/set/tree"))
	for p, mode := range map[string]os.FileMode{"one": 0o755, "one/two": 0o755, "one/two/x": 0o644, "three": 0o755, "three/a": 0o644,
		"tree": 0o700, "tree/in": 0o700, "tree/in/f": 0o644} {
		fi, err := os.Stat(b.at("data/music/set/" + p))
		if err != nil {
			t.Error(err)
			continue
		}
		if st := fi.Sys().(*syscall.Stat_t); st.Uid != 1234 || st.Gid != 1235 || fi.Mode().Perm() != mode {
			t.Errorf("%s: %d:%d %v", p, st.Uid, st.Gid, fi.Mode())
		}
	}
}

func TestCopyIntoItselfEnds(t *testing.T) {
	b := useFiles(t)
	b.code("copy", 200)(b.copy("data/music/set", "data/music/set/in"))
	b.has("data/music/set/in/kick.wav", "kick")
	b.has("data/music/set/in/in/kick.wav", "-")
}

func TestPipeIsRefused(t *testing.T) {
	b := useFiles(t)
	if err := syscall.Mkfifo(b.at("data/music/pipe"), 0o644); err != nil {
		t.Fatal(err)
	}
	b.code("download", 403)(b.ask(handleDownload, "data/music/pipe", "", "", ""))
	b.code("copy", 403)(b.copy("data/music/pipe", "data/music/p2"))
}

// mount: only in a container that says so (PUSH_TEST_MOUNTS=1, SYS_ADMIN).
func (b filesBox) mount(from, to, kind string, flags uintptr) {
	b.Helper()
	if err := errors.Join(os.MkdirAll(b.at(to), 0o755), unix.Mount(from, b.at(to), kind, flags, "")); err != nil {
		b.Fatal(err)
	}
	b.Cleanup(func() { _ = unix.Unmount(b.at(to), unix.MNT_DETACH) })
}

func TestOtherDiskInFolderStays(t *testing.T) {
	if os.Getenv("PUSH_TEST_MOUNTS") != "1" {
		t.Skip("no PUSH_TEST_MOUNTS")
	}
	for _, kind := range []string{"tmpfs", "bind"} { // bind: same st_dev
		b := useFiles(t)
		b.write("elsewhere/x", "x")
		mount := func(to string) {
			if kind == "bind" {
				b.mount(b.at("elsewhere"), to, "", unix.MS_BIND)
			} else {
				b.mount("tmpfs", to, "tmpfs", 0)
			}
			b.write(to+"/disk", "disk")
		}
		mount("data/music/usb")
		mount("data/music/f/deep/usb")
		b.write("data/music/f/a", "a")
		b.write("data/music/f/z", "z")
		for _, p := range []string{"data/music/usb", "data/music/f", "data/music/f/deep", "data/music/f/deep/usb"} {
			for _, more := range []string{"&recursive=true", ""} {
				code, body := b.ask(handleDelete, p, more, "", "")
				if code != 409 && more != "" || code == 200 || code == 409 && (!strings.Contains(body, "Another disk is mounted") || !strings.Contains(body, "Nothing was deleted")) {
					t.Errorf("%s: %s%s: %d %s", kind, p, more, code, body)
				}
			}
		}
		b.has("data/music/usb/disk", "disk")
		b.has("data/music/f/deep/usb/disk", "disk")
		b.has("data/music/f/a", "a")
		b.has("data/music/f/z", "z")
		// on the other disk itself all is as always
		b.write("data/music/usb/d/x", "x")
		b.code(kind+": folder on it", 200)(b.ask(handleDelete, "data/music/usb/d", "&recursive=true", "", ""))
		// rename and copy lose nothing
		b.code(kind+": rename the disk", 500)(b.rename("data/music/usb", "data/music/usb2"))
		b.code(kind+": copy", 200)(b.copy("data/music/f", "data/music/copy"))
		b.has("data/music/copy/deep/usb/disk", "disk")
		b.code(kind+": rename the folder", 200)(b.rename("data/music/f", "data/music/g"))
		b.has("data/music/g/deep/usb/disk", "disk")
		b.code(kind+": copied folder", 200)(b.ask(handleDelete, "data/music/copy", "&recursive=true", "", ""))
		b.has("data/music/g/deep/usb/disk", "disk")
		b.code(kind+": back, for the cleanup", 200)(b.rename("data/music/g", "data/music/f"))
		b.same()
	}
}

// A link swapped in on one drive cannot lead to another drive.
func TestSwapStaysOnTheDrive(t *testing.T) {
	for _, c := range [][2]string{{"..", "stick"}, {"../stick", "song"}} {
		b := useFiles(t)
		b.write("media/bad/l/x", "x")
		b.link(c[0], "media/bad/away")
		stop, done := make(chan bool), make(chan bool)
		go func() {
			defer close(done)
			for {
				select {
				case <-stop:
					return
				default:
				}
				if err := unix.Renameat2(unix.AT_FDCWD, b.at("media/bad/l"), unix.AT_FDCWD, b.at("media/bad/away"), unix.RENAME_EXCHANGE); err != nil {
					t.Error(err)
					return
				}
				time.Sleep(20 * time.Microsecond)
			}
		}()
		p := "media/bad/l/" + c[1]
		for end := time.Now().Add(2 * time.Second); time.Now().Before(end); {
			// a look while the link is there finds the real folder on stick: allowed.
			// Only a path found on "bad" must stay there.
			if q, err := fileOps.look(b.at(p), false, false); err == nil {
				if strings.HasPrefix(filepath.Join(q.Name(), q.rel), b.at("media/bad")+"/") {
					_ = q.RemoveAll(q.rel)
				}
				q.Close()
			}
			if c[0] == ".." {
				b.ask(handleDelete, p, "&recursive=true", "", "")
			}
		}
		close(stop)
		<-done
		b.has("media/stick/song/s.wav", "s")
	}
}

func TestPlainFileBesideDrives(t *testing.T) {
	b := useFiles(t)
	b.write("media/lost", "x")
	b.write("media/lost2", "x")
	b.code("delete", 200)(b.ask(handleDelete, "media/lost", "", "", ""))
	b.code("delete all", 200)(b.ask(handleDelete, "media/lost2", "&recursive=true", "", ""))
	b.has("media/lost", "-")
	b.has("media/lost2", "-")
}

func TestReplacedFileIsSynced(t *testing.T) {
	b := useFiles(t)
	n := 0
	defer func(old func(*os.File) error) { syncFile = old }(syncFile)
	syncFile = func(f *os.File) error { n++; return f.Sync() }
	b.code("new", 200)(b.upload("data/music", "new", "", "1"))
	b.code("copy", 200)(b.copy("data/music/set", "data/music/set2"))
	if n != 0 {
		t.Errorf("new files: %d", n)
	}
	b.code("replace", 200)(b.upload("data/music", "new", "", "2"))
	if n != 1 {
		t.Errorf("replaced: %d", n)
	}
	syncFile = func(*os.File) error { return syscall.EIO }
	b.code("disk fails", 500)(b.upload("data/music", "new", "", "3"))
	b.has("data/music/new", "2")
	b.same()
}

func TestFolderWithARootStays(t *testing.T) {
	b := useFiles(t)
	b.write("data/music/up/root/x", "x")
	fileOps = NewFileOps(append(config.AllowedRoots, b.at("data/music/up/root")), false)
	b.code("delete", 500)(b.ask(handleDelete, "data/music/up", "&recursive=true", "", ""))
	b.code("rename", 500)(b.rename("data/music/up", "data/music/down"))
	b.has("data/music/up/root/x", "x")
}

// The name came after the look: renameNew itself must refuse.
func TestRenameNewNeverReplaces(t *testing.T) {
	b := useFiles(t)
	from, err := fileOps.look(b.at("data/music/a.txt"), false, false)
	if err != nil {
		t.Fatal(err)
	}
	defer from.Close()
	to, err := fileOps.look(b.at("other/o.txt"), false, false)
	if err != nil {
		t.Fatal(err)
	}
	defer to.Close()
	if err := renameNew(from, from.rel, to, to.rel); !errors.Is(err, os.ErrExist) {
		t.Errorf("rename: %v", err)
	}
	if err := to.put(to.rel, strings.NewReader("new"), fileOwner{os.Getuid(), os.Getgid()}, false); !errors.Is(err, os.ErrExist) {
		t.Errorf("put: %v", err)
	}
	b.has("data/music/a.txt", "a")
	b.has("other/o.txt", "o")
	b.same()
}

func TestUploadLimit(t *testing.T) {
	b := useFiles(t)
	b.code("too big", 400)(b.upload("data/music", "big", "", strings.Repeat("x", 1<<20)))
	b.has("data/music/big", "-")
	b.code("fits", 200)(b.upload("data/music", "big", "", strings.Repeat("x", 1<<20-1000)))
}

func TestReadOnlyChangesNothing(t *testing.T) {
	b := useFiles(t)
	config.Settings.ReadOnly = true
	b.code("delete", 403)(b.ask(handleDelete, "data/music/a.txt", "", "", ""))
	b.code("delete all", 403)(b.ask(handleDelete, "data/music/set", "&recursive=true", "", ""))
	b.code("upload", 403)(b.upload("data/music", "x", "", "x"))
	b.code("copy", 403)(b.copy("data/music/a.txt", "data/music/x"))
	b.code("rename", 403)(b.rename("data/music/a.txt", "data/music/x"))
	b.has("data/music/a.txt", "a")
	b.has("data/music/set/kick.wav", "kick")
	b.has("data/music/x", "-")
}

// A root that is not there is no link that leads out.
func TestMissingRootIsNotFound(t *testing.T) {
	b := useFiles(t)
	config.AllowedRoots = append([]string{b.at("gone/root")}, config.AllowedRoots...)
	fileOps = NewFileOps(config.AllowedRoots, false)
	b.link(b.at("gone/root/x"), "data/music/later")
	b.link(b.at("gone"), "data/music/above")
	b.link(b.at("outside"), "data/music/out")
	w := httptest.NewRecorder()
	handleList(w, httptest.NewRequest("GET", "/api/list", nil))
	b.code("list without a path", 404)(w.Code, w.Body.String())
	for _, more := range []string{"", "&advanced=1"} {
		for _, p := range []string{"gone/root", "gone/root/x/y", "data/music/later", "media/gone", "media/gone/x"} {
			b.code("list "+p, 404)(b.ask(handleList, p, more, "", ""))
			b.code("download "+p, 404)(b.ask(handleDownload, p, more, "", ""))
		}
		b.code("list out", 403)(b.ask(handleList, "data/music/out/none", more, "", ""))
	}
	b.code("copy", 404)(b.copy("gone/root/x", "other/x"))
	b.code("rename", 404)(b.rename("gone/root/x", "other/x"))
	if err := os.MkdirAll(b.at("gone"), 0o755); err != nil {
		t.Fatal(err)
	}
	b.code("above a missing root", 403)(b.ask(handleList, "data/music/above", "", "", ""))
	b.code("list, parent there", 404)(b.ask(handleList, "gone/root/x", "", "", ""))
	b.same()
}

func TestSocketIsNoPlainFile(t *testing.T) {
	b := useFiles(t)
	fd, err := unix.Socket(unix.AF_UNIX, unix.SOCK_STREAM, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer unix.Close(fd)
	t.Chdir(b.at("data/music/set")) // the path of a socket is short
	if err := unix.Bind(fd, &unix.SockaddrUnix{Name: "a.sock"}); err != nil {
		t.Fatal(err)
	}
	if code, body := b.ask(handleDownload, "data/music/set/a.sock", "", "", ""); code != 403 || !strings.Contains(body, errNotPlain.Error()) {
		t.Errorf("%d %s", code, body)
	}
	b.code("copy", 403)(b.copy("data/music/set", "data/music/set2"))
	b.has("data/music/set2/kick.wav", "-")
	_, body := b.ask(handleDownload, "data/music/set", "", "", "")
	z, err := zip.NewReader(strings.NewReader(body), int64(len(body)))
	if err != nil || len(z.File) != 1 || z.File[0].Name != "kick.wav" {
		t.Errorf("ZIP: %v %+v", err, z)
	}
}

func TestFolderBitsStay(t *testing.T) {
	b := useFiles(t)
	b.write("data/music/tree/sticky/x", "x")
	b.write("data/music/tree/suid/x", "x")
	if err := errors.Join(os.Chmod(b.at("data/music/tree/sticky"), 0o777|os.ModeSticky), os.Chmod(b.at("data/music/tree/suid"), 0o755|os.ModeSetuid),
		os.Mkdir(b.at("other/group"), 0o755), os.Chmod(b.at("other/group"), 0o755|os.ModeSetgid)); err != nil {
		t.Fatal(err)
	}
	b.code("copy", 200)(b.copy("data/music/tree", "data/music/tree2"))
	b.code("copy", 200)(b.copy("data/music/tree", "other/group/tree"))
	b.code("upload", 200)(b.upload("other/group", "x", "one/two/x", "x"))
	for p, want := range map[string]os.FileMode{"data/music/tree2/sticky": 0o777 | os.ModeSticky, "data/music/tree2/suid": 0o755, "data/music/tree2": 0o755,
		"other/group/tree/sticky": 0o777 | os.ModeSticky | os.ModeSetgid, "other/group/tree/suid": 0o755 | os.ModeSetgid,
		"other/group/one": 0o755 | os.ModeSetgid, "other/group/one/two": 0o755 | os.ModeSetgid, "other/group/one/two/x": 0o644} {
		fi, err := os.Stat(b.at(p))
		if err != nil {
			t.Error(err)
		} else if fi.Mode()&^os.ModeDir != want {
			t.Errorf("%s: %v, not %v", p, fi.Mode(), want)
		}
	}
}

// Many make the same new folders at once: each one is seen finished only.
// Owner needs root: run in a container.
func TestSameNewFoldersAtOnce(t *testing.T) {
	if os.Getuid() != 0 {
		t.Skip("not root")
	}
	b := useFiles(t)
	if err := errors.Join(os.Chown(b.at("data/music/set"), 1234, 1235), os.Chmod(b.at("data/music/set"), 0o755|os.ModeSetgid)); err != nil {
		t.Fatal(err)
	}
	b.write("other/tree/in/f", "f")
	for round := range 300 {
		top := fmt.Sprintf("data/music/set/%d", round)
		var all sync.WaitGroup
		for client := range 4 {
			all.Go(func() {
				b.code("upload", 200)(b.upload("data/music/set", "x", fmt.Sprintf("%d/up/deep/x%d", round, client), "x"))
			})
			all.Go(func() {
				b.code("copy", 200)(b.copy("data/music/a.txt", fmt.Sprintf("%s/up/deep/c%d", top, client)))
			})
		}
		// the top folder of a copy, and an upload into it
		all.Go(func() { b.copy("other/tree", top+"/tree") }) // 500 if the upload was first
		all.Go(func() { b.code("upload", 200)(b.upload(top+"/tree", "x", "in/x", "x")) })
		all.Wait()
		err := filepath.Walk(b.at(top), func(p string, fi os.FileInfo, err error) error {
			if err != nil {
				return err
			}
			want := os.FileMode(0o644)
			if fi.IsDir() {
				want = 0o755 | os.ModeDir | os.ModeSetgid
			}
			if st := fi.Sys().(*syscall.Stat_t); st.Uid != 1234 || st.Gid != 1235 || fi.Mode() != want {
				return fmt.Errorf("%s: %d:%d %v", p, st.Uid, st.Gid, fi.Mode())
			}
			return nil
		})
		if err != nil {
			t.Fatalf("round %d: %v", round, err)
		}
	}
	b.same()
}
