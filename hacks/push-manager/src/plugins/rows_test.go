package plugins

import (
	"context"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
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
	row := func(id, name string) Row {
		return Row{ID: id, Name: name, Hosts: []string{}, Packs: []RowPack{}, Missing: NoneMissing()}
	}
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
	v.Missing = Missing{[]string{"Factory", "muted.io"}, 120, []string{"a.example", "b.example"}, []string{}}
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

// What Install would download for the presets that are not here.
func TestRowsMissing(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe() // presets: one set in the package, one with its own address
	r.Package.URL, r.Presets[1].URL = "https://a.example/x.zip", "https://b.example/y.zip"
	r.Package.Size, r.Presets[1].Size = 100, 20
	inside, extra := r.Presets[0].Name, r.Presets[1].Name
	ours := Plugin{ID: r.ID, Name: r.Name, Version: r.Package.Version, Phase: "ready", Bundles: map[string]string{}}
	for _, b := range r.Package.Bundles {
		path := sh.vst3(filepath.Base(b))
		sh.put(filepath.Join(path, "a"), "x")
		ours.Bundles[path] = ""
	}
	pack := func(name string) Pack { return Pack{Plugin: r.Name, Name: name, Source: "recipe"} }
	change := func(do func(*Plugin)) []Plugin { p := ours; do(&p); return []Plugin{p} }
	mine := []Plugin{ours}
	none := NoneMissing()
	pkg, own := []string{"a.example"}, []string{"b.example"}
	both := []string{"a.example", "b.example"}
	for _, c := range []struct {
		name string
		st   State
		want Missing
	}{
		{"none", State{Plugins: mine, Packs: []Pack{pack(inside), pack(extra)}}, none},
		{"none, one with a number", State{Plugins: mine, Packs: []Pack{pack(inside), pack(extra + " (2)")}}, none},
		{"own address", State{Plugins: mine, Packs: []Pack{pack(inside)}}, Missing{[]string{extra}, 20, own, []string{}}},
		{"in the package", State{Plugins: mine, Packs: []Pack{pack(extra)}}, Missing{[]string{inside}, 100, pkg, []string{}}},
		{"both", State{Plugins: mine}, Missing{[]string{inside, extra}, 120, both, []string{}}},
		{"the user's own set has the name", State{Plugins: mine, Packs: []Pack{pack(inside), {Plugin: r.Name, Name: extra, Source: "user"}}},
			Missing{[]string{extra}, 20, own, []string{}}},
		{"just installed", State{Plugins: change(func(p *Plugin) { p.Phase = "restart" }), Packs: []Pack{pack(inside)}}, Missing{[]string{extra}, 20, own, []string{}}},
		// Install brings the plugin again too
		{"other version", State{Plugins: change(func(p *Plugin) { p.Version = "0" }), Packs: []Pack{pack(inside)}}, Missing{[]string{extra}, 120, both, []string{}}},
		{"put in by Add", State{Plugins: change(func(p *Plugin) { p.ID = "user-vital" }), Packs: []Pack{pack(inside)}}, Missing{[]string{extra}, 120, both, []string{}}},
		{"one bundle gone", State{Plugins: change(func(p *Plugin) { p.Bundles = map[string]string{sh.vst3("Vital.vst3"): ""} }), Packs: []Pack{pack(inside)}},
			Missing{[]string{extra}, 120, both, []string{}}},
		// Keep it is an Install
		{"leaving", State{Plugins: change(func(p *Plugin) { p.Phase = "removing" }), Packs: []Pack{pack(inside)}}, Missing{[]string{extra}, 20, own, []string{}}},
		{"leaving, all there", State{Plugins: change(func(p *Plugin) { p.Phase = "removing" }), Packs: []Pack{pack(inside), pack(extra)}}, none},
		{"no presets missing, other version", State{Plugins: change(func(p *Plugin) { p.Phase, p.Version = "removing", "0" }), Packs: []Pack{pack(inside), pack(extra)}},
			Missing{[]string{}, 100, pkg, []string{}}},
		{"one removed by the user", State{Plugins: change(func(p *Plugin) { p.RemovedPacks = []string{extra + " (2)", "Old"} })},
			Missing{[]string{inside, extra}, 120, both, []string{extra}}},
		{"removed, and back", State{Plugins: change(func(p *Plugin) { p.RemovedPacks = []string{extra} }), Packs: []Pack{pack(inside), pack(extra)}}, none},
		{"not ours", State{}, none},
		{"files gone", State{Plugins: change(func(p *Plugin) { p.Bundles = map[string]string{"/no/Vital.vst3": ""} })}, none},
	} {
		if c.name == "files gone" {
			for _, b := range r.Package.Bundles {
				if err := os.RemoveAll(sh.vst3(filepath.Base(b))); err != nil {
					t.Fatal(err)
				}
			}
		}
		if got := sh.Rows(c.st, []Recipe{r})[0].Missing; !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s: got %+v, want %+v", c.name, got, c.want)
		}
	}
}

// A set that could not be downloaded shows at once, and one that was removed.
// The next Install downloads exactly what the row said.
func TestMissingAfterInstall(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	bad := r
	bad.Presets = slices.Clone(r.Presets)
	bad.Presets[1].SHA256 = "no"
	if res := sh.install(bad); len(res.Notes) == 0 {
		t.Fatal("no note about the presets")
	}
	missing := func() Missing {
		t.Helper()
		st, err := sh.Load()
		sh.ok(err)
		return sh.Rows(st, []Recipe{r})[0].Missing
	}
	again := func(name string, size int64, download string) {
		t.Helper()
		if m := missing(); !slices.Equal(m.Names, []string{name}) || m.Size != size {
			t.Errorf("%s: %+v", name, m)
		}
		var got []string
		_, err := sh.Install(context.Background(), r, func(step string, _, _ int64) {
			if strings.HasPrefix(step, "Downloading") && !slices.Contains(got, step) {
				got = append(got, step)
			}
		})
		sh.ok(err)
		if !slices.Equal(got, []string{download}) {
			t.Errorf("%s: %q", name, got)
		}
		if m := missing(); !reflect.DeepEqual(m, NoneMissing()) {
			t.Errorf("%s: still missing: %+v", name, m)
		}
	}
	again("muted.io", r.Presets[1].Size, "Downloading presets from muted.io")
	_, err := sh.RemovePack("Vital", "Factory")
	sh.ok(err)
	again("Factory", r.Package.Size, "Downloading Vital")
}

// The page nags about a set that failed, not about one the user removed.
func TestRemovedSetIsRemembered(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	const set = "muted.io"
	bad := r
	bad.Presets = slices.Clone(r.Presets)
	bad.Presets[1].SHA256 = "no"
	ctx := context.Background()
	want := func(when string, names, removed []string) {
		t.Helper()
		st, err := sh.Load()
		sh.ok(err)
		m := sh.Rows(st, []Recipe{r})[0].Missing
		if !slices.Equal(m.Names, names) || !slices.Equal(m.Removed, removed) {
			t.Errorf("%s: %+v", when, m)
		}
	}
	remove := func() {
		t.Helper()
		_, err := sh.RemovePack("Vital", set)
		sh.ok(err)
	}
	sh.install(bad)
	want("download failed", []string{set}, nil)
	sh.install(r)
	want("all there", nil, nil)
	remove()
	want("removed", []string{set}, []string{set})

	// stopped after the set was added: taken back, that is no removal and no failure
	stop, cancel := context.WithCancel(ctx)
	defer cancel()
	more := r
	more.Presets = append(slices.Clone(r.Presets), PresetSource{Name: "More", URL: r.Presets[1].URL, SHA256: r.Presets[1].SHA256, Size: r.Presets[1].Size, From: "**"})
	if _, err := sh.Install(stop, more, func(step string, _, _ int64) {
		if strings.HasSuffix(step, "More") {
			cancel()
		}
	}); err == nil {
		t.Fatal("not stopped")
	}
	want("stopped", []string{set}, []string{set})

	sh.install(bad)
	want("asked for again, failed", []string{set}, nil)
	sh.install(r)
	remove()
	sh.install(r)
	want("back", nil, nil)
	st, err := sh.Load()
	sh.ok(err)
	if len(st.Plugins[0].RemovedPacks) != 0 {
		t.Errorf("still remembered: %q", st.Plugins[0].RemovedPacks)
	}

	// the page asks before Keep it, so the list is there
	remove()
	sh.ok(sh.MarkRemove("vital"))
	want("leaving", []string{set}, []string{set})
}
