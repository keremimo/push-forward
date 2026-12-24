package vst3scan

import (
	"bytes"
	"context"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

func waitIdle(t *testing.T, c *Ctl) {
	t.Helper()
	for range 500 {
		if !c.Busy() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("still busy")
}

func TestRestart(t *testing.T) {
	var c calls
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &c)
	ctl.BeforeStop = func() { c.list = append(c.list, "before") }
	if err := ctl.Restart(false, func(context.Context) error { c.list = append(c.list, "work"); return nil }); err != nil {
		t.Fatal(err)
	}
	// shares busy with Set
	if err := ctl.Restart(false, nil); !errors.Is(err, ErrBusy) {
		t.Errorf("%v", err)
	}
	if _, err := ctl.Set(true); !errors.Is(err, ErrBusy) {
		t.Errorf("%v", err)
	}
	waitIdle(t, ctl)
	if want := []string{"before", "stop", "work", "start"}; !slices.Equal(c.list, want) {
		t.Fatalf("calls %v", c.list)
	}
	if ctl.State().State != "off" || exists(ctl.backupPath) {
		t.Error("flag was touched")
	}
}

func exists(p string) bool { _, err := os.Stat(p); return err == nil }

func TestRestartStartsLiveAfterError(t *testing.T) {
	for name, work := range map[string]func(context.Context) error{
		"error": func(context.Context) error { return errors.New("boom") },
		"panic": func(context.Context) error { panic("boom") },
	} {
		var c calls
		ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 1}, &c)
		if err := ctl.Restart(true, work); err != nil {
			t.Fatal(err)
		}
		waitIdle(t, ctl)
		if !slices.Equal(c.list, []string{"stop", "start"}) {
			t.Errorf("%s: calls %v", name, c.list)
		}
	}
	// stop failed: Live may run, so nothing is done
	var c calls
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &c)
	ctl.stack = func(a string) error {
		c.list = append(c.list, a)
		if a == "stop" {
			return errors.New("boom")
		}
		return nil
	}
	if err := ctl.Restart(true, func(context.Context) error { c.list = append(c.list, "work"); return nil }); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
	if !slices.Equal(c.list, []string{"stop", "start"}) || ctl.State().State != "off" {
		t.Errorf("calls %v", c.list)
	}
}

func TestRestartWithScan(t *testing.T) {
	var c calls
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &c)
	seen := ""
	if err := ctl.Restart(true, func(context.Context) error { seen = ctl.State().State; return nil }); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
	if !slices.Equal(c.list, []string{"stop", "start"}) || seen != "on" || ctl.State().State != "on" || !exists(ctl.backupPath) {
		t.Fatalf("calls %v, flag %s", c.list, seen)
	}
}

func TestRestartUnknownFlag(t *testing.T) {
	var c calls
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &c)
	_ = os.WriteFile(filepath.Join(ctl.configRoot, "Live 12.4.25b1", "Preferences.cfg"), []byte("garbage"), 0o644)
	if err := ctl.Restart(true, nil); !errors.Is(err, ErrLayout) || len(c.list) != 0 || ctl.Busy() {
		t.Fatalf("%v, calls %v", err, c.list)
	}
	if err := ctl.Restart(false, nil); err != nil { // no flag needed
		t.Fatal(err)
	}
	waitIdle(t, ctl)
	if !slices.Equal(c.list, []string{"stop", "start"}) {
		t.Fatalf("calls %v", c.list)
	}
}

func TestStartIsRetried(t *testing.T) {
	for fails, want := range map[int]string{1: "", 2: "", 3: "Live could not be started again: no way; really. Turn Push off and on."} {
		var c calls
		ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 1}, &c)
		ctl.marker = filepath.Join(t.TempDir(), "d", "live-stopped")
		n := 0
		ctl.stack = func(a string) error {
			c.list = append(c.list, a)
			if !exists(ctl.marker) {
				t.Errorf("no marker at %s", a)
			}
			if a == "start" {
				if n++; n <= fails {
					return errors.New("no way\n really.\n")
				}
			}
			return nil
		}
		if err := ctl.Restart(false, nil); err != nil {
			t.Fatal(err)
		}
		waitIdle(t, ctl)
		if got := ctl.StartError(); got != want {
			t.Errorf("%d: %q", fails, got)
		}
		if len(c.list) != 1+min(fails+1, 3) || exists(ctl.marker) != (fails == 3) {
			t.Errorf("%d: calls %v, marker %v", fails, c.list, exists(ctl.marker))
		}
		if fails == 3 { // a good start clears it
			if err := ctl.Restart(false, nil); err != nil {
				t.Fatal(err)
			}
			waitIdle(t, ctl)
			if ctl.StartError() != "" || exists(ctl.marker) {
				t.Error("error stays")
			}
		}
	}
}

func TestSetWritesMarker(t *testing.T) {
	var c calls
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &c)
	ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
	ctl.stack = func(a string) error {
		if !exists(ctl.marker) {
			t.Errorf("no marker at %s", a)
		}
		return nil
	}
	if _, err := ctl.Set(true); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
	if exists(ctl.marker) {
		t.Error("marker stays")
	}
}

func TestRecover(t *testing.T) {
	const boot, later = 5 * time.Second, time.Hour
	never := func(*fakeStack) {}
	for name, c := range map[string]struct {
		marker bool
		up     time.Duration
		now    func(f *fakeStack) // the stack is up, and in the marker
		start  bool
		kills  int
		boot   string // in the marker, else the one of now
	}{
		"no marker":              {false, later, never, false, 0, ""},
		"stopped":                {true, later, func(f *fakeStack) { f.gone(all...) }, true, 0, ""},
		"died before the stop":   {true, later, never, false, 0, ""},
		"new one runs":           {true, later, func(f *fakeStack) { f.gone(all...); f.up(all...) }, false, 0, ""},
		"new one comes":          {true, later, func(f *fakeStack) { f.gone(all...); f.up(partLauncher); f.in(99, func() { f.up(partLive) }) }, false, 0, ""},
		"old one ends after 8 s": {true, later, func(f *fakeStack) { f.in(40, func() { f.gone(all...) }) }, true, 0, ""},
		"half of it is left":     {true, later, func(f *fakeStack) { f.gone(partLauncher, partLive) }, true, 1, ""},
		"stop hung half way":     {true, later, func(f *fakeStack) { f.gone(partLauncher) }, true, 2, ""},
		// Live crashed after the note, its launcher is well: nobody stopped anything
		"launcher brought a new Live": {true, later, func(f *fakeStack) { f.gone(partLive); f.up(partLive); f.parent[f.pid] = f.list[0].pid }, false, 0, ""},
		"launcher brought Live and Push3": {true, later, func(f *fakeStack) { // seen on the Push: 1 s after a crash of Live
			f.gone(partLive, partPush)
			f.in(lookEvery, func() { f.up(partPush, partLive); f.parent[f.pid], f.parent[f.pid-1] = f.list[0].pid, f.list[0].pid })
		}, false, 0, ""},
		"new Live after 20 s": {true, later, func(f *fakeStack) {
			f.gone(partLive)
			f.in(20*lookEvery, func() { f.up(partLive); f.parent[f.pid] = f.list[0].pid })
		}, false, 0, ""},
		"launcher without Live": {true, later, func(f *fakeStack) { f.gone(partLive) }, true, 2, ""},
		"boot brings it":        {true, boot, func(f *fakeStack) { f.gone(all...); f.in(3, func() { f.up(all...) }) }, false, 0, "other"},
		"boot has the numbers":  {true, boot, never, false, 0, "other"},
		"boot does not":         {true, boot, func(f *fakeStack) { f.gone(all...) }, true, 0, "other"},
		// numbers of another boot belong to somebody else now
		"other boot, look-alikes": {true, later, func(f *fakeStack) { f.gone(partLauncher, partLive) }, true, 0, "other"},
		"other boot, Live runs":   {true, later, never, false, 0, "other"},
		"old marker, Live runs":   {true, later, never, false, 0, "none"},
		"old marker, Live off":    {true, later, func(f *fakeStack) { f.gone(all...) }, true, 0, "none"},
		"same boot, but early":    {true, boot, func(f *fakeStack) { f.gone(partLauncher, partLive) }, true, 1, ""},
	} {
		var got calls
		ctl, f := fakeCtl(t, &got, good)
		if c.marker {
			ctl.old = f.list
			if err := ctl.mark(); err != nil {
				t.Fatal(err)
			}
			raw, _ := os.ReadFile(ctl.marker)
			if ctl.old = nil; c.boot == "other" {
				raw = bytes.Replace(raw, []byte("this-boot"), []byte("other-boot"), 1)
			} else if _, rest, _ := bytes.Cut(raw, []byte("\n")); c.boot == "none" {
				raw = rest
			}
			_ = os.WriteFile(ctl.marker, raw, 0o644)
		}
		ctl.BeforeStop = func() { t.Error("stop") }
		c.now(f)
		ctl.Recover(c.up)
		if name == "other boot, look-alikes" { // left alone Push3 goes before a start, by its command line, not by the marker
			f.killed = slices.DeleteFunc(f.killed, func(p proc) bool { return p.part == partPush })
		}
		if c.start != slices.Equal(got.list, []string{"start"}) || !c.start && len(got.list) != 0 || len(f.killed) != c.kills {
			t.Errorf("%s: calls %v, killed %v", name, got.list, f.killed)
		}
		if exists(ctl.marker) || ctl.Busy() || ctl.StartError() != "" || !c.marker && f.looks != 0 {
			t.Errorf("%s: marker %v, busy %v, %d looks, %q", name, exists(ctl.marker), ctl.Busy(), f.looks, ctl.StartError())
		}
	}
	// start fails: marker stays for the next time
	var got calls
	ctl := testCtl(t, nil, &got)
	ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
	_ = os.WriteFile(ctl.marker, nil, 0o644)
	ctl.stack = func(string) error { return errors.New("no") }
	ctl.Recover(later)
	if !exists(ctl.marker) || ctl.StartError() == "" {
		t.Error("forgotten")
	}
}

// A start can say no and run Live all the same. It must not be started over that,
// and the user must not switch Push off.
func TestStartSaysNo(t *testing.T) {
	for good, starts := range map[int]int{1: 1, 3: 3, 4: 3} {
		var got calls
		n := 0
		ctl, _ := fakeCtl(t, &got, func(f *fakeStack, a string) error {
			if a == "stop" {
				f.gone(all...)
				return nil
			}
			if n++; n == good {
				f.up(all...)
			}
			return errors.New("already running")
		})
		restarted(t, ctl, &got)
		if bad := good > 3; n != starts || (ctl.StartError() != "") != bad || exists(ctl.marker) != bad {
			t.Errorf("good at %d: calls %v, page %q, marker %v", good, got.list, ctl.StartError(), exists(ctl.marker))
		}
	}
}

func TestFlagFailsIsShown(t *testing.T) {
	var c calls
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &c)
	dir := filepath.Join(ctl.configRoot, "Live 12.4.25b1")
	ctl.stack = func(a string) error {
		c.list = append(c.list, a)
		if a == "stop" { // gone while Live is stopped
			return os.RemoveAll(dir)
		}
		return nil
	}
	if err := ctl.Restart(true, func(context.Context) error { c.list = append(c.list, "work"); return nil }); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
	msg := ctl.StartError()
	if !strings.HasPrefix(msg, "Plugin scanning could not be switched on: ") || !strings.HasSuffix(msg, "no Live Preferences.cfg found.") {
		t.Errorf("%q", msg)
	}
	if !slices.Equal(c.list, []string{"stop", "work", "start"}) {
		t.Errorf("calls %v", c.list)
	}
}

// Live needs a pause between the end of the old one and the start of the new one,
// whoever starts it.
func TestPauseBeforeStart(t *testing.T) {
	const pause = 60 * time.Millisecond
	for name, run := range map[string]func(ctl *Ctl, f *fakeStack){
		"Recover, old one ends late": func(ctl *Ctl, f *fakeStack) {
			f.in(40, func() { f.gone(all...); f.at[-1]() })
			ctl.Recover(time.Hour)
		},
		"Recover, old one is killed": func(ctl *Ctl, f *fakeStack) {
			f.gone(partLive)
			ctl.Recover(time.Hour)
		},
		"Recover, old one ends in the pause": func(ctl *Ctl, f *fakeStack) {
			f.gone(partLauncher)
			var end time.Time
			kill := ctl.kill
			ctl.kill = func(p proc) { kill(p); end = time.Now().Add(50 * time.Millisecond) }
			ctl.lives = func(p proc) bool { return p.part == partLive && (end.IsZero() || time.Now().Before(end)) }
			ctl.tick = 5 * time.Millisecond // 25 ms for the kill
			ctl.stack = func(a string) error {
				if d := time.Since(end); d < pause {
					t.Errorf("start %v after the end", d)
				}
				return good(f, a)
			}
			ctl.Recover(time.Hour)
		},
		"last one ends just after we gave up": func(ctl *Ctl, f *fakeStack) {
			f.hard = true
			if ctl.awaitGone(true) {
				t.Error("gone?")
			}
			f.gone(all...)
			f.at[-1]()
			_ = ctl.start()
		},
		"old one ends after the 35 s": func(ctl *Ctl, f *fakeStack) {
			ctl.old, f.hard = f.list, true
			f.in(60*lookEvery, func() { f.gone(all...); f.at[-1]() })
			if ctl.awaitGone(true) {
				t.Error("gone?")
			}
			_ = ctl.start()
		},
	} {
		var got calls
		var gone, start time.Time
		ctl, f := fakeCtl(t, &got, func(f *fakeStack, a string) error { start = time.Now(); return good(f, a) })
		f.at[-1] = func() { gone = time.Now() }
		kill := ctl.kill
		ctl.kill = func(p proc) { kill(p); gone = time.Now() }
		ctl.pause, ctl.old = pause, f.list
		_ = ctl.mark()
		run(ctl, f)
		if name == "Recover, old one ends in the pause" { // looks at the time itself
			continue
		}
		if ctl.late {
			t.Errorf("%s: the next start would wait too", name)
		}
		if gone.IsZero() || start.IsZero() || start.Sub(gone) < pause {
			t.Errorf("%s: start %v after the end, killed %v", name, start.Sub(gone), f.killed)
		}
	}
}

// Push Manager and guard died, and the stop script still hangs. It would end Live
// later, when nobody has a marker. So it goes first, and then we look again.
func TestRecoverEndsHungStop(t *testing.T) {
	for name, c := range map[string]struct {
		before, after func(f *fakeStack) // before we end the script, and with it
		calls         []string
		kills         int
	}{
		"it did nothing yet":    {func(*fakeStack) {}, func(*fakeStack) {}, nil, 0},
		"its last kill works":   {func(*fakeStack) {}, func(f *fakeStack) { f.in(2*lookEvery, func() { f.gone(all...) }) }, []string{"start"}, 0},
		"it ended the launcher": {func(*fakeStack) {}, func(f *fakeStack) { f.gone(partLauncher) }, []string{"start"}, 2},
		"all are gone":          {func(f *fakeStack) { f.gone(all...) }, func(*fakeStack) {}, []string{"start"}, 0},
	} {
		var got calls
		ended := 0
		ctl, f := fakeCtl(t, &got, func(f *fakeStack, a string) error {
			if ended != 1 {
				t.Errorf("%s: start while the stop still runs", name)
			}
			return good(f, a)
		})
		ctl.old = f.list
		_ = ctl.mark()
		c.before(f)
		ctl.endStop = func() {
			if ended++; !exists(ctl.marker) {
				t.Errorf("%s: marker went too early", name)
			}
			c.after(f)
		}
		ctl.Recover(time.Hour)
		if ended != 1 || !slices.Equal(got.list, c.calls) || len(f.killed) != c.kills || exists(ctl.marker) || len(f.list) != 3 {
			t.Errorf("%s: %d ends, calls %v, killed %v, marker %v, stack %v", name, ended, got.list, f.killed, exists(ctl.marker), f.list)
		}
	}
}
