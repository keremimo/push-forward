package main

import (
	"encoding/json"
	"errors"
	"io"
	"log"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

// fakeStore swaps the script for one that notes each run in the returned file.
func fakeStore(t *testing.T, script string) (ran func() string) {
	t.Helper()
	dir := t.TempDir()
	mark := filepath.Join(dir, "ran")
	t.Setenv("PUSH_HACK_DIR", filepath.Join(dir, "push-hack"))
	t.Setenv("MARK", mark)
	old, oldWait := storeScript, lockWait
	storeScript, lockWait = `echo "$@" >>"$MARK"`+"\n"+script, 200*time.Millisecond
	t.Cleanup(func() { storeScript, lockWait = old, oldWait })
	return func() string { b, _ := os.ReadFile(mark); return string(b) }
}

func hold(t *testing.T) (unlock func()) {
	t.Helper()
	unlock, err := lockStore(0)
	if err != nil {
		t.Fatal(err)
	}
	return unlock
}

var changing = []string{"install", "remove", "disable", "enable", "repair", "suspend", "resume", "remember"}

func TestChangingActionsWaitForTheLock(t *testing.T) {
	ran := fakeStore(t, "")
	defer hold(t)()
	for _, verb := range changing {
		if _, err := runStore("", verb, "x"); !errors.Is(err, errBusy) {
			t.Errorf("%s with the lock taken: %v, want errBusy", verb, err)
		}
	}
	if got := ran(); got != "" {
		t.Errorf("script ran with the lock taken: %q", got)
	}
}

func TestReadingNeverWaits(t *testing.T) {
	ran := fakeStore(t, "")
	lockWait = time.Hour
	defer hold(t)()
	for _, verb := range []string{"list", "catalog", "installed"} {
		if _, err := runStore("", verb); err != nil {
			t.Errorf("%s: %v", verb, err)
		}
	}
	if got := ran(); got != "list\ncatalog\ninstalled\n" {
		t.Errorf("ran %q", got)
	}
}

func TestActionWaitsForAShortOne(t *testing.T) {
	fakeStore(t, "")
	lockWait = 5 * time.Second
	unlock := hold(t)
	time.AfterFunc(300*time.Millisecond, unlock)
	if _, err := runStore("", "enable", "x"); err != nil {
		t.Fatal(err)
	}
}

// A hack the script starts keeps running. It must not keep the lock.
func TestStartedHackDoesNotHoldTheLock(t *testing.T) {
	fakeStore(t, `sleep 30 >/dev/null 2>&1 &`+"\n"+`echo $!`)
	out, err := runStore("", "enable", "x")
	if err != nil {
		t.Fatal(err, out)
	}
	pid, err := strconv.Atoi(strings.TrimSpace(out))
	if err != nil {
		t.Fatal(err)
	}
	defer syscall.Kill(pid, syscall.SIGKILL) //nolint:errcheck
	if err := syscall.Kill(pid, 0); err != nil {
		t.Fatal("child is gone, test proves nothing:", err)
	}
	hold(t)()
}

func TestBusyOverHTTPIs409(t *testing.T) {
	fakeStore(t, "")
	defer hold(t)()
	w := httptest.NewRecorder()
	actionHandler("", "enable")(w, httptest.NewRequest(http.MethodPost, "/api/enable?id=x", nil))
	body, _ := io.ReadAll(w.Result().Body)
	if w.Code != http.StatusConflict || strings.TrimSpace(string(body)) != "Something else is running in Push Catalog." {
		t.Errorf("%d %q", w.Code, body)
	}
}

func TestFlagExitCodes(t *testing.T) {
	fakeStore(t, `[ "$1" = repair ] && exit 3; true`)
	var out, errOut strings.Builder
	if rc := runOnce("resume", &out, &errOut); rc != 0 {
		t.Errorf("good run: %d", rc)
	}
	if rc := runOnce("repair", &out, &errOut); rc != 1 {
		t.Errorf("failed run: %d, want 1", rc)
	}
	defer hold(t)()
	errOut.Reset()
	if rc := runOnce("suspend", &out, &errOut); rc != 75 || errOut.String() != "Something else is running in Push Catalog.\n" {
		t.Errorf("busy: %d %q", rc, errOut.String())
	}
}

func TestRememberAtStartSkipsQuietly(t *testing.T) {
	ran := fakeStore(t, "")
	lockWait = time.Hour // must not wait at all
	unlock := hold(t)
	var logged strings.Builder
	remember("", func(format string, a ...any) { logged.WriteString(format) })
	if ran() != "" || logged.Len() != 0 {
		t.Errorf("taken: ran %q, logged %q", ran(), logged.String())
	}
	unlock()
	remember("", t.Logf)
	if ran() != "remember\n" {
		t.Errorf("free: ran %q", ran())
	}
}

// No lock to be had (read-only /data, full disk): say why, on page and in log.
func TestLockFailureIsShownAndLogged(t *testing.T) {
	ran := fakeStore(t, "")
	notDir := filepath.Join(t.TempDir(), "file")
	if err := os.WriteFile(notDir, nil, 0o644); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PUSH_HACK_DIR", notDir)
	var logged strings.Builder
	log.SetOutput(&logged)
	defer log.SetOutput(os.Stderr)

	w := httptest.NewRecorder()
	actionHandler("", "enable")(w, httptest.NewRequest(http.MethodPost, "/api/enable?id=x", nil))
	var r struct {
		OK     bool
		Output string
	}
	if err := json.NewDecoder(w.Result().Body).Decode(&r); err != nil {
		t.Fatal(err)
	}
	if r.OK || !strings.Contains(r.Output, notDir) {
		t.Errorf("ok %v, output %q: want the reason", r.OK, r.Output)
	}
	if got := logged.String(); !strings.Contains(got, "enable x: ") || !strings.Contains(got, notDir) {
		t.Errorf("logged %q", got)
	}
	if ran() != "" {
		t.Errorf("script ran without the lock: %q", ran())
	}
}

// A lock file that cannot be opened for writing still locks, so -resume and
// -repair run on a read-only /data. (chmod stands in for the mount; no-op as root)
func TestReadOnlyLockFileStillLocks(t *testing.T) {
	ran := fakeStore(t, "")
	hold(t)() // makes the file
	path := filepath.Join(os.Getenv("PUSH_HACK_DIR"), "push-catalog.lock")
	if err := os.Chmod(path, 0o444); err != nil {
		t.Fatal(err)
	}
	var out, errOut strings.Builder
	if rc := runOnce("resume", &out, &errOut); rc != 0 || ran() != "resume\n" {
		t.Errorf("resume: rc %d, ran %q, %s", rc, ran(), errOut.String())
	}
	defer hold(t)()
	if _, err := runStore("", "repair"); !errors.Is(err, errBusy) {
		t.Errorf("second one: %v, want errBusy", err)
	}
}
