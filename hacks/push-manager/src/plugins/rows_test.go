package plugins

import (
	"path/filepath"
	"reflect"
	"testing"
)

func TestRows(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	r.Homepage = "https://vital.audio"
	r.Package.URL, r.Presets[1].URL = "https://a.example/x.zip", "https://b.example/y.zip"
	r.Package.Size, r.Presets[1].Size = 100, 20
	none := Recipe{ID: "none", Name: "None", Package: Package{URL: "https://a.example/n", Size: 5, Bundles: []string{"x/None.vst3"}},
		Presets: []PresetSource{{Name: "P", URL: "https://a.example/p", Size: 1}}}
	row := func(id, name string) Row { return Row{ID: id, Name: name, Hosts: []string{}, Packs: []RowPack{}} }
	want := func(st State, w ...Row) {
		t.Helper()
		if got := sh.Rows(st, []Recipe{none, r}); !reflect.DeepEqual(got, w) {
			t.Fatalf("got  %+v\nwant %+v", got, w)
		}
	}
	n := row("none", "None")
	n.Size, n.Hosts, n.Recipe = 6, []string{"a.example"}, true
	v := row("vital", "Vital")
	v.Kind, v.Homepage, v.Size, v.Hosts, v.Recipe = "synth", "https://vital.audio", 120, []string{"a.example", "b.example"}, true
	want(State{}, n, v)

	// copied by hand: the second bundle of the recipe gets no row
	sh.put(sh.vst3("Vital FX.vst3"+so), "x")
	sh.put(sh.vst3("zeta.vst3"+so), "x")
	sh.put(sh.vst3("yabridge/Alpha.vst3"+so), "x")
	sh.put(sh.vst3("Hack.vst3/livedevice.json"), "{}")
	sh.put(sh.vst3("deep/er/No.vst3"+so), "x")
	v.Installed = true
	a, z := row("disk:yabridge/Alpha.vst3", "Alpha"), row("disk:zeta.vst3", "zeta")
	a.Installed, z.Installed = true, true
	mine := Pack{Plugin: "zeta", Name: "Mine", Source: "user", Files: map[string]string{"/a": "", "/b": ""}, Same: 3}
	gone := Pack{Plugin: "Gone", Name: "Old", Source: "user", Files: map[string]string{"/c": ""}}
	z.Packs = []RowPack{{"zeta", "Mine", "user", 5, 3}}
	g := row("packs:Gone", "Gone")
	g.Packs = []RowPack{{"Gone", "Old", "user", 1, 0}}
	st := State{Packs: []Pack{mine, gone, {Plugin: "Gone", Name: "Half", Removing: true}}}
	want(st, n, v, a, g, z)
	if st.NeedsRestart() {
		t.Error("restart needed")
	}

	// ours, with a staged bundle, and one that Add put in
	st.Plugins = []Plugin{
		{ID: "vital", Name: "Vital", Phase: "staged", Bundles: map[string]string{filepath.Join(sh.staged(), "Vital.vst3"): ""}},
		{ID: "user-zeta", Name: "zeta", Phase: "ready", Bundles: map[string]string{sh.vst3("zeta.vst3"): ""}},
		{ID: "user-none", Name: "None", Phase: "removing", Bundles: map[string]string{sh.vst3("None.vst3"): ""}},
	}
	v.Phase, v.Managed = "staged", true
	z.ID, z.Phase, z.Managed = "user-zeta", "ready", true
	n.Phase, n.Managed = "removing", true // a bundle of the recipe, not there any more
	v.Installed = true
	want(st, n, v, a, g, z)
	for phase, need := range map[string]bool{"ready": false, "restart": true, "removing": true, "staged": true} {
		if got := (State{Plugins: []Plugin{{Phase: "ready"}, {Phase: phase}}}).NeedsRestart(); got != need {
			t.Errorf("%s: %v", phase, got)
		}
	}
}
