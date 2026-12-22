package vst3scan

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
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
	if err := ctl.Restart(false, func() error { c.list = append(c.list, "work"); return nil }); err != nil {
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
	for name, work := range map[string]func() error{
		"error": func() error { return errors.New("boom") },
		"panic": func() error { panic("boom") },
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
	if err := ctl.Restart(true, func() error { c.list = append(c.list, "work"); return nil }); err != nil {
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
	if err := ctl.Restart(true, func() error { seen = ctl.State().State; return nil }); err != nil {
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
