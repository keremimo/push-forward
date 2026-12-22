package pluginracks

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const appcDir = "Plug-In Configurations/VST3s"

func (e *env) withConfigs() string {
	e.cfg.ConfigRoot = filepath.Join(e.dir, "User Library", "Defaults")
	e.cfg.ConfigState = filepath.Join(e.dir, "configs.json")
	return filepath.Join(e.cfg.ConfigRoot, appcDir)
}

func appc(root, vendor, name string) string { return filepath.Join(root, vendor, name, "Default.appc") }

func TestLiveVendor(t *testing.T) {
	for in, want := range map[string]string{
		"Valhalla DSP, LLC": "Valhalla DSP", "Acme Inc.": "Acme", "Acme Inc": "Acme", "Foo GmbH": "Foo",
		"Foo, Ltd.": "Foo", "Surge Synth Team": "Surge Synth Team", "LLC": "LLC", "u-he": "u-he",
	} {
		if got := liveVendor(in); got != want {
			t.Errorf("%q: got %q want %q", in, got, want)
		}
	}
}

func TestConfigWritten(t *testing.T) {
	e := newEnv(t)
	root := e.withConfigs()
	e.add("56535473"+"4D617376"+"616C6861"+"6C6C6173", "My Verb", "Acme, LLC", "effect",
		Param{ID: 1, Title: "Bypass", Flags: flagAuto | flagBypass}, Param{ID: 7, Title: "Mix", Flags: 1}, Param{ID: 4294967295, Title: "Size", Flags: 1})
	e.run.plugins[0].Vendor = "Acme, LLC"
	if r := Sync(e.cfg); len(r.Errors) != 0 || r.Written != 2 {
		t.Fatalf("%+v", r)
	}
	data, err := os.ReadFile(appc(root, "Acme", "My Verb"))
	if err != nil {
		t.Fatal(err)
	}
	var d struct {
		ID       string `json:"id"`
		DeviceID string `json:"device-id"`
		Groups   []struct {
			Parameters []struct {
				Name string `json:"name"`
				ID   uint32 `json:"id"`
				X    int    `json:"x-slot"`
				Y    int    `json:"y-slot"`
			} `json:"parameters"`
		} `json:"groups"`
	}
	if err := json.Unmarshal(data, &d); err != nil {
		t.Fatal(err)
	}
	if d.ID != "application/vnd.ableton.plugin-configuration" ||
		d.DeviceID != "device:vst3:audiofx:56535473-4d61-7376-616c-68616c6c6173?n=My%20Verb" {
		t.Fatalf("%+v", d)
	}
	ps := d.Groups[0].Parameters
	if len(ps) != 2 || ps[0].Name != "Mix" || ps[1].ID != 4294967295 || ps[1].Y != 1 {
		t.Fatalf("%+v", ps)
	}
	if r := Sync(e.cfg); r.Written != 0 {
		t.Fatalf("second run wrote again: %+v", r)
	}
}

// A file the user made, or put over ours, is never written or removed.
func TestConfigUserFileWins(t *testing.T) {
	e := newEnv(t)
	root := e.withConfigs()
	for i, n := range []string{"Before", "After"} {
		e.add([]string{uidA, uidB}[i], n, "Acme", "effect", Param{ID: 7, Title: "Mix", Flags: 1})
		e.run.plugins[i].Vendor = "Acme"
	}
	os.MkdirAll(filepath.Dir(appc(root, "Acme", "Before")), 0o755)
	os.WriteFile(appc(root, "Acme", "Before"), []byte("mine"), 0o644)
	Sync(e.cfg)
	os.WriteFile(appc(root, "Acme", "After"), []byte("mine"), 0o644)
	Sync(e.cfg)
	Clear(e.cfg)
	for _, n := range []string{"Before", "After"} {
		if d, _ := os.ReadFile(appc(root, "Acme", n)); string(d) != "mine" {
			t.Errorf("%s: %q", n, d)
		}
	}
}

func TestConfigUpdatedRemovedCleared(t *testing.T) {
	e := newEnv(t)
	root := e.withConfigs()
	b := e.add(uidA, "Verb", "Acme", "effect", Param{ID: 7, Title: "Mix", Flags: 1})
	e.add(uidB, "Other", "Acme", "effect", Param{ID: 7, Title: "Mix", Flags: 1})
	e.run.plugins[0].Vendor, e.run.plugins[1].Vendor = "Acme", "Acme"
	Sync(e.cfg)
	// plugin update: new parameter
	os.Remove(e.cfg.CacheFile)
	e.run.infos[b].Classes[0].Params[0].Title = "Blend"
	Sync(e.cfg)
	if d, _ := os.ReadFile(appc(root, "Acme", "Verb")); !strings.Contains(string(d), "Blend") {
		t.Fatalf("not updated: %s", d)
	}
	// a plugin that cannot be read now keeps its file
	os.Remove(e.cfg.CacheFile)
	e.run.failInfo[b] = true
	Sync(e.cfg)
	if !exists(appc(root, "Acme", "Verb")) {
		t.Fatal("failed plugin lost its file")
	}
	// gone from Live's list
	e.run.plugins = e.run.plugins[1:]
	Sync(e.cfg)
	if exists(filepath.Join(root, "Acme", "Verb")) || !exists(appc(root, "Acme", "Other")) {
		t.Fatal("wrong file removed")
	}
	Clear(e.cfg)
	if exists(filepath.Join(e.cfg.ConfigRoot, "Plug-In Configurations")) || exists(e.cfg.ConfigState) {
		t.Fatal("clear left something")
	}
}

func TestConfigBadNamesAndSymlink(t *testing.T) {
	e := newEnv(t)
	root := e.withConfigs()
	for i, v := range []string{"../..", "", "Linked"} {
		e.add([]string{uidA, uidB, uidC}[i], "P"+string(rune('0'+i)), "x", "effect", Param{ID: 7, Title: "Mix", Flags: 1})
		e.run.plugins[i].Vendor = v
	}
	out := t.TempDir()
	os.MkdirAll(root, 0o755)
	os.Symlink(out, filepath.Join(root, "Linked"))
	Sync(e.cfg)
	if l, _ := os.ReadDir(out); len(l) != 0 {
		t.Fatal("wrote through a symlink")
	}
	if l, _ := os.ReadDir(root); len(l) != 1 {
		t.Fatalf("unexpected folders %v", l)
	}
}

// A state file that does not parse: change nothing, say so.
func TestConfigCorruptState(t *testing.T) {
	e := newEnv(t)
	root := e.withConfigs()
	e.add(uidA, "Verb", "Acme", "effect", Param{ID: 7, Title: "Mix", Flags: 1})
	e.run.plugins[0].Vendor = "Acme"
	os.WriteFile(e.cfg.ConfigState, []byte("{"), 0o644)
	if r := Sync(e.cfg); len(r.Errors) != 1 || exists(appc(root, "Acme", "Verb")) {
		t.Fatalf("%+v", r)
	}
}
