package vst3scan

import (
	"context"
	"errors"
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
	for line, want := range map[string]bool{
		"/opt/push3/XPython3Exe /opt/push3/push3-launcher.pyc": true,
		"/opt/push3/Push3 --use-native-sentry":                 true,
		"/opt/push3/Live --crashpad-fd 5":                      true,
		"XPython3Exe push3-launcher.py":                        true,
		"python3 /opt/push3/push3-launcher.pyc":                true,

		"/opt/push3/Ableton\x01Index --x":                        false,
		"/opt/push3/PushWebServiceCli":                           false,
		"/opt/push3/XCrashpadHandler --database=/opt/push3/Live": false,
		"/opt/push3/UpdateDBusService":                           false,
		"tail -f /opt/push3/Live/log":                            false,
		"vi /opt/push3/Push3":                                    false,
		"vi /opt/push3/push3-launcher.pyc":                       false,
		"grep push3-launcher":                                    false,
		"sh -c ls\x01/opt/push3/Live":                            false,
		"/bin/bash /etc/init.d/push3 start":                      false,
		"start-stop-daemon -S -- XPython3Exe push3-launcher.pyc": false,
		"python3 plugin_info.py /opt/push3/push3-launcher.pyc":   false,
		"/opt/push3/Live2":                                       false,
		"/opt/push3/XPython3Exe":                                 false,
		"":                                                       false,
	} {
		args := strings.Fields(line)
		for i := range args {
			args[i] = strings.ReplaceAll(args[i], "\x01", " ")
		}
		proc := t.TempDir()
		for pid, args := range map[int][]string{1: {"init"}, 77: args} {
			dir := filepath.Join(proc, strconv.Itoa(pid))
			raw := ""
			if len(args) > 0 {
				raw = strings.Join(args, "\x00") + "\x00"
			}
			if err := errors.Join(os.Mkdir(dir, 0o755), os.WriteFile(filepath.Join(dir, "cmdline"), []byte(raw), 0o644)); err != nil {
				t.Fatal(err)
			}
		}
		_ = os.Mkdir(filepath.Join(proc, "sys"), 0o755)
		if got, err := liveRuns(proc); err != nil || got != want {
			t.Errorf("%q: %v %v", line, got, err)
		}
	}
	for _, proc := range []string{t.TempDir(), "/no/such/folder"} {
		if _, err := liveRuns(proc); err == nil {
			t.Error("nothing to see, and no error")
		}
	}
}

// liveCtl: a Ctl with a marker and a made-up Live. do: one run of push3.
func liveCtl(t *testing.T, got *calls, do func(action string, live *bool) error) (*Ctl, *bool) {
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, got)
	ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
	live := true
	ctl.Running = func() (bool, error) { return live, nil }
	ctl.stack = func(a string) error { got.list = append(got.list, a); return do(a, &live) }
	return ctl, &live
}

func restarted(t *testing.T, ctl *Ctl, got *calls) {
	t.Helper()
	if err := ctl.Restart(false, func(context.Context) error { got.list = append(got.list, "work"); return nil }); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
}

// push3 start gives 0 as soon as it has made a process. That is no Live.
func TestStartSaysYesButNothing(t *testing.T) {
	const msg = "Live could not be started again: Live did not come up. Turn Push off and on."
	for good, want := range map[int]string{1: "", 2: "", 3: "", 4: msg} {
		var got calls
		n := 0
		ctl, _ := liveCtl(t, &got, func(a string, live *bool) error {
			if *live = false; a == "start" {
				n++
				*live = n >= good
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
	ctl, _ := liveCtl(t, &got, func(a string, _ *bool) error {
		if a == "stop" {
			return errors.New("no")
		}
		return nil
	})
	ctl.Running = func() (bool, error) { return false, errors.New("no /proc") }
	restarted(t, ctl, &got)
	if !slices.Equal(got.list, []string{"stop", "start"}) || exists(ctl.marker) {
		t.Errorf("%v, marker %v", got.list, exists(ctl.marker))
	}
}

// No marker on the disk, no stop: else nobody knows that Live must come back.
func TestNoMarkerNoStop(t *testing.T) {
	var got calls
	ctl, _ := liveCtl(t, &got, func(string, *bool) error { return nil })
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

// The changes get a time that ends 60 s after the stop. The guard may start Live later.
func TestChangesHaveAnEnd(t *testing.T) {
	real := New()
	if real.changes != time.Minute || real.silence != 2*time.Minute || real.limit != 30*time.Second || real.pause != 5*time.Second {
		t.Errorf("%+v", real)
	}
	var got calls
	ctl, _ := liveCtl(t, &got, func(a string, live *bool) error { *live = a == "start"; return nil })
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
