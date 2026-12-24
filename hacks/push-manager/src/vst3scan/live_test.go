package vst3scan

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"testing"
	"time"
)

// Command lines of a real Push 3 (AbletonOS 3.23, 2026-12-24), and others that
// only have the text in them.
func TestRunningIsExact(t *testing.T) {
	for line, want := range map[string]string{
		"/opt/push3/XPython3Exe /opt/push3/push3-launcher.pyc": partLauncher,
		"/opt/push3/Push3 --use-native-sentry":                 partPush,
		"/opt/push3/Live --crashpad-fd 5":                      partLive,
		"XPython3Exe push3-launcher.py":                        partLauncher,
		"python3 /opt/push3/push3-launcher.pyc":                partLauncher,

		"/opt/push3/Ableton\x01Index --x":                        "",
		"/opt/push3/PushWebServiceCli":                           "",
		"/opt/push3/XCrashpadHandler --database=/opt/push3/Live": "",
		"/opt/push3/UpdateDBusService":                           "",
		"tail -f /opt/push3/Live/log":                            "",
		"vi /opt/push3/Push3":                                    "",
		"vi /opt/push3/push3-launcher.pyc":                       "",
		"grep push3-launcher":                                    "",
		"sh -c ls\x01/opt/push3/Live":                            "",
		"/bin/bash /etc/init.d/push3 start":                      "",
		"start-stop-daemon -S -- XPython3Exe push3-launcher.pyc": "",
		"python3 plugin_info.py /opt/push3/push3-launcher.pyc":   "",
		"/opt/push3/Live2":                                       "",
		"/opt/push3/XPython3Exe":                                 "",
		"":                                                       "",
	} {
		args := strings.Fields(line)
		for i := range args {
			args[i] = strings.ReplaceAll(args[i], "\x01", " ")
		}
		root := t.TempDir()
		for pid, args := range map[int][]string{1: {"init"}, 77: args} {
			dir := filepath.Join(root, strconv.Itoa(pid))
			raw := ""
			if len(args) > 0 {
				raw = strings.Join(args, "\x00") + "\x00"
			}
			if err := errors.Join(os.Mkdir(dir, 0o755), os.WriteFile(filepath.Join(dir, "cmdline"), []byte(raw), 0o644),
				os.WriteFile(filepath.Join(dir, "stat"), []byte(stat(pid, "S", 1, 4711)), 0o644)); err != nil {
				t.Fatal(err)
			}
		}
		_ = os.Mkdir(filepath.Join(root, "sys"), 0o755)
		if got, err := stackIn(root); err != nil || !slices.Equal(got, map[bool][]proc{true: {{77, 4711, want}}}[want != ""]) {
			t.Errorf("%q: %v %v", line, got, err)
		}
	}
	for _, root := range []string{t.TempDir(), "/no/such/folder"} {
		if _, err := stackIn(root); err == nil {
			t.Error("nothing to see, and no error")
		}
	}
}

// stat of a process, as in /proc. The name can have brackets in it.
func stat(pid int, state string, threads, start int) string {
	return fmt.Sprintf("%d (a) b (c)) %s 1 1 1 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 %d 0 %d 0 0\n", pid, state, threads, start)
}

// Gone: number is free, somebody else has it, or dead and not yet reaped. A dead
// one whose threads still work is not gone.
func TestLives(t *testing.T) {
	root := t.TempDir()
	_ = os.Mkdir(filepath.Join(root, "77"), 0o755)
	old := proc{77, 4711, partLive}
	for text, want := range map[string]bool{
		stat(77, "S", 30, 4711): true, stat(77, "D", 1, 4711): true, stat(77, "Z", 3, 4711): true,
		stat(77, "Z", 1, 4711): false, stat(77, "Z", 0, 4711): false, stat(77, "S", 30, 9999): false, "": false,
	} {
		_ = os.WriteFile(filepath.Join(root, "77", "stat"), []byte(text), 0o644)
		if got := old.livesIn(root); got != want {
			t.Errorf("%q: %v", text, got)
		}
	}
	if (proc{78, 1, partLive}).livesIn(root) {
		t.Error("no such process")
	}
}

// The marker has the old ones in it, for the guard and the next push-manager.
func TestMarkerHasOldOnes(t *testing.T) {
	var got calls
	ctl, f := fakeCtl(t, &got, nil)
	want := slices.Clone(f.list)
	ctl.stack = func(a string) error {
		if old := ctl.readOld(); !slices.Equal(old, want) {
			t.Errorf("at %s: %v", a, old)
		}
		return good(f, a)
	}
	restarted(t, ctl, &got)
	_ = os.WriteFile(ctl.marker, []byte("x\n1 5 Live\n\n12 34 Live\n5 "), 0o644)
	if old := ctl.readOld(); !slices.Equal(old, []proc{{12, 34, partLive}}) {
		t.Errorf("%v", old)
	}
}

func TestGoingDown(t *testing.T) {
	root := t.TempDir()
	_ = os.Mkdir(filepath.Join(root, "1"), 0o755)
	for line, want := range map[string]bool{
		"init [0]\x00\x00\x00": true, "init [6]\x00": true, "init [6]  ": true,
		"init [5]\x00": false, "/sbin/init\x00": false, "/sbin/init\x000\x00": false, "": false,
	} {
		_ = os.WriteFile(filepath.Join(root, "1", "cmdline"), []byte(line), 0o644)
		if got := goingDown(root); got != want {
			t.Errorf("%q: %v", line, got)
		}
	}
}

func TestBootEnv(t *testing.T) {
	boot := []string{"PATH=/x", "RUNLEVEL=5", "LANG=C"}
	if got := bootEnv(boot); !slices.Equal(got, boot) {
		t.Errorf("%v", got)
	}
	for _, s := range bootEnv([]string{"PATH=/x", "SSH_CONNECTION=1", "USER=root", "HOME=/root"}) {
		if s != "HOME=/" && s != "SHELL=/bin/sh" && s != "TERM=linux" && !strings.HasPrefix(s, "PATH=/sbin:") {
			t.Errorf("%s", s)
		}
	}
}

// push3 start gives 0 as soon as it has made a process. That is no Live.
func TestStartSaysYesButNothing(t *testing.T) {
	const msg = "Live could not be started again: Live did not come up. Turn Push off and on."
	for good, want := range map[int]string{1: "", 2: "", 3: "", 4: msg} {
		var got calls
		n := 0
		ctl, _ := fakeCtl(t, &got, func(f *fakeStack, a string) error {
			if f.gone(all...); a == "start" {
				if n++; n >= good {
					f.up(all...)
				}
			}
			return nil
		})
		restarted(t, ctl, &got)
		if starts := len(got.list) - 2; starts != min(good, 3) || ctl.StartError() != want || exists(ctl.marker) != (want != "") {
			t.Errorf("good at %d: calls %v, page %q, marker %v", good, got.list, ctl.StartError(), exists(ctl.marker))
		}
	}
}

// Nobody can look: script's word counts, and nothing is changed over a stop that failed.
func TestLookNotPossible(t *testing.T) {
	var got calls
	ctl, f := fakeCtl(t, &got, func(_ *fakeStack, a string) error {
		if a == "stop" {
			return errors.New("no")
		}
		return nil
	})
	f.blind = true
	restarted(t, ctl, &got)
	if !slices.Equal(got.list, []string{"stop", "start"}) || exists(ctl.marker) {
		t.Errorf("%v, marker %v", got.list, exists(ctl.marker))
	}
}

// No marker on the disk, no stop: else nobody knows that Live must come back.
func TestNoMarkerNoStop(t *testing.T) {
	var got calls
	ctl, _ := fakeCtl(t, &got, good)
	ctl.marker = filepath.Join(t.TempDir(), "file", "live-stopped")
	if err := os.WriteFile(filepath.Dir(ctl.marker), nil, 0o644); err != nil {
		t.Fatal(err)
	}
	ctl.BeforeStop = func() { got.list = append(got.list, "before") }
	restarted(t, ctl, &got)
	if len(got.list) != 0 || ctl.StartError() != notSafe {
		t.Errorf("calls %v, page %q", got.list, ctl.StartError())
	}
}

// Live before all else only when we left it stopped and no boot brings it.
func TestLiveFirst(t *testing.T) {
	ctl := testCtl(t, nil, &calls{})
	ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
	if ctl.LiveFirst(10 * time.Minute) {
		t.Error("no marker")
	}
	if err := ctl.mark(); err != nil {
		t.Fatal(err)
	}
	if ctl.LiveFirst(20*time.Second) || !ctl.LiveFirst(10*time.Minute) {
		t.Error("the uptime says who starts Live")
	}
}

// The changes get a time that ends 60 s after the old Live is gone. The guard may start Live later.
func TestChangesHaveAnEnd(t *testing.T) {
	real := New()
	if real.changes != time.Minute || real.silence != 3*time.Minute || real.limit != 30*time.Second || real.pause != 5*time.Second {
		t.Errorf("%+v", real)
	}
	var got calls
	ctl, _ := fakeCtl(t, &got, good)
	ctl.changes = 20 * time.Millisecond
	if err := ctl.Restart(true, func(ctx context.Context) error { <-ctx.Done(); return nil }); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
	ctl.pause = 40 * time.Millisecond // all of it is used up
	if _, err := ctl.Set(ctl.State().State != "on"); err != nil {
		t.Fatal(err)
	}
	was := ctl.State().State
	waitIdle(t, ctl)
	if ctl.State().State != was || !strings.Contains(ctl.StartError(), "not enough time") {
		t.Errorf("%s, then %s, page %q", was, ctl.State().State, ctl.StartError())
	}
}
