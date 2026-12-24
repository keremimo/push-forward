package plugins

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

const (
	one   = "Bass - One.vstpreset"
	extra = `{"preset_style": "Lead", "settings": {"volume": 3}}`
)

// mustPack: set name has these files of its own, and counts same more.
func (sh *shop) mustPack(name, source string, same int, files ...string) {
	sh.t.Helper()
	st := sh.state()
	i := st.pack("Vital", name)
	if i < 0 {
		sh.t.Fatalf("no set %s in %+v", name, st.Packs)
	}
	p, own := st.Packs[i], []string{}
	for path, hash := range p.Files {
		rel, _ := filepath.Rel(sh.preset("Vital"), path)
		own = append(own, rel)
		if b, err := os.ReadFile(path); err != nil || hashOf(b) != hash {
			sh.t.Errorf("%s: %s: %v", name, rel, err)
		}
	}
	slices.Sort(own)
	if p.Source != source || p.Same != same || !slices.Equal(own, files) {
		sh.t.Fatalf("%s: %s, %d same, files %q", name, p.Source, p.Same, own)
	}
}

func (sh *shop) removeSet(name string) {
	sh.t.Helper()
	if kept, err := sh.RemovePack("Vital", name); kept != 0 || err != nil {
		sh.t.Fatal(name, kept, err)
	}
}

// plain: the recipe with only the set Factory.
func (sh *shop) plain() Recipe {
	r := sh.recipe()
	r.Presets = r.Presets[:1]
	return r
}

func (sh *shop) installBare(r Recipe) {
	sh.t.Helper()
	r.Presets = nil
	sh.install(r)
}

func TestUserSetKeepsRecipeFile(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.plain())
	sh.addFiles("Mine/One.vital", preset1, "Mine/New.vital", extra)
	sh.mustPack("Mine", "user", 1, "Mine/Lead - New.vstpreset")
	sh.removeSet("Factory")
	sh.mustPack("Mine", "user", 0, "Factory/"+one, "Mine/Lead - New.vstpreset")
	sh.removeSet("Mine")
	sh.wantTree()
}

func TestRecipeSetKeepsUserFile(t *testing.T) {
	sh := newShop(t)
	r := sh.plain()
	sh.installBare(r)
	sh.addFiles("Mine/One.vital", preset1)
	sh.install(r)
	sh.mustPack("Factory", "recipe", 1)
	sh.removeSet("Mine")
	sh.mustPack("Factory", "recipe", 0, "Mine/"+one)
	sh.removeSet("Factory")
	sh.wantTree()
}

func TestThreeSetsOneFile(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.plain())
	sh.addFiles("A/One.vital", preset1)
	sh.addFiles("B/One.vital", preset1)
	for _, step := range []struct{ remove, next string }{{"Factory", "A"}, {"A", "B"}} {
		sh.removeSet(step.remove)
		sh.mustPack(step.next, "user", 0, "Factory/"+one)
	}
	sh.removeSet("B")
	sh.wantTree()
}

// Not in a set of ours: never touched, whoever goes.
func TestSameOfUsersOwnFile(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.plain())
	own := filepath.Join(sh.Library, "own.vstpreset")
	sh.ok(os.Rename(sh.preset("Vital", "Factory", one), own))
	sh.removeSet("Factory")
	sh.addFiles("Mine/One.vital", preset1)
	sh.removeSet("Mine")
	if !exists(own) {
		t.Error("the user's file is gone")
	}
}

// The user changed it: theirs now, no set gets it.
func TestChangedSharedFile(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.plain())
	sh.addFiles("Mine/One.vital", preset1)
	file := sh.put(sh.preset("Vital", "Factory", one), "changed")
	if kept, err := sh.RemovePack("Vital", "Factory"); kept != 1 || err != nil {
		t.Fatal(kept, err)
	}
	sh.mustPack("Mine", "user", 1)
	if n := len(sh.state().Packs[0].Shares); n != 0 {
		t.Errorf("%d shares", n)
	}
	sh.removeSet("Mine")
	sh.wantFile(file, "changed")
}

func TestRemovePluginKeepsSharedFiles(t *testing.T) {
	for _, cleanUp := range []bool{false, true} { // else Tidy
		sh := newShop(t)
		sh.install(sh.recipe())
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		sh.addFiles("Mine/One.vital", preset1, "Mine/Two.vital", preset2)
		sh.ok(sh.MarkRemove("vital"))
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		if cleanUp {
			sh.ok(sh.CleanUp())
		} else {
			sh.ok(sh.Tidy())
		}
		sh.mustPack("Mine", "user", 0, "Factory/"+one, "muted.io/Pad - Two.vstpreset")
		if n := len(sh.state().Packs); n != 1 {
			t.Errorf("%d sets", n)
		}
	}
}

// Power cut when the new owner is saved and nothing is deleted yet.
func TestCrashAtHandover(t *testing.T) {
	was := syncDir
	defer func() { syncDir = was }()
	for _, plugin := range []bool{false, true} {
		sh := newShop(t)
		sh.install(sh.plain())
		sh.ok(sh.ApplyWhileStopped(context.Background()))
		sh.addFiles("Mine/One.vital", preset1)
		sh.put(sh.preset("Vital", "Factory", "Z.vstpreset"), "z") // one that is only Factory's
		st := sh.state()
		st.Packs[0].Files[sh.preset("Vital", "Factory", "Z.vstpreset")] = hashOf([]byte("z"))
		sh.ok(sh.save(st))
		remove := func() { _, _ = sh.RemovePack("Vital", "Factory") }
		if plugin {
			sh.ok(sh.MarkRemove("vital"))
			sh.ok(sh.ApplyWhileStopped(context.Background()))
			remove = func() { _ = sh.Tidy() }
		}
		func() {
			defer func() {
				if recover() == nil {
					t.Fatal("no crash")
				}
			}()
			syncDir = func(*os.Root) error { panic("power cut") }
			remove()
		}()
		syncDir = was
		sh.mustPack("Mine", "user", 0, "Factory/"+one)
		if !exists(sh.preset("Vital", "Factory", "Z.vstpreset")) {
			t.Error("deleted before the save")
		}
		sh.ok(sh.CleanUp())
		if !plugin { // still listed: the user removes it again
			sh.removeSet("Factory")
		}
		sh.wantTree("Vital", "Vital/Factory", "Vital/Factory/"+one)
		sh.mustPack("Mine", "user", 0, "Factory/"+one)
	}
}

// Power cut in AddPack: the finished set still knows what it counts on.
func TestPendingKeepsShares(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.plain())
	sh.addFiles("Mine/One.vital", preset1, "Mine/New.vital", extra)
	st := sh.state()
	sh.unrename(st.Packs[1])
	sh.put(sh.preset("Vital", "Mine", "own"), "x") // name is used by now
	sh.ok(sh.CleanUp())
	sh.removeSet("Factory")
	sh.mustPack("Mine (2)", "user", 0, "Factory/"+one, "Mine (2)/Lead - New.vstpreset")
}

func TestOldStateWithoutShares(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.plain())
	sh.addFiles("Mine/One.vital", preset1)
	var raw map[string]any
	data, err := os.ReadFile(sh.stateFile())
	sh.ok(errors.Join(err, json.Unmarshal(data, &raw)))
	for _, p := range raw["packs"].([]any) {
		delete(p.(map[string]any), "shares")
	}
	data, _ = json.Marshal(raw)
	sh.put(sh.stateFile(), string(data))
	// added again: counted once, and known from now on
	sh.addFiles("Mine/One.vital", preset1)
	sh.mustPack("Mine", "user", 1)
	sh.removeSet("Factory")
	sh.mustPack("Mine", "user", 0, "Factory/"+one)

	sh = newShop(t)
	sh.put(sh.preset("Vital", "Factory", "A.vstpreset"), "a")
	sh.put(sh.stateFile(), `{"version": 1, "plugins": null, "packs": [{"plugin": "Vital", "class_id": "", "name": "Factory", "source": "recipe",
		"files": {"`+sh.preset("Vital", "Factory", "A.vstpreset")+`": "`+hashOf([]byte("a"))+`"}, "same": 2, "bad": 0}]}`)
	sh.removeSet("Factory")
	sh.wantTree()
}

// A file named like the recipe's set is a set of its own, both ways.
func TestSameNameOtherSource(t *testing.T) {
	sh := newShop(t)
	r := sh.plain()
	sh.install(r)
	sh.addFiles("Factory.vitalbank", string(zipped(t, "One.vital", preset1)))
	sh.mustPack("Factory (2)", "user", 1)
	sh.removeSet("Factory")
	sh.mustPack("Factory (2)", "user", 0, "Factory/"+one)

	sh = newShop(t)
	sh.installBare(r)
	sh.addFiles("Factory/One.vital", preset1)
	sh.install(r)
	sh.mustPack("Factory (2)", "recipe", 1)
	if !sh.state().hasRecipePack("Vital", "Factory") {
		t.Error("counts as missing")
	}
}

// Stopped job: a set that was there is as before.
func TestUndoTakesSharesBack(t *testing.T) {
	sh := newShop(t)
	sh.install(sh.plain())
	sh.addFiles("Mine/New.vital", extra)
	ctx, cancel := context.WithCancel(context.Background())
	dir := sh.upload("Mine/One.vital", preset1, "Zed/One.vital", preset1)
	_, err := sh.AddFiles(ctx, dir, func(step string, _, _ int64) {
		if strings.HasSuffix(step, "from Zed") {
			if i := sh.state().pack("Vital", "Mine"); len(sh.state().Packs[i].Shares) != 1 {
				t.Error("not counted")
			}
			cancel()
		}
	})
	if !errors.Is(err, context.Canceled) {
		t.Fatal(err)
	}
	if p := sh.state().Packs[1]; len(p.Shares) != 0 || p.Same != 0 {
		t.Errorf("%+v", p)
	}
}

// The User Library is read once per job, and what the job adds counts.
func TestLibraryReadOncePerJob(t *testing.T) {
	sh := newShop(t)
	sh.installBare(sh.plain())
	reads, real := 0, sh.Helper
	sh.Helper = helperFunc(func(d time.Duration, args ...string) ([]byte, error) {
		if args[0] == "digests" {
			reads++
		}
		return real.Run(d, args...)
	})
	bank := string(zipped(t, "One.vital", preset1))
	res := sh.addFiles("A.vitalbank", bank, "B.vitalbank", bank, "C.vitalbank", string(zipped(t, "Two.vital", preset2, "One.vital", preset1)))
	if reads != 1 || len(res.Packs) != 3 {
		t.Errorf("%d reads, %+v", reads, res)
	}
	sh.mustPack("A", "user", 0, "A/"+one)
	sh.mustPack("B", "user", 1)
	sh.mustPack("C", "user", 1, "C/Pad - Two.vstpreset")
	sh.removeSet("A")
	sh.mustPack("B", "user", 0, "A/"+one)
	// next job looks again
	sh.addFiles("D.vitalbank", bank)
	if reads != 2 {
		t.Errorf("%d reads", reads)
	}
}
