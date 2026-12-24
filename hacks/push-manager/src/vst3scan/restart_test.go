package vst3scan

import (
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
	for name, c := range map[string]struct {
		marker bool
		up     time.Duration
		alive  int // from this look on; -1 never
		start  bool
	}{
		"no marker":            {false, later, -1, false},
		"stopped, new process": {true, later, -1, true},
		"runs":                 {true, later, 0, false},
		"boot brings it":       {true, boot, 3, false},
		"boot does not":        {true, boot, -1, true},
	} {
		var got calls
		ctl := testCtl(t, nil, &got)
		ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
		if c.marker {
			_ = os.WriteFile(ctl.marker, nil, 0o644)
		}
		looks := 0
		ctl.Running = func() (bool, error) {
			if !ctl.Busy() {
				t.Errorf("%s: not busy", name)
			}
			looks++
			return c.alive >= 0 && looks > c.alive || len(got.list) > 0, nil // a start brings it
		}
		ctl.Recover(c.up)
		if c.start != slices.Equal(got.list, []string{"start"}) || !c.start && len(got.list) != 0 {
			t.Errorf("%s: calls %v", name, got.list)
		}
		if exists(ctl.marker) || ctl.Busy() || !c.marker && looks != 0 {
			t.Errorf("%s: marker %v, busy %v, %d looks", name, exists(ctl.marker), ctl.Busy(), looks)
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

// A start can fail because Live runs, or run it and fail all the same. Live
// must not be started over it, and the user must not switch Push off.
func TestStartLooksForLive(t *testing.T) {
	for name, c := range map[string]struct {
		stopFails bool
		runsAfter int // starts until Live runs; -1 never
		calls     []string
	}{
		"runs all the same":  {false, 1, []string{"stop", "work", "start"}},
		"runs after the 3rd": {false, 3, []string{"stop", "work", "start", "start", "start"}},
		"does not run":       {false, -1, []string{"stop", "work", "start", "start", "start"}},
		"was never stopped":  {true, 0, []string{"stop"}},
	} {
		var got calls
		ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 1}, &got)
		ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
		starts := 0
		ctl.Running = func() (bool, error) { return c.runsAfter >= 0 && starts >= c.runsAfter, nil }
		ctl.stack = func(a string) error {
			got.list = append(got.list, a)
			if a == "stop" && !c.stopFails {
				return nil
			}
			if a == "start" {
				starts++
			}
			return errors.New("already running")
		}
		if err := ctl.Restart(false, func(context.Context) error { got.list = append(got.list, "work"); return nil }); err != nil {
			t.Fatal(err)
		}
		waitIdle(t, ctl)
		bad := c.runsAfter < 0
		// a failed stop is told, a start that failed over a running Live is not
		if !slices.Equal(got.list, c.calls) || (ctl.StartError() != "") != (bad || c.stopFails) || exists(ctl.marker) != bad {
			t.Errorf("%s: calls %v, error %q, marker %v", name, got.list, ctl.StartError(), exists(ctl.marker))
		}
	}
}

// The steps run only when Live is known to be gone. Else the page says why not.
func TestStopFails(t *testing.T) {
	const why = "Live could not be stopped, so no plugin changed."
	for name, c := range map[string]struct {
		known bool
		gone  int // looks until Live is gone; -1 never
		calls []string
		msg   string
	}{
		"gone":      {true, 0, []string{"stop", "work", "start"}, ""},
		"gone soon": {true, 5, []string{"stop", "work", "start"}, ""},
		"runs":      {true, -1, []string{"stop"}, why},
		"who knows": {false, 0, []string{"stop", "start"}, why},
	} {
		var got calls
		ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 1}, &got)
		fails, looks, started := true, 0, false
		if c.known {
			ctl.Running = func() (bool, error) { looks++; return started || c.gone < 0 || looks <= c.gone, nil }
		}
		ctl.stack = func(a string) error {
			got.list = append(got.list, a)
			started = a == "start"
			if a == "stop" && fails {
				return errors.New("killall: no process")
			}
			return nil
		}
		restart := func() {
			t.Helper()
			if err := ctl.Restart(false, func(context.Context) error { got.list = append(got.list, "work"); return nil }); err != nil {
				t.Fatal(err)
			}
			waitIdle(t, ctl)
		}
		restart()
		if !slices.Equal(got.list, c.calls) || ctl.StartError() != c.msg {
			t.Errorf("%s: calls %v, error %q", name, got.list, ctl.StartError())
		}
		fails = false // next restart clears it
		restart()
		if ctl.StartError() != "" {
			t.Errorf("%s: stays: %q", name, ctl.StartError())
		}
	}
	if c := New(); c.tick/lookEvery*lookTimes != 3*time.Second {
		t.Error("does not look for 3 s")
	}
	if c := New(); c.tick/lookEvery*upTimes != 5*time.Second {
		t.Error("does not look for 5 s")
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
