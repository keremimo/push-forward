package plugins

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"
)

const so = "/" + linuxFile

func (sh *shop) inStaged(name string) string { return filepath.Join(sh.Dir, "staged", name) }

// noted collects what the user gets told.
func (sh *shop) noted() *[]string {
	var got []string
	sh.Note = func(s string) { got = append(got, s) }
	return &got
}

func (sh *shop) wantPhase(id, phase string) Plugin {
	sh.t.Helper()
	st := sh.state()
	i := slices.IndexFunc(st.Plugins, func(p Plugin) bool { return p.ID == id })
	if i < 0 && phase == "" {
		return Plugin{}
	}
	if i < 0 || st.Plugins[i].Phase != phase {
		sh.t.Fatalf("want %s in phase %q: %+v", id, phase, st.Plugins)
	}
	return st.Plugins[i]
}

// wantBundles: the keys of p are in VST3Dir with the hash of what is there.
func (sh *shop) wantBundles(p Plugin, names ...string) {
	sh.t.Helper()
	if len(p.Bundles) != len(names) {
		sh.t.Fatalf("bundles %v, want %v", p.Bundles, names)
	}
	for _, n := range names {
		if got, err := hashTree(sh.vst3(n)); err != nil || p.Bundles[sh.vst3(n)] != got {
			sh.t.Fatalf("%s: %v, state %v", n, err, p.Bundles)
		}
	}
}

func (sh *shop) nothingStaged() {
	sh.t.Helper()
	if got := tree(sh.t, sh.staged()); len(got) != 0 {
		sh.t.Fatalf("staged %q", got)
	}
}

func TestApplyRestartIsReady(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.recipe())
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantBundles(sh.wantPhase("vital", "ready"), "Vital.vst3", "Vital FX.vst3")
}

func TestApplySwapsStaged(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.install(r)
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	r.Package.Version = "2"
	r.Package.URL, r.Package.SHA256, r.Package.Size = sh.serve("/2.zip", zipped(t, "lib/Vital.vst3"+so, "two", "lib/Vital FX.vst3"+so, "fx2"))
	sh.install(r)
	sh.wantPhase("vital", "staged")
	got := sh.noted()
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantFile(sh.vst3("Vital.vst3"+so), "two")
	sh.wantFile(sh.vst3("Vital FX.vst3"+so), "fx2")
	sh.wantBundles(sh.wantPhase("vital", "ready"), "Vital.vst3", "Vital FX.vst3")
	sh.nothingStaged()
	if len(*got) != 0 || exists(filepath.Join(sh.Dir, "replaced")) {
		t.Errorf("%q", *got)
	}
	// old ones wait in tmp until Live is back; job folders are not touched
	if len(tree(t, filepath.Join(sh.Dir, "tmp"))) == 0 {
		t.Error("tmp is empty")
	}
	job := sh.put(filepath.Join(sh.Dir, "tmp", "job-1", "a"), "x")
	sh.ok(sh.Tidy())
	if got := tree(t, filepath.Join(sh.Dir, "tmp")); len(got) != 2 || !exists(job) {
		t.Errorf("tmp %q", got)
	}
}

// A bundle copied by hand, or changed since: kept, never deleted.
func TestApplyKeepsUsersCopy(t *testing.T) {
	sh := newShop(t)
	kept := filepath.Join(sh.Dir, "replaced", "Vital.vst3"+so)
	sh.put(sh.vst3("Vital.vst3"+so), "by hand")
	sh.install(sh.recipe())
	got := sh.noted()
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantFile(sh.vst3("Vital.vst3"+so), "one")
	sh.wantFile(kept, "by hand")
	sh.wantBundles(sh.wantPhase("vital", "ready"), "Vital.vst3", "Vital FX.vst3")
	if len(*got) != 1 || !strings.Contains((*got)[0], filepath.Join(sh.Dir, "replaced")) {
		t.Errorf("%q", *got)
	}
	sh.put(sh.vst3("Vital.vst3"+so), "changed")
	sh.install(sh.recipe())
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.ok(sh.Tidy())
	sh.wantFile(sh.vst3("Vital.vst3"+so), "one")
	// both copies: nothing leaves replaced/
	second := filepath.Join(sh.Dir, "replaced", "Vital (2).vst3")
	sh.wantFile(kept, "by hand")
	sh.wantFile(second+so, "changed")
	if len(*got) != 2 || !strings.HasSuffix((*got)[1], second+".") {
		t.Errorf("%q", *got)
	}
}

func TestApplyRemovesOnlyOurs(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.recipe())
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.addFiles("Mine.vital", `{"preset_style": "Lead", "settings": {"volume": 3}}`)
	other := sh.put(sh.vst3("Other.vst3"+so), "other")
	changed := sh.preset("Vital", "Factory", "Bass - One.vstpreset")
	sh.put(changed, "changed")
	wantErr(t, sh.MarkRemove("other"), "not installed by Push Manager")
	sh.ok(sh.MarkRemove("vital"))
	sh.ok(sh.MarkRemove("vital"))
	sh.wantPhase("vital", "removing")
	sh.wantFile(sh.vst3("Vital.vst3"+so), "one") // only at the restart
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantPhase("vital", "")
	if got := tree(t, sh.VST3Dir); slices.Contains(got, "Vital.vst3") || slices.Contains(got, "Vital FX.vst3") || !exists(other) {
		t.Errorf("%q", got)
	}
	// slow work waits for Live
	st := sh.state()
	if len(st.Packs) != 3 || !st.Packs[0].Removing || !st.Packs[1].Removing || st.Packs[2].Removing || !exists(sh.preset("Vital", "muted.io")) {
		t.Errorf("%+v", st.Packs)
	}
	sh.ok(sh.Tidy())
	st = sh.state()
	if len(st.Packs) != 1 || st.Packs[0].Source != "user" {
		t.Errorf("%+v", st.Packs)
	}
	sh.wantTree("Vital", "Vital/Factory", "Vital/Factory/Bass - One.vstpreset", "Vital/Mine", "Vital/Mine/Lead - Mine.vstpreset")
	sh.wantFile(changed, "changed")
}

func TestApplyLeavesChangedBundle(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.recipe())
	sh.put(sh.vst3("Vital.vst3"+so), "changed")
	sh.ok(sh.MarkRemove("vital")) // phase restart
	got := sh.noted()
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantPhase("vital", "")
	sh.wantFile(sh.vst3("Vital.vst3"+so), "changed")
	if exists(sh.vst3("Vital FX.vst3")) || len(*got) != 1 || !strings.Contains((*got)[0], "Vital.vst3 was changed") {
		t.Errorf("%q", *got)
	}
	sh.ok(sh.Tidy())
	sh.wantTree()
}

func TestRemoveStaged(t *testing.T) {
	sh := newShop(t)
	sh.put(sh.vst3("Vital.vst3"+so), "by hand")
	r := sh.recipe()
	sh.install(r)
	sh.ok(sh.MarkRemove("vital"))
	sh.install(r) // takes it back
	sh.wantPhase("vital", "staged")
	sh.ok(sh.MarkRemove("vital"))
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantPhase("vital", "")
	sh.ok(sh.Tidy())
	sh.wantFile(sh.vst3("Vital.vst3"+so), "by hand")
	sh.nothingStaged()
	sh.wantTree()
}

func TestInstallTakesBackRemoval(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.install(r)
	for _, phase := range []string{"restart", "ready"} {
		sh.wantPhase("vital", phase)
		sh.ok(sh.MarkRemove("vital"))
		sh.install(r)
		if p := sh.wantPhase("vital", phase); p.Was != "" {
			t.Errorf("%+v", p)
		}
		sh.ok(sh.ApplyWhileStopped(context.Background()))
	}
}

// A cut at any point: after CleanUp an old or a new bundle is there, and the
// next restart ends the job.
func TestApplyPowerCut(t *testing.T) {
	type cut struct {
		name  string
		do    func(sh *shop)
		phase string
		file  string // in VST3Dir after CleanUp
		after string // and after the next restart
	}
	rename := func(sh *shop, a, b string) {
		sh.ok(os.MkdirAll(filepath.Dir(b), 0o755))
		sh.ok(os.Rename(a, b))
	}
	oldOut := func(sh *shop) {
		rename(sh, sh.vst3("Vital.vst3"), filepath.Join(sh.Dir, "tmp", "trash-1", "Vital.vst3"))
	}
	cuts := []cut{
		{"before", func(sh *shop) {}, "staged", "by hand", "one"},
		{"old is out", oldOut, "restart", "one", "one"},
		{"new is in", func(sh *shop) { oldOut(sh); rename(sh, sh.inStaged("Vital.vst3"), sh.vst3("Vital.vst3")) }, "ready", "one", "one"},
		{"nothing staged", func(sh *shop) { sh.ok(os.RemoveAll(sh.staged())) }, "", "by hand", "by hand"},
		{"staged is damaged", func(sh *shop) { sh.put(sh.inStaged("Vital.vst3"+so), "bad") }, "", "by hand", "by hand"},
	}
	for _, c := range cuts {
		t.Run(c.name, func(t *testing.T) {
			sh := newShop(t)
			r := sh.recipe()
			r.Package.Bundles = r.Package.Bundles[:1]
			sh.put(sh.vst3("Vital.vst3"+so), "by hand")
			sh.install(r)
			c.do(sh)
			sh.Note = func(string) {}
			sh.ok(sh.CleanUp())
			sh.clean()
			sh.wantFile(sh.vst3("Vital.vst3"+so), c.file)
			if p := sh.wantPhase("vital", c.phase); c.phase == "restart" || c.phase == "ready" {
				sh.wantBundles(p, "Vital.vst3")
			}
			sh.ok(sh.ApplyWhileStopped(context.Background()))
			sh.wantFile(sh.vst3("Vital.vst3"+so), c.after)
			sh.nothingStaged()
		})
	}
}

// Staged bundle lost, the old one is ours: back to it, and Install works again.
func TestStagedLostGoesBack(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.install(r)
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	r.Package.Version = "2"
	r.Package.URL, r.Package.SHA256, r.Package.Size = sh.serve("/2.zip", zipped(t, "lib/Vital.vst3"+so, "two", "lib/Vital FX.vst3"+so, "fx2"))
	sh.install(r)
	sh.ok(os.RemoveAll(sh.inStaged("Vital.vst3"))) // one of two
	got := sh.noted()
	sh.ok(sh.CleanUp())
	p := sh.wantPhase("vital", "ready")
	sh.wantBundles(p, "Vital.vst3", "Vital FX.vst3")
	sh.nothingStaged()
	if len(*got) != 1 || !strings.HasPrefix((*got)[0], "Vital ") {
		t.Errorf("%q", *got)
	}
	if res := sh.install(r); len(res.Plugins) != 1 {
		t.Errorf("%+v", res)
	}
}

// Cut after the plugin left the state, before its presets were gone.
func TestCleanUpEndsPackRemoval(t *testing.T) {
	for _, install := range []bool{false, true} {
		sh := newShop(t)
		r := sh.recipe()
		sh.install(r)
		st := sh.state()
		for i := range st.Packs {
			st.Packs[i].Removing = true
		}
		sh.ok(sh.save(State{Packs: st.Packs}))
		sh.ok(os.RemoveAll(sh.VST3Dir))
		if install { // no CleanUp: half a pack does not count as installed
			if res := sh.install(r); !slices.Equal(res.Packs, []string{"Factory", "muted.io"}) {
				t.Errorf("%+v", res)
			}
			continue
		}
		sh.ok(sh.CleanUp())
		sh.nothing()
	}
}

func TestApplyFailedRenameKeepsOld(t *testing.T) {
	sh := newShop(t)
	sh.put(sh.vst3("Vital.vst3"+so), "by hand")
	r := sh.recipe()
	sh.install(r)
	sh.put(filepath.Join(sh.Dir, "replaced"), "a file, no folder") // old cannot go there
	if err := sh.ApplyWhileStopped(context.Background()); err == nil {
		t.Error("no error")
	}
	sh.wantFile(sh.vst3("Vital.vst3"+so), "by hand")
	sh.wantPhase("vital", "staged")
	sh.ok(os.Remove(filepath.Join(sh.Dir, "replaced")))
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantFile(sh.vst3("Vital.vst3"+so), "one")
	sh.wantPhase("vital", "ready")
}

// The new version went in, but the state could not be saved. Then the user removes the plugin: it goes.
func TestRemoveAfterFailedSave(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.install(r)
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	r.Package.Version = "2"
	r.Package.URL, r.Package.SHA256, r.Package.Size = sh.serve("/2.zip", zipped(t, "lib/Vital.vst3"+so, "two", "lib/Vital FX.vst3"+so, "fx2"))
	sh.install(r)
	sh.wantPhase("vital", "staged")
	block := filepath.Join(sh.Dir, "state.json.tmp")
	sh.put(filepath.Join(block, "x"), "")
	if err := sh.ApplyWhileStopped(context.Background()); err == nil {
		t.Error("no error")
	}
	sh.ok(os.RemoveAll(block))
	sh.wantFile(sh.vst3("Vital.vst3"+so), "two")
	sh.wantPhase("vital", "staged")
	sh.ok(sh.MarkRemove("vital"))
	notes := sh.noted()
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantPhase("vital", "")
	if left := tree(t, sh.VST3Dir); len(left)+len(*notes) != 0 {
		t.Errorf("%q, %q", left, *notes)
	}
}

func TestSeenByLive(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.recipe())
	sh.ok(sh.SeenByLive([]string{sh.vst3("Vital.vst3x"), "/usr/lib/vst3/Vital.vst3"}))
	sh.wantPhase("vital", "restart")
	sh.ok(sh.SeenByLive([]string{sh.vst3("Vital.vst3" + so)}))
	sh.wantPhase("vital", "ready")
	sh.ok(sh.MarkRemove("vital"))
	sh.ok(sh.SeenByLive([]string{sh.vst3("Vital.vst3")}))
	sh.wantPhase("vital", "removing")
}

// Every change stops at a pack that cannot be finished: say so before the download.
func TestInstallBadPending(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.ok(sh.save(State{Pending: &Pending{"..", "P", "x"}}))
	_, err := sh.Install(context.Background(), r, nil)
	wantErr(t, err, "was not finished")
	if sh.hits.Load() != 0 {
		t.Error("downloaded")
	}
	wantErr(t, sh.ApplyWhileStopped(context.Background()), "was not finished")
	wantErr(t, sh.Finish(), "was not finished")
}

// The new version has one bundle less.
func TestDroppedBundleGoes(t *testing.T) {
	for _, staged := range []bool{true, false} {
		sh := newShop(t)
		r := sh.recipe()
		sh.install(r)
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		r.Package.Version, r.Package.Bundles = "2", r.Package.Bundles[:1]
		if !staged {
			sh.ok(os.RemoveAll(sh.vst3("Vital.vst3")))
		}
		sh.install(r)
		sh.wantFile(sh.vst3("Vital FX.vst3"+so), "fx")
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		sh.wantBundles(sh.wantPhase("vital", "ready"), "Vital.vst3")
		if exists(sh.vst3("Vital FX.vst3")) {
			t.Error("old bundle is left")
		}
	}
}

// Two bundles, cut after the first one: the other still waits.
func TestPowerCutBetweenBundles(t *testing.T) {
	sh := newShop(t)
	sh.put(sh.vst3("Vital.vst3"+so), "by hand")
	sh.put(sh.vst3("Vital FX.vst3"+so), "by hand")
	sh.install(sh.recipe())
	sh.ok(os.RemoveAll(sh.vst3("Vital.vst3"))) // moved out, new one not in yet
	sh.ok(sh.CleanUp())
	sh.wantPhase("vital", "staged")
	sh.wantFile(sh.vst3("Vital.vst3"+so), "one")
	sh.wantFile(sh.vst3("Vital FX.vst3"+so), "by hand")
	sh.noted()
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantBundles(sh.wantPhase("vital", "ready"), "Vital.vst3", "Vital FX.vst3")
	sh.wantFile(sh.vst3("Vital FX.vst3"+so), "fx")
	// removal, cut after the first rename
	sh.ok(sh.MarkRemove("vital"))
	sh.ok(os.RemoveAll(sh.vst3("Vital.vst3")))
	sh.ok(sh.CleanUp())
	sh.wantPhase("vital", "removing")
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantPhase("vital", "")
	sh.ok(sh.CleanUp()) // cut before Tidy
	sh.wantTree()
	if got := tree(t, sh.VST3Dir); len(got) != 0 {
		t.Errorf("%q", got)
	}
}

// No time: what is not done stays as it was, and comes at the next restart.
func TestApplyDeadline(t *testing.T) {
	defer func(d time.Duration) { applyTime = d }(applyTime)
	if applyTime != 20*time.Second {
		t.Errorf("%v", applyTime)
	}
	sh := newShop(t)
	sh.put(sh.vst3("Vital.vst3"+so), "by hand")
	sh.install(sh.recipe())
	sh.addFiles("Syn.vst3"+so, "s")
	before := sh.wantPhase("vital", "staged")
	got := sh.noted()
	applyTime = 0
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	if p := sh.wantPhase("vital", "staged"); !reflect.DeepEqual(p, before) {
		t.Errorf("%+v", p)
	}
	sh.wantPhase("user-syn", "ready") // needs no time
	sh.wantFile(sh.vst3("Vital.vst3"+so), "by hand")
	if len(*got) != 1 || !strings.Contains((*got)[0], "Vital") || !strings.Contains((*got)[0], "Press Restart Live again") {
		t.Errorf("%q", *got)
	}
	// somebody holds the lock
	applyTime = 50 * time.Millisecond
	sh.mu.Lock()
	done := make(chan error, 1)
	go func() { done <- sh.ApplyWhileStopped(context.Background()) }()
	select {
	case err := <-done:
		sh.ok(err)
	case <-time.After(3 * time.Second):
		t.Error("waits for the lock")
	}
	sh.mu.Unlock()
	if len(*got) != 2 {
		t.Errorf("%q", *got)
	}
	applyTime = 20 * time.Second
	sh.ok(sh.ApplyWhileStopped(context.Background()))
	sh.wantFile(sh.vst3("Vital.vst3"+so), "one")
	sh.wantPhase("vital", "ready")
}

// lateCtx ends after n looks.
type lateCtx struct {
	context.Context
	n int
}

func (c *lateCtx) Err() error {
	if c.n--; c.n < 0 {
		return context.DeadlineExceeded
	}
	return nil
}

func TestHashStops(t *testing.T) {
	e := newEnv(t)
	dir := filepath.Join(e.Dir, "Big.vst3")
	e.put(filepath.Join(dir, "a"), strings.Repeat("x", 1<<20))
	want, err := hashTree(dir)
	e.ok(err)
	if got, err := hashTreeCtx(context.Background(), dir); err != nil || got != want {
		t.Fatal(got, err)
	}
	c := &lateCtx{context.Background(), 5} // one file: so it ended inside
	if _, err := hashTreeCtx(c, dir); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatal(err)
	}
}

// Old one is out, new one is damaged: the old one comes back.
func TestDamagedStagedPutsOldBack(t *testing.T) {
	for _, ours := range []bool{true, false} {
		sh := newShop(t)
		r := sh.recipe()
		r.Package.Bundles = r.Package.Bundles[:1]
		old := "one"
		if ours {
			sh.install(r)
			sh.ok(sh.ApplyWhileStopped(context.Background()))
		} else {
			old = "by hand"
			sh.put(sh.vst3("Vital.vst3"+so), old)
		}
		r.Package.Version = "2"
		r.Package.URL, r.Package.SHA256, r.Package.Size = sh.serve("/2.zip", zipped(t, "lib/Vital.vst3"+so, "two"))
		sh.install(r)
		sh.wantPhase("vital", "staged")
		tr, err := sh.newTrash(context.Background())
		sh.ok(err)
		_, err = sh.moveOut(sh.vst3("Vital.vst3"), tr, ours)
		sh.ok(err)
		if exists(sh.vst3("Vital.vst3")) {
			t.Fatal("still there")
		}
		sh.noted()
		sh.ok(sh.Tidy()) // staged one could still come: old one is kept
		if ours && len(tree(t, tr.dir)) == 0 {
			t.Error("Tidy deleted the only copy")
		}
		sh.put(sh.inStaged("Vital.vst3"+so), "bad")
		sh.ok(sh.CleanUp())
		sh.wantFile(sh.vst3("Vital.vst3"+so), old)
		sh.clean()
		if ours {
			sh.wantBundles(sh.wantPhase("vital", "ready"), "Vital.vst3")
		} else {
			sh.wantPhase("vital", "")
		}
	}
}

func TestCleanUpErrorKeepsTrash(t *testing.T) {
	sh := newShop(t)
	old := sh.put(filepath.Join(sh.Dir, "tmp", "trash-1", "1-Vital.vst3", "a"), "x")
	sh.put(filepath.Join(sh.Dir, "tmp", "job-1", "a"), "x")
	sh.ok(sh.save(State{Pending: &Pending{"..", "P", "x"}}))
	wantErr(t, sh.CleanUp(), "pending")
	if !exists(old) || exists(filepath.Join(sh.Dir, "tmp", "job-1")) {
		t.Errorf("%q", tree(t, filepath.Join(sh.Dir, "tmp")))
	}
}

func TestAddTakesBackRemoval(t *testing.T) {
	sh := newShop(t)
	sh.addFiles("Syn.vst3"+so, "s")
	for _, phase := range []string{"restart", "ready"} {
		sh.wantPhase("user-syn", phase)
		sh.ok(sh.MarkRemove("user-syn"))
		sh.wantResult(sh.addFiles("Syn.vst3"+so, "s"), notes("Syn stays installed."))
		if p := sh.wantPhase("user-syn", phase); p.Was != "" {
			t.Errorf("%+v", p)
		}
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		sh.wantFile(sh.vst3("Syn.vst3"+so), "s")
	}
}

// Before Live starts: only the empty place, nothing slow.
func TestFillEmptyOnly(t *testing.T) {
	sh := newShop(t)
	sh.put(sh.vst3("Vital.vst3"+so), "by hand")
	sh.install(sh.recipe())
	// nothing is empty: nothing is hashed or changed
	sh.put(sh.inStaged("Vital FX.vst3"+so), "damaged") // hash would tell
	st := sh.state()
	fx := sh.put(sh.vst3("Vital FX.vst3"+so), "by hand")
	sh.ok(sh.FillEmpty())
	if !reflect.DeepEqual(st, sh.state()) {
		t.Fatalf("%+v", sh.state())
	}
	sh.put(sh.inStaged("Vital FX.vst3"+so), "fx")
	sh.ok(os.RemoveAll(sh.vst3("Vital.vst3")))
	st.Packs[0].Removing = true
	st.Pending = &Pending{"..", "P", "x"} // must not stop it
	sh.ok(sh.save(st))
	junk := sh.put(filepath.Join(sh.Dir, "tmp", "trash-1", "a"), "x")
	sh.ok(sh.FillEmpty())
	sh.wantFile(sh.vst3("Vital.vst3"+so), "one")
	sh.wantFile(fx, "by hand")
	if now := sh.state(); len(now.Packs) != 2 || now.Pending == nil || !exists(junk) || !exists(sh.preset("Vital", "Factory")) {
		t.Errorf("%+v", now)
	}
	sh.ok(os.RemoveAll(sh.Dir))
	sh.ok(sh.FillEmpty())
}

// Live must come back 60 s after its stop, and somebody else may start it then.
// So no bundle moves after that. Whatever the moment: nothing is lost, and the
// next restart does the rest.
func TestNoRenameTooLate(t *testing.T) {
	for n := 0; ; n++ {
		sh := newShop(t)
		r := sh.recipe()
		sh.install(r)
		sh.addFiles("Syn.vst3"+so, "s")
		sh.addFiles("Gone.vst3"+so, "g")
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		sh.put(sh.vst3("Vital FX.vst3"+so), "changed by hand") // to replaced/
		r.Package.Version = "2"
		r.Package.URL, r.Package.SHA256, r.Package.Size = sh.serve("/2.zip", zipped(t, "lib/Vital.vst3"+so, "two", "lib/Vital FX.vst3"+so, "fx2"))
		sh.install(r)
		sh.ok(sh.MarkRemove("user-gone"))
		sh.put(sh.vst3("Hand.vst3"+so), "h") // in no list

		got := sh.noted()
		c := &lateCtx{context.Background(), n}
		sh.ok(sh.ApplyWhileStopped(c))
		inTime := c.n >= 0
		if said := len(*got) > 0 && strings.Contains((*got)[len(*got)-1], "not enough time"); said == inTime {
			t.Errorf("%d: in time %v, told %q", n, inTime, *got)
		}
		for name, want := range map[string][]string{"Vital.vst3": {"one", "two"}, "Vital FX.vst3": {"changed by hand", "fx2"}, "Syn.vst3": {"s"}, "Hand.vst3": {"h"}} {
			if data, err := os.ReadFile(sh.vst3(name + so)); err != nil || !slices.Contains(want, string(data)) {
				t.Errorf("%d: %s: %q %v", n, name, data, err)
			}
		}
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		sh.wantBundles(sh.wantPhase("vital", "ready"), "Vital.vst3", "Vital FX.vst3")
		sh.wantFile(sh.vst3("Vital.vst3"+so), "two")
		sh.wantFile(filepath.Join(sh.Dir, "replaced", "Vital FX.vst3"+so), "changed by hand")
		sh.wantPhase("user-gone", "")
		sh.nothingStaged()
		if exists(sh.vst3("Gone.vst3")) {
			t.Errorf("%d: not removed", n)
		}
		if inTime {
			if n < 3 { // three renames at least: the test sees them
				t.Errorf("only %d looks at the clock", n)
			}
			return
		}
	}
}
