package update

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

const (
	vOld = "0.1.10-alpha"
	vNew = "0.1.11-alpha"
)

// helperIs: a made-up /proc with this one process.
func helperIs(t *testing.T, pid int, cmdline string) {
	t.Helper()
	was := procDir
	procDir = t.TempDir()
	t.Cleanup(func() { procDir = was })
	d := filepath.Join(procDir, strconv.Itoa(pid))
	if err := errors.Join(os.MkdirAll(d, 0o755), os.WriteFile(filepath.Join(d, "cmdline"), []byte(cmdline), 0o644)); err != nil {
		t.Fatal(err)
	}
}

// scripted: guardRel with the PushHack folder too.
func scripted(t *testing.T, missing []string) (r *rel, script string) {
	t.Helper()
	r = guardRel(t)
	for _, p := range missing {
		os.Remove(r.targets[p])
	}
	script = filepath.Join(t.TempDir(), "Remote Scripts", "PushHack")
	os.MkdirAll(script, 0o755)
	os.WriteFile(filepath.Join(script, "__init__.py"), []byte("old"), 0o644)
	r.dirs = map[string]string{pScript: script}
	r.files[pScript+"/__init__.py"] = []byte("new")
	return r, script
}

// ── a real cut: the process is gone, no defer runs ──────────────────────────

type cutPlace struct{ Dir, Inst, Script, At string }

const cutExit = 7

// Not a test of its own: TestPowerCut runs it as a child process.
func TestCutChild(t *testing.T) {
	info := os.Getenv("CUT_INFO")
	if info == "" {
		t.Skip("child of TestPowerCut")
	}
	left, _ := strconv.Atoi(os.Getenv("CUT_AT"))
	var missing []string
	if os.Getenv("CUT_MISSING") != "" {
		missing = []string{pKnown, pWatch, pGuard}
	}
	r, script := scripted(t, missing)
	place := cutPlace{Dir: r.dir, Inst: r.inst, Script: script}
	arm := func() {
		cutPoint = func(what string) {
			if left--; left > 0 {
				return
			}
			place.At = what
			b, _ := json.Marshal(place)
			os.WriteFile(info, b, 0o644)
			os.Exit(cutExit)
		}
	}
	fail := func(err error) {
		if err != nil {
			t.Fatal(err)
		}
	}
	r.ready(vNew)
	switch os.Getenv("CUT_IN") {
	case "swap":
		arm()
		fail(r.app.Run(r.release))
	case "helper": // the new version does not come up, the helper goes back
		fail(r.app.Run(r.release))
		arm()
		f := newFin(t)
		f.cfg.Dir, f.cfg.HealthWait = r.dir, time.Second
		f.health = func(string, int) (string, error) { return "", errors.New("down") }
		if Finish(f.cfg) == nil {
			t.Fatal("no error")
		}
	case "recover": // cut before push-manager went in, and again on the way back
		cutPoint = func(what string) {
			if what == "before the swap of "+pMgr {
				panic(what)
			}
		}
		func() { defer func() { _ = recover() }(); _ = r.app.Run(r.release) }()
		arm()
		Recover(r.dir, r.targets, vOld, time.Now(), t.Logf)
	}
	os.Exit(0)
}

// Power goes at every point: on the way in, on the helper's way back, on the
// way back of Recover. The push-manager on disk then starts. All old or all new.
func TestPowerCut(t *testing.T) {
	for _, in := range []string{"swap", "helper", "recover"} {
		for _, missing := range [][]string{nil, {pKnown, pWatch, pGuard}} {
			t.Run(fmt.Sprintf("%s,%d missing", in, len(missing)), func(t *testing.T) {
				t.Parallel()
				n := 1
				for ; cutAt(t, in, missing, n); n++ {
				}
				if n < 14 {
					t.Errorf("only %d points", n-1)
				}
			})
		}
	}
}

func cutAt(t *testing.T, in string, missing []string, n int) (cut bool) {
	tmp := t.TempDir()
	info := filepath.Join(tmp, "info")
	cmd := exec.Command(os.Args[0], "-test.run=^TestCutChild$")
	cmd.Env = append(os.Environ(), "TMPDIR="+tmp, "CUT_INFO="+info, "CUT_IN="+in, "CUT_AT="+strconv.Itoa(n), "CUT_MISSING="+strings.Join(missing, ","))
	out, err := cmd.CombinedOutput()
	if err == nil {
		return false
	}
	if cmd.ProcessState.ExitCode() != cutExit {
		t.Fatalf("child: %v\n%s", err, out)
	}
	var c cutPlace
	b, _ := os.ReadFile(info)
	if err := json.Unmarshal(b, &c); err != nil {
		t.Fatal(err)
	}
	r := &rel{t: t, dir: c.Dir, inst: c.Inst, targets: Targets(c.Inst), files: map[string][]byte{pMgr: []byte("new mgr"), pCat: []byte("new cat"), pHook: []byte("new hook")}}
	for p, b := range guardNew {
		r.files[p] = []byte(b)
	}

	// a start now reads this mix
	isNew := func(p string) bool { return r.state(p) == "new" }
	for _, pair := range [][2]string{{pGuard, pWatch}, {pWatch, pKnown}, {pKnown, pHook}, {pMgr, pGuard}} {
		if isNew(pair[0]) && !isNew(pair[1]) {
			t.Fatalf("cut %s: new %s beside old %s", c.At, pair[0], pair[1])
		}
	}
	running, want := vOld, "old"
	if isNew(pMgr) {
		running, want = vNew, "new"
	}
	Recover(c.Dir, r.targets, running, time.Now(), t.Logf)
	t.Logf("cut %s: runs %s", c.At, running)
	r.all(want, missing...) // no .new too
	if got := readFile(t, filepath.Join(c.Script, "__init__.py")); got != want {
		t.Fatalf("cut %s: script is %s, want %s", c.At, got, want)
	}
	for _, f := range []string{pendingFile, "staging"} {
		if _, err := os.Lstat(filepath.Join(c.Dir, f)); err == nil {
			t.Fatalf("cut %s: %s left behind", c.At, f)
		}
	}
	return true
}

// ── records that are not about what runs now ────────────────────────────────

// cutShort: record of an update that was cut off after the swap.
func cutShort(t *testing.T, missing ...string) *rel {
	t.Helper()
	r, _ := scripted(t, missing)
	r.ready(vNew)
	if err := r.app.Run(r.release); err != nil {
		t.Fatal(err)
	}
	return r
}

func logTo(s *string) func(string, ...any) {
	return func(f string, a ...any) { *s += fmt.Sprintf(f, a...) + "\n" }
}

// install.sh put a third version in: its files stay.
func TestRecoverOldRecordOverNewerInstall(t *testing.T) {
	for _, running := range []string{"0.1.12-alpha", "0.1.9-alpha", "dev", ""} {
		r := cutShort(t, pKnown, pWatch, pGuard)
		log := ""
		Recover(r.dir, r.targets, running, time.Now(), logTo(&log))
		r.all("new")
		if _, err := LoadPending(r.dir); !errors.Is(err, os.ErrNotExist) {
			t.Errorf("%q: record stays: %v", running, err)
		}
		if _, ok := LoadResult(r.dir); ok || !strings.Contains(log, vNew) {
			t.Errorf("%q: result %v, log %q", running, ok, log)
		}
	}
}

// After a reboot the helper's number belongs to somebody else.
func TestRecoverHelperNumberUsedAgain(t *testing.T) {
	r := cutShort(t)
	p, _ := LoadPending(r.dir)
	p.HelperPID = os.Getpid()
	savePending(r.dir, p)
	helperIs(t, os.Getpid(), "/usr/bin/other\x00--x\x00")
	Recover(r.dir, r.targets, vOld, time.Now(), t.Logf)
	r.all("old")
	if _, err := LoadPending(r.dir); err == nil {
		t.Error("record stays")
	}
}

func TestRecoverDamagedRecord(t *testing.T) {
	for _, text := range []string{"", "{\"target\": \"0.1", "\x00\x00\x00"} {
		r := cutShort(t)
		os.WriteFile(filepath.Join(r.dir, pendingFile), []byte(text), 0o644)
		log := ""
		Recover(r.dir, r.targets, vNew, time.Now(), logTo(&log))
		r.all("new")
		if _, err := os.Stat(filepath.Join(r.dir, pendingFile)); err == nil || !strings.Contains(log, "cannot be read") {
			t.Errorf("%q: record stays, or log %q", text, log)
		}
		if got := readFile(t, filepath.Join(r.dir, pendingFile+".bad")); got != text {
			t.Errorf("%q: kept %q", text, got)
		}
	}
}

// ── an old file cannot be put back ──────────────────────────────────────────

// stuck: the old file of p cannot go back.
func (r *rel) stuck(p string) {
	r.t.Helper()
	prev := r.targets[p] + ".prev"
	if err := errors.Join(os.Remove(prev), os.MkdirAll(filepath.Join(prev, "x"), 0o755)); err != nil {
		r.t.Fatal(err)
	}
}

func (r *rel) unstick(p, old string) {
	r.t.Helper()
	prev := r.targets[p] + ".prev"
	if err := errors.Join(os.RemoveAll(prev), os.WriteFile(prev, []byte(old), 0o755)); err != nil {
		r.t.Fatal(err)
	}
}

func TestRestoreFailsKeepsTheRecord(t *testing.T) {
	r := cutShort(t)
	r.stuck(pWatch)
	log := ""
	Recover(r.dir, r.targets, vOld, time.Now(), logTo(&log))
	res, _ := LoadResult(r.dir)
	if _, err := LoadPending(r.dir); err != nil || res.OK || !strings.Contains(res.Error, "guard-watch") || !strings.Contains(log, "guard-watch") {
		t.Fatalf("record %v, result %+v, log %q", err, res, log)
	}
	// nothing after it went back: a new known-os never beside the old hook
	if r.state(pKnown) != "new" || r.state(pHook) != "new" || r.state(pGuard) != "old" {
		t.Errorf("known-os %s, hook %s, start-guard %s", r.state(pKnown), r.state(pHook), r.state(pGuard))
	}
	r.unstick(pWatch, "old guard-watch")
	Recover(r.dir, r.targets, vOld, time.Now(), t.Logf) // next start
	r.all("old")
	if _, err := LoadPending(r.dir); err == nil {
		t.Error("record stays")
	}
}

// push-manager itself cannot go back: the new one stays, and all with it. Else
// the next start says "updated" over a mix.
func TestRestoreManagerFails(t *testing.T) {
	r := cutShort(t)
	r.stuck(pMgr)
	f := newFin(t)
	f.cfg.Dir, f.cfg.HealthWait = r.dir, time.Second
	f.health = func(string, int) (string, error) { return "", errors.New("down") }
	if err := Finish(f.cfg); err == nil {
		t.Fatal("no error")
	}
	res, _ := LoadResult(r.dir)
	if _, err := LoadPending(r.dir); err != nil || res.OK || !strings.Contains(res.Error, "could be put back") {
		t.Fatalf("record %v, result %+v", err, res)
	}
	r.all("new")
}

func TestHelperDiesAndRestoreFails(t *testing.T) {
	r, _ := scripted(t, nil)
	r.done = make(chan error, 1)
	r.ready(vNew)
	if err := r.app.Run(r.release); err != nil {
		t.Fatal(err)
	}
	r.stuck(pWatch)
	r.done <- errors.New("killed")
	waitPhase(t, r.app, "failed")
	if e := r.app.State().Error; !strings.Contains(e, "guard-watch") || strings.Contains(e, "was put back") {
		t.Errorf("says %q", e)
	}
	if _, err := LoadPending(r.dir); err != nil {
		t.Errorf("record gone: %v", err)
	}
}

// The record is on disk before the swap: file and its name.
func TestRecordIsSynced(t *testing.T) {
	was, dir := syncDir, t.TempDir()
	defer func() { syncDir = was }()
	seen := ""
	syncDir = func(d string) error {
		p, _ := LoadPending(d)
		seen = d + " " + p.Target
		return nil
	}
	if err := savePending(dir, Pending{Target: vNew}); err != nil || seen != dir+" "+vNew {
		t.Errorf("%v, synced %q", err, seen)
	}
	syncDir = func(string) error { return errors.New("disk") }
	if err := savePending(dir, Pending{}); err == nil {
		t.Error("error of the sync is lost")
	}
}
