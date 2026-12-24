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
	// It has a command line: it must be the noted one
	_ = os.WriteFile(filepath.Join(root, "77", "stat"), []byte(stat(77, "S", 30, 4711)), 0o644)
	child := proc{77, 4711, index}
	for line, want := range map[string]proc{"/opt/push3/Live\x00": old, "/opt/push3/Ableton Index\x00-x\x00": child, "important\x00program\x00": {}, "sh\x00/opt/push3/Live\x00": {}} {
		_ = os.WriteFile(filepath.Join(root, "77", "cmdline"), []byte(line), 0o644)
		if old.livesIn(root) != (want == old) || child.livesIn(root) != (want == child) {
			t.Errorf("%q", line)
		}
	}
}

// All below the launcher, also grandchildren. Not what only has the same name, not
// what is below somebody who has the number now.
func TestBelow(t *testing.T) {
	root := t.TempDir()
	add := func(pid, parent, start int, state string, args ...string) {
		dir := filepath.Join(root, strconv.Itoa(pid))
		_ = os.Mkdir(dir, 0o755)
		line := ""
		if len(args) > 0 {
			line = strings.Join(args, "\x00") + "\x00"
		}
		_ = os.WriteFile(filepath.Join(dir, "cmdline"), []byte(line), 0o644)
		text := strings.Replace(stat(pid, state, 1, start), state+" 1 ", fmt.Sprintf("%s %d ", state, parent), 1)
		_ = os.WriteFile(filepath.Join(dir, "stat"), []byte(text), 0o644)
	}
	add(1, 0, 1, "S", "init")
	add(10, 1, 100, "S", "/opt/push3/XPython3Exe", "/opt/push3/push3-launcher.pyc")
	add(11, 10, 101, "S", "/opt/push3/Push3")
	add(12, 10, 102, "S", "/opt/push3/Live")
	add(13, 12, 103, "S", "/opt/push3/Ableton Index", "x")
	add(14, 13, 104, "S", "/opt/push3/XCrashpadHandler", "y")
	add(15, 12, 105, "Z")                            // dead
	add(16, 12, 106, "S")                            // no command line, but a child
	add(17, 16, 107, "S", "/opt/push3/deep")         //
	add(18, 12, 108, "S", "/opt/push3/two\nlines")   //
	add(20, 1, 109, "S", "/opt/push3/Ableton Index") // stranger
	add(21, 12, 110, "S", "/usr/bin/wineserver")     // not Ableton's
	add(22, 12, 111, "S", "wineserver", "/opt/push3/Live")
	launcher := proc{10, 100, partLauncher}
	want := []proc{{11, 101, partPush}, {12, 102, partLive}, {13, 103, index}, {14, 104, partChild + "/opt/push3/XCrashpadHandler"}, {17, 107, partChild + "/opt/push3/deep"}}
	got := belowIn(root, []proc{launcher, want[1]})
	slices.SortFunc(got, func(a, b proc) int { return a.pid - b.pid })
	if !slices.Equal(got, want) {
		t.Errorf("%v", got)
	}
	if got := belowIn(root, []proc{{10, 99, partLauncher}, {99, 1, partLive}}); got != nil {
		t.Errorf("not alive: %v", got)
	}
	_ = os.WriteFile(filepath.Join(root, "uptime"), []byte("4.52 9.00\n"), 0o644)
	if age := launcher.ageIn(root); age.Round(time.Millisecond) != 3520*time.Millisecond {
		t.Error(age)
	}
	if bootIDIn(root) != "" || launcher.ageIn(t.TempDir()) != 0 {
		t.Error("made up")
	}
}

// The marker has the old ones in it, for the guard and the next push-manager.
func TestMarkerHasOldOnes(t *testing.T) {
	var got calls
	ctl, f := fakeCtl(t, &got, nil)
	f.list = nil
	f.up(partLauncher, partPush, partLive, index)
	want := slices.Clone(f.list)
	ctl.stack = func(a string) error {
		got.list = append(got.list, a)
		if old := ctl.readOld(); !slices.Equal(old, want) {
			t.Errorf("at %s: %v", a, old)
		}
		if a == "stop" {
			f.list = nil
		}
		return good(f, a)
	}
	restarted(t, ctl, &got)
	want = []proc{{12, 34, partLive}, {13, 35, index}}
	const good = "12 34 Live\n13 35 " + index + "\n"
	for text, want := range map[string][]proc{
		"boot this-boot\n" + good: want,
		"boot this-boot\nx\n1 5 Live\n\n0 1 Live\n-7 1 Live\n7 1 x\n8 1 child /usr/bin/wineserver\n" + good + "5 ": want,
		"boot other-boot\n" + good:  nil, // number and time are of somebody else
		good:                        nil, // from a version that did not write it
		"boot \n" + good:            nil,
		"boot\n" + good:             nil,
		"\nboot this-boot\n" + good: nil,
		"boot this-boot-2\n" + good: nil,
		"boot this-boo\n" + good:    nil,
		"":                          nil,
	} {
		_ = os.WriteFile(ctl.marker, []byte(text), 0o644)
		if old := ctl.readOld(); !slices.Equal(old, want) {
			t.Errorf("%q: %v", text, old)
		}
	}
	// number of the boot not known: nothing in the marker counts, and no stop
	ctl.bootID = func() string { return "" }
	_ = os.WriteFile(ctl.marker, []byte("boot \n"+good), 0o644)
	if old := ctl.readOld(); old != nil {
		t.Errorf("%v", old)
	}
	ctl.unmark()
	got.list = nil
	if err := ctl.restart(); err == nil || len(got.list) != 0 || len(f.killed) != 0 || exists(ctl.marker) || ctl.StartError() != notSafe {
		t.Errorf("%v, calls %v, killed %v, page %q", err, got.list, f.killed, ctl.StartError())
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
	if !ctl.LiveFirst(20*time.Second) || !ctl.LiveFirst(10*time.Minute) {
		t.Error("stopped in this boot: nobody else starts it")
	}
	ctl.bootID = func() string { return "next-boot" }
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

// Push Manager died before the stop, and Live crashed: the launcher has a new one.
func TestNeverStopped(t *testing.T) {
	var got calls
	ctl, f := fakeCtl(t, &got, good)
	ctl.old = slices.Clone(f.list)
	_ = ctl.mark()
	f.gone(partLive)
	f.up(partLive)
	if err := ctl.notStopped(); err != nil || exists(ctl.marker) || len(got.list) != 0 {
		t.Errorf("%v, marker %v, calls %v", err, exists(ctl.marker), got.list)
	}
}

// Only a shell that runs exactly "push3 stop", so nobody else is ended.
func TestStops(t *testing.T) {
	const script = "/etc/init.d/push3"
	root := t.TempDir()
	want := []int{}
	for i, c := range []struct {
		stop bool
		args []string
	}{
		{true, []string{"/bin/sh", script, "stop"}},
		{true, []string{"/bin/bash", "-e", script, "stop"}},
		{true, []string{"sh", script, "stop"}},
		{false, []string{"/bin/sh", script, "start"}},
		{false, []string{"/bin/sh", script, "restart"}},
		{false, []string{"/bin/sh", script}},
		{false, []string{"/bin/sh", script, "stop", "x"}},
		{false, []string{"/bin/sh", script + ".old", "stop"}},
		{false, []string{"/bin/sh", "/etc/init.d/push-hack-push-manager", "stop"}},
		{false, []string{"/bin/sh", "/etc/rc0.d/K20push3", "stop"}}, // shutdown
		{false, []string{"sh", "-c", gate, script, "stop"}},         // still at our gate: ends by itself
		{false, []string{"sh", "-c", script + " stop"}},             // only its caller
		{false, []string{"vi", script, "stop"}},
		{false, []string{"/opt/push3/Live", script, "stop"}},
		{false, []string{script, "stop"}},
		{false, nil},
	} {
		dir := filepath.Join(root, strconv.Itoa(100+i))
		_ = os.Mkdir(dir, 0o755)
		_ = os.WriteFile(filepath.Join(dir, "cmdline"), []byte(strings.Join(c.args, "\x00")+strings.Repeat("\x00", min(len(c.args), 1))), 0o644)
		if c.stop {
			want = append(want, 100+i)
		}
	}
	if got := stopsIn(root, script); !slices.Equal(got, want) {
		t.Errorf("%v, not %v", got, want)
	}
}
