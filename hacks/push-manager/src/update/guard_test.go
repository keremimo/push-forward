package update

import (
	"errors"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"syscall"
	"testing"
	"time"
)

const (
	pKnown = "push-display/known-os"
	pWatch = "push-display/guard-watch"
	pGuard = "push-display/start-guard"
)

var guardNew = map[string]string{
	pKnown: "3.23\n3.24\n",
	pWatch: "#!/bin/sh\n# new\nexit 0\n",
	pGuard: "#!/bin/sh\n# new\nexit 0\n",
}

var guardModes = map[string]os.FileMode{pKnown: 0o644, pWatch: 0o755, pGuard: 0o755}

// guardRel: hacks as on a Push, every file different in the release.
func guardRel(t *testing.T) *rel {
	t.Helper()
	r := newRel(t)
	r.inst = t.TempDir()
	r.targets = Targets(r.inst)
	for p, d := range r.targets {
		os.MkdirAll(filepath.Dir(d), 0o755)
		os.WriteFile(d, []byte("old "+filepath.Base(d)), 0o755)
		if b, ok := guardNew[p]; ok {
			r.files[p] = []byte(b)
			os.Chmod(d, guardModes[p])
		}
	}
	r.files[pHook] = []byte("new hook")
	return r
}

func (r *rel) state(p string) string {
	b, err := os.ReadFile(r.targets[p])
	switch {
	case errors.Is(err, os.ErrNotExist):
		return "missing"
	case err != nil:
		return err.Error()
	case string(b) == "old "+filepath.Base(p):
		return "old"
	case string(b) == string(r.files[p]):
		return "new"
	}
	return "bad: " + string(b)
}

// all: every file is in this state, or missing where it was missing before.
func (r *rel) all(want string, missing ...string) {
	r.t.Helper()
	for p, d := range r.targets {
		w := want
		for _, m := range missing {
			if m == p && want == "old" {
				w = "missing"
			}
		}
		if got := r.state(p); got != w {
			r.t.Errorf("%s = %s, want %s", p, got, w)
		}
		if _, err := os.Lstat(d + ".new"); err == nil {
			r.t.Errorf("%s.new left behind", p)
		}
	}
	if r.t.Failed() {
		r.t.FailNow()
	}
}

func (r *rel) mode(p string) os.FileMode {
	r.t.Helper()
	st, err := os.Stat(r.targets[p])
	if err != nil {
		r.t.Fatal(err)
	}
	return st.Mode().Perm()
}

func TestTargets(t *testing.T) {
	var got []string
	for p, d := range Targets("/h") {
		if d != "/h/"+p {
			t.Errorf("%s goes to %s", p, d)
		}
		got = append(got, p)
	}
	sort.Strings(got)
	want := []string{pCat, pWatch, pKnown, pHook, pGuard, pMgr}
	if strings.Join(got, " ") != strings.Join(want, " ") {
		t.Fatalf("targets = %v", got)
	}
}

func TestGuardFilesAreSwappedAndRolledBack(t *testing.T) {
	r := guardRel(t)
	os.Chmod(r.targets[pGuard], 0o700)
	os.Chmod(r.targets[pKnown], 0o600)
	r.ready("0.1.11-alpha")
	if err := r.app.Run(r.release); err != nil {
		t.Fatal(err)
	}
	r.all("new")
	for p, m := range guardModes {
		if r.mode(p) != m {
			t.Errorf("%s has mode %o after the swap", p, r.mode(p))
		}
	}
	p, err := LoadPending(r.dir)
	if err != nil || len(p.Swapped) != 6 || !p.HookChanged || !p.ManagerChanged || !p.CatalogChanged {
		t.Fatalf("pending = %+v %v", p, err)
	}
	restoreFiles(p, t.Logf)
	r.all("old")
	if r.mode(pGuard) != 0o700 || r.mode(pKnown) != 0o600 || r.mode(pWatch) != 0o755 {
		t.Fatal("the rollback did not bring the old modes back")
	}
	restoreFiles(p, t.Logf) // cut off in the middle, then again
	r.all("old")
}

// Not root: only the group can be another one. As root the owner too.
func TestGuardFilesKeepTheirOwner(t *testing.T) {
	uid, gid := os.Getuid(), -1
	if uid == 0 {
		uid, gid = 1234, 1235
	} else {
		gs, _ := os.Getgroups()
		for _, g := range gs {
			if g != os.Getgid() {
				gid = g
			}
		}
	}
	r := guardRel(t)
	owner := func(when string) {
		t.Helper()
		for p := range guardNew {
			st, err := os.Stat(r.targets[p])
			if err != nil {
				t.Fatal(err)
			}
			if s := st.Sys().(*syscall.Stat_t); int(s.Uid) != uid || int(s.Gid) != gid {
				t.Errorf("%s belongs to %d:%d %s, want %d:%d", p, s.Uid, s.Gid, when, uid, gid)
			}
		}
	}
	for p := range guardNew {
		if gid < 0 || os.Chown(r.targets[p], uid, gid) != nil {
			t.Skip("no second group here")
		}
	}
	r.ready("0.1.11-alpha")
	if err := r.app.Run(r.release); err != nil {
		t.Fatal(err)
	}
	r.all("new")
	owner("after the swap")
	p, _ := LoadPending(r.dir)
	restoreFiles(p, t.Logf)
	r.all("old")
	owner("after the rollback")
}

func TestGuardFilesMissingBefore(t *testing.T) {
	for _, missing := range [][]string{{pKnown, pWatch, pGuard}, {pKnown}, {pWatch}, {pGuard}} {
		r := guardRel(t)
		for _, p := range missing {
			os.Remove(r.targets[p])
		}
		r.done = make(chan error, 1)
		r.ready("0.1.11-alpha")
		if err := r.app.Run(r.release); err != nil {
			t.Fatal(err)
		}
		r.all("new")
		for p, m := range guardModes {
			if r.mode(p) != m {
				t.Errorf("%s has mode %o", p, r.mode(p))
			}
		}
		r.done <- errors.New("killed") // helper dies: everything back
		waitPhase(t, r.app, "failed")
		r.all("old", missing...)
	}
}

func TestReleaseWithoutGuardFiles(t *testing.T) {
	r := guardRel(t)
	for p := range guardNew {
		delete(r.files, p)
	}
	r.ready("0.1.11-alpha")
	if err := r.app.Run(r.release); err != nil {
		t.Fatal(err)
	}
	for p := range r.targets {
		want := "new"
		if _, ok := guardNew[p]; ok {
			want = "old"
		}
		if got := r.state(p); got != want {
			t.Errorf("%s = %s, want %s", p, got, want)
		}
	}
}

func TestGuardFilesRefused(t *testing.T) {
	entry := func(p string) func(*rel) {
		return func(r *rel) {
			r.man.Files = append(r.man.Files, ManifestFile{Path: p, SHA256: strings.Repeat("b", 64), Size: 1})
		}
	}
	set := func(p, body string) func(*rel) { return func(r *rel) { r.files[p] = []byte(body) } }
	for name, c := range map[string]struct {
		files, man func(*rel)
		want       string // in the error
		download   bool
	}{
		"broken start-guard": {set(pGuard, "if true; then\n"), nil, pGuard + " is broken", true},
		"broken guard-watch": {set(pWatch, "while :; do (\n"), nil, pWatch + " is broken", true},
		"empty start-guard":  {set(pGuard, ""), nil, pGuard + `" is empty`, false},
		"empty guard-watch":  {set(pWatch, ""), nil, pWatch + `" is empty`, false},
		"empty known-os":     {set(pKnown, ""), nil, pKnown + `" is empty`, false},
		"only a part":        {func(r *rel) { delete(r.files, pWatch) }, nil, pWatch, false},
		"state file":         {nil, entry("push-display/guard/off"), "does not know", false},
		"init script":        {nil, entry("push-display/service.initd"), "does not know", false},
		"dots":               {nil, entry("push-display/guard/../start-guard"), "does not know", false},
		"absolute":           {nil, entry("/etc/init.d/push3"), "does not know", false},
		"twice":              {nil, entry(pGuard), "is bad", false},
		"needs reinstall":    {nil, func(r *rel) { r.man.NeedsReinstall = true }, ErrNeedsReinstall.Error(), false},
		"dots in the script": {func(r *rel) {
			r.dirs = map[string]string{pScript: filepath.Join(r.inst, "PushHack")}
			r.files[pScript+"/__init__.py"] = []byte("x")
			r.files[pScript+"/../../push-display/guard/off"] = []byte("x")
		}, nil, "is not in the manifest", true},
	} {
		t.Run(name, func(t *testing.T) {
			r := guardRel(t)
			if c.files != nil {
				c.files(r)
			}
			r.build("0.1.11-alpha")
			if c.man != nil {
				c.man(r)
			}
			r.serve("0.1.11-alpha")
			err := r.app.Run(r.release)
			if err == nil || !strings.Contains(err.Error(), c.want) {
				t.Errorf("err = %v, want %q", err, c.want)
			}
			if (r.tarGets > 0) != c.download {
				t.Errorf("tarball asked for %d times", r.tarGets)
			}
			r.untouched()
			if _, err := os.Stat(filepath.Join(r.inst, "push-display", "guard")); err == nil {
				t.Error("guard/ was made")
			}
		})
	}
}

// One file that cannot be replaced: the others go back.
func TestGuardSwapFailsInTheMiddle(t *testing.T) {
	r := guardRel(t)
	os.Remove(r.targets[pGuard])
	os.MkdirAll(filepath.Join(r.targets[pGuard], "x"), 0o755)
	r.ready("0.1.11-alpha")
	if err := r.app.Run(r.release); err == nil {
		t.Fatal("want error")
	}
	if _, err := os.Stat(filepath.Join(r.targets[pGuard], "x")); err != nil {
		t.Fatal("the folder is gone")
	}
	delete(r.targets, pGuard)
	r.all("old")
	if _, err := LoadPending(r.dir); err == nil {
		t.Fatal("pending.json left behind")
	}
}

func TestGuardStateAndRunningWatcherAreLeftAlone(t *testing.T) {
	r := guardRel(t)
	state := filepath.Join(r.inst, "push-display", "guard")
	os.MkdirAll(state, 0o755)
	os.WriteFile(filepath.Join(state, "off"), []byte("update\n"), 0o644)
	then := time.Now().Add(-time.Hour).Truncate(time.Second)
	os.Chtimes(filepath.Join(state, "off"), then, then)
	os.Chtimes(state, then, then)
	running, err := os.Open(r.targets[pWatch])
	if err != nil {
		t.Fatal(err)
	}
	defer running.Close()

	r.ready("0.1.11-alpha")
	if err := r.app.Run(r.release); err != nil {
		t.Fatal(err)
	}
	r.all("new")
	if b, _ := io.ReadAll(running); string(b) != "old guard-watch" {
		t.Fatalf("the running watcher reads %q", b)
	}
	p, _ := LoadPending(r.dir)
	restoreFiles(p, t.Logf)
	for _, f := range []string{state, filepath.Join(state, "off")} {
		if st, err := os.Stat(f); err != nil || !st.ModTime().Equal(then) {
			t.Fatalf("%s was touched: %v", f, err)
		}
	}
	if es, _ := os.ReadDir(state); len(es) != 1 {
		t.Fatalf("guard/ holds %v", es)
	}
}

// Power goes at every point of the swap. A start then reads this mix, and the
// next push-manager must bring all back, or find all done.
func TestPowerCutAtEveryPoint(t *testing.T) {
	for _, missing := range [][]string{nil, {pKnown, pWatch, pGuard}} {
		done := false
		n := 1
		for ; !done; n++ {
			r := guardRel(t)
			for _, p := range missing {
				os.Remove(r.targets[p])
			}
			script := filepath.Join(t.TempDir(), "Remote Scripts", "PushHack")
			os.MkdirAll(script, 0o755)
			os.WriteFile(filepath.Join(script, "__init__.py"), []byte("old"), 0o644)
			r.dirs = map[string]string{pScript: script}
			r.files[pScript+"/__init__.py"] = []byte("new")

			left, at := n, ""
			r.step = func(what string) {
				if left--; left == 0 {
					at = what
					panic("power cut")
				}
			}
			r.ready("0.1.11-alpha")
			func() {
				defer func() { _ = recover() }()
				if err := r.app.Run(r.release); err != nil {
					t.Fatal(err)
				}
				done = true
			}()

			isNew := func(p string) bool { return r.state(p) == "new" }
			for _, pair := range [][2]string{{pGuard, pWatch}, {pWatch, pKnown}, {pKnown, pHook}, {pMgr, pGuard}} {
				if isNew(pair[0]) && !isNew(pair[1]) {
					t.Fatalf("cut at %q: new %s beside old %s", at, pair[0], pair[1])
				}
			}

			running, want := "0.1.10-alpha", "old"
			if isNew(pMgr) {
				running, want = "0.1.11-alpha", "new"
			}
			Recover(r.dir, running, time.Now())
			t.Logf("cut at %q: runs %s", at, running)
			r.all(want, missing...)
			if got := readFile(t, filepath.Join(script, "__init__.py")); got != want {
				t.Fatalf("cut at %q: script is %s, want %s", at, got, want)
			}
			if _, err := LoadPending(r.dir); err == nil {
				t.Fatal("pending.json left behind")
			}
		}
		if n < 15 {
			t.Fatalf("only %d points", n)
		}
	}
}

// The way back can be cut off too: old push-manager first, then the guard
// before what it reads.
func TestRollbackOrder(t *testing.T) {
	r := guardRel(t)
	r.ready("0.1.11-alpha")
	if err := r.app.Run(r.release); err != nil {
		t.Fatal(err)
	}
	p, _ := LoadPending(r.dir)
	var got []string
	for i := len(p.Swapped) - 1; i >= 0; i-- {
		rel, _ := filepath.Rel(r.inst, p.Swapped[i].Dest)
		got = append(got, rel)
	}
	if want := []string{pMgr, pGuard, pWatch, pKnown, pHook, pCat}; strings.Join(got, " ") != strings.Join(want, " ") {
		t.Fatalf("order back = %v", got)
	}
	// The watcher cannot go back: look at the others at that moment.
	os.Remove(r.targets[pWatch] + ".prev")
	os.MkdirAll(r.targets[pWatch]+".prev", 0o755)
	seen := ""
	restoreFiles(p, func(string, ...any) {
		seen = strings.Join([]string{r.state(pMgr), r.state(pGuard), r.state(pKnown), r.state(pHook)}, " ")
	})
	if seen != "old old new new" {
		t.Fatalf("push-manager, start-guard, known-os, hook at the watcher's turn: %q", seen)
	}
}
