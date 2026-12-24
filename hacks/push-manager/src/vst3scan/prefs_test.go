package vst3scan

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"push-manager/wholefile"
)

func (c *Ctl) prefsFile(t *testing.T) string {
	t.Helper()
	p, err := PrefsPath(c.configRoot)
	if err != nil {
		t.Fatal(err)
	}
	return p
}

// Live saves its settings until it is stopped. The switch must change one byte
// of that file, not bring back the one from before.
func TestFlagUsesFreshFile(t *testing.T) {
	fresh := append([]byte("Live saved this just now"), sampleCfg(0)...)
	for name, c := range map[string]struct{ now, want []byte }{
		"saved":          {fresh, append([]byte("Live saved this just now"), sampleCfg(1)...)},
		"on already":     {append([]byte("x"), sampleCfg(1)...), append([]byte("x"), sampleCfg(1)...)},
		"layout is bad":  {[]byte("another format"), []byte("another format")},
		"nothing in it":  {[]byte{}, []byte{}},
		"nothing is new": {sampleCfg(0), sampleCfg(1)},
	} {
		for how, start := range map[string]func(*Ctl) error{
			"switch":  func(ctl *Ctl) error { _, err := ctl.Set(true); return err },
			"restart": func(ctl *Ctl) error { return ctl.Restart(true, nil) },
		} {
			var got calls
			ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &got)
			p := ctl.prefsFile(t)
			ctl.stack = func(a string) error {
				got.list = append(got.list, a)
				if a == "stop" {
					return os.WriteFile(p, c.now, 0o600)
				}
				return nil
			}
			if err := start(ctl); err != nil {
				t.Fatal(err)
			}
			waitIdle(t, ctl)
			if data, _ := os.ReadFile(p); !bytes.Equal(data, c.want) {
				t.Errorf("%s, %s: file is %q", name, how, data)
			}
			if !slices.Equal(got.list, []string{"stop", "start"}) {
				t.Errorf("%s, %s: calls %v", name, how, got.list)
			}
			bad := !bytes.Contains(c.now, marker)
			if msg := ctl.StartError(); bad != strings.HasPrefix(msg, "Plugin scanning could not be switched on: unexpected Preferences.cfg layout") {
				t.Errorf("%s, %s: page says %q", name, how, msg)
			}
			// good backup is not lost for a bad file
			if bak, _ := os.ReadFile(ctl.backupPath); !bytes.Contains(bak, marker) {
				t.Errorf("%s, %s: backup is %q", name, how, bak)
			}
		}
	}
}

// Both files must live through a power cut: data on the disk before the name.
func TestPrefsAreSynced(t *testing.T) {
	var got calls
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &got)
	p := ctl.prefsFile(t)
	if err := os.MkdirAll(filepath.Dir(ctl.backupPath), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(ctl.backupPath, sampleCfg(1), 0o644); err != nil {
		t.Fatal(err)
	}
	steps := map[string][]string{}
	wholefile.Before = func(step, path string) error {
		steps[path] = append(steps[path], step)
		// at each moment: both files whole
		for _, f := range []string{p, ctl.backupPath} {
			if data, _ := os.ReadFile(f); !bytes.Equal(data, sampleCfg(0)) && !bytes.Equal(data, sampleCfg(1)) {
				t.Errorf("before %s of %s: %s is %q", step, path, f, data)
			}
		}
		return nil
	}
	defer func() { wholefile.Before = nil }()
	if _, err := ctl.Set(true); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, ctl)
	all := []string{wholefile.WriteNew, wholefile.Sync, wholefile.Rename, wholefile.SyncFolder}
	if !slices.Equal(steps[p], all) {
		t.Errorf("Preferences.cfg: %v", steps[p])
	}
	if s := steps[ctl.backupPath]; len(s) < 4 || !slices.Equal(s[:4], all) {
		t.Errorf("backup: %v", s)
	}
	if fi, _ := os.Stat(p); fi.Mode().Perm() != 0o644 || ctl.State().State != "on" {
		t.Errorf("%v %+v", fi.Mode(), ctl.State())
	}
}

// A file whose flag cannot be read never replaces a good backup.
func TestBackupOnlyOfGoodFile(t *testing.T) {
	ctl := testCtl(t, map[string]byte{"Live 12.4.25b1": 0}, &calls{})
	_ = os.MkdirAll(filepath.Dir(ctl.backupPath), 0o755)
	_ = os.WriteFile(ctl.backupPath, sampleCfg(1), 0o644)
	_ = os.WriteFile(ctl.prefsFile(t), []byte("bad"), 0o644)
	if _, err := ctl.Set(true); !errors.Is(err, ErrLayout) {
		t.Fatal(err)
	}
	if data, _ := os.ReadFile(ctl.backupPath); !bytes.Equal(data, sampleCfg(1)) {
		t.Errorf("backup is %q", data)
	}
}
