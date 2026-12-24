package vst3scan

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"
)

// Our own restart must not count as a failed start: a note before the stop,
// a new one before each start (the first can be too old by then).
func TestPlannedBeforeStopAndStart(t *testing.T) {
	for name, c := range map[string]struct {
		planned func() error
		starts  int // that fail
		calls   []string
	}{
		"note":        {func() error { return nil }, 0, []string{"planned", "stop", "planned", "start"}},
		"start again": {func() error { return nil }, 1, []string{"planned", "stop", "planned", "start", "planned", "start"}},
		"note fails":  {func() error { return errors.New("no") }, 0, []string{"planned", "stop", "planned", "start"}},
		"note panics": {func() error { panic("no") }, 0, []string{"planned", "stop", "planned", "start"}},
	} {
		var got calls
		ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 1}, &got)
		ctl.Planned = func() error { got.list = append(got.list, "planned"); return c.planned() }
		fails := c.starts
		ctl.stack = func(a string) error {
			got.list = append(got.list, a)
			if a == "start" && fails > 0 {
				fails--
				return errors.New("no")
			}
			return nil
		}
		if err := ctl.Restart(false, nil); err != nil {
			t.Fatal(err)
		}
		waitIdle(t, ctl)
		if !slices.Equal(got.list, c.calls) {
			t.Errorf("%s: %v", name, got.list)
		}
	}

	// Live left stopped by a push-manager that died
	var got calls
	ctl := testCtl(t, nil, &got)
	ctl.marker = filepath.Join(t.TempDir(), "live-stopped")
	if err := ctl.mark(); err != nil {
		t.Fatal(err)
	}
	ctl.Planned = func() error { got.list = append(got.list, "planned"); return nil }
	ctl.Recover(time.Hour)
	if !slices.Equal(got.list, []string{"planned", "start"}) {
		t.Errorf("recover: %v", got.list)
	}
}

// After a Push Manager that died: is its guard at work?
func TestGuarded(t *testing.T) {
	c := &Ctl{marker: filepath.Join(t.TempDir(), "live-stopped")}
	is := func(what string, want bool) {
		t.Helper()
		if got := c.Guarded(180 * time.Second); got != want {
			t.Errorf("%s: %v", what, got)
		}
	}
	is("no marker", false)
	aged := func(age time.Duration) {
		t.Helper()
		if err := errors.Join(os.WriteFile(c.marker, nil, 0o644), os.Chtimes(c.marker, time.Time{}, time.Now().Add(-age))); err != nil {
			t.Fatal(err)
		}
	}
	aged(10 * time.Second)
	is("10 s", true)
	aged(200 * time.Second)
	is("200 s", false)
	f, err := c.lock()
	if err != nil {
		t.Fatal(err)
	}
	is("200 s, and a guard has it", true)
	f.Close()
	is("guard gone", false)
	aged(-time.Hour)
	is("from the future", false)
}
