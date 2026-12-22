package pluginracks

import (
	"bytes"
	"compress/gzip"
	"errors"
	"io"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/federico-pepe/ableton-push-hack/core/livedevice"
)

type fakeRun struct {
	plugins  []Plugin
	listErr  error
	infos    map[string]Info // by bundle
	failInfo map[string]bool
	calls    int
}

func (f *fakeRun) List(string) ([]Plugin, error) { return f.plugins, f.listErr }
func (f *fakeRun) Info(b string) (Info, error) {
	f.calls++
	if f.failInfo[b] {
		return Info{}, errors.New("boom")
	}
	return f.infos[b], nil
}

const (
	uidA = "00000000000000000000000000000001"
	uidB = "00000000000000000000000000000002"
	uidC = "00000000000000000000000000000003"
)

type env struct {
	t    *testing.T
	dir  string
	cfg  Config
	run  *fakeRun
	inst string
	eff  string
}

func newEnv(t *testing.T) *env {
	dir := t.TempDir()
	e := &env{t: t, dir: dir, run: &fakeRun{infos: map[string]Info{}, failInfo: map[string]bool{}}}
	e.inst = filepath.Join(dir, "Instruments", "Plugins")
	e.eff = filepath.Join(dir, "Audio Effects", "Plugins")
	e.cfg = Config{
		DB:          "db",
		FoldersFile: filepath.Join(dir, "plugin-folders.json"),
		CacheFile:   filepath.Join(dir, "cache.json"),
		Roots:       map[string]string{"instrument": e.inst, "effect": e.eff},
		Run:         e.run,
	}
	return e
}

// add makes a bundle dir and a one-class plugin.
func (e *env) add(uid, name, vendor, kind string, params ...Param) string {
	b := filepath.Join(e.dir, "bundles", name+uid+".vst3")
	if err := os.MkdirAll(b, 0o755); err != nil {
		e.t.Fatal(err)
	}
	typ := map[string]string{"instrument": "instr", "effect": "audiofx"}[kind]
	e.run.plugins = append(e.run.plugins, Plugin{UID: uid, Name: name, Path: b, Type: typ})
	e.run.infos[b] = Info{Vendor: vendor, Classes: []Class{{UID: uid, Name: name, Kind: kind, Params: params}}}
	return b
}

func exists(p string) bool { _, err := os.Stat(p); return err == nil }

func TestMapParamsRules(t *testing.T) {
	var ps []Param
	for i := 0; i < 20; i++ {
		ps = append(ps, Param{ID: uint32(100 + i), Flags: 1})
	}
	ps[0].Flags = 1 | 16
	ps[1].Flags = 1 | 1<<16
	ps[2].Flags = 1 | 1<<15
	ps[3].Flags = 0
	ps[4].List = true
	got := rackParams(usable(ps))
	if len(got) != 17 { // 20 minus hidden, bypass, not automatable
		t.Fatalf("len %d", len(got))
	}
	if got[0].ID != 102 { // program change goes first
		t.Fatalf("first %+v", got[0])
	}
	if got[1].ID != 104 || !got[1].Enum {
		t.Fatalf("second %+v", got[1])
	}
	for _, g := range got[1:] {
		if g.ID < 104 {
			t.Fatalf("bad param %d", g.ID)
		}
	}
	ps = append([]Param{{ID: 1, Flags: 3}}, ps[:0]...)
	if len(rackParams(usable(ps))) != 0 {
		t.Fatal("read-only must be skipped")
	}
}

func TestMapParamsFew(t *testing.T) {
	var ps []Param
	for i := 0; i < 5; i++ {
		ps = append(ps, Param{ID: uint32(i), Flags: 1})
	}
	if len(rackParams(usable(ps))) != 5 {
		t.Fatal("no padding")
	}
}

func TestSyncWritesByKind(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument", Param{ID: 7, Flags: 1})
	e.add(uidB, "Verb", "Acme", "effect", Param{ID: 8, Flags: 1})
	r := Sync(e.cfg)
	if r.Err != "" || r.Written != 2 {
		t.Fatalf("%+v", r)
	}
	for _, p := range []string{filepath.Join(e.inst, "Acme", "Syn.adg"), filepath.Join(e.eff, "Acme", "Verb.adg")} {
		data, err := os.ReadFile(p)
		if err != nil {
			t.Fatal(err)
		}
		zr, err := gzip.NewReader(bytes.NewReader(data))
		if err != nil {
			t.Fatal(err)
		}
		x, _ := io.ReadAll(zr)
		if !strings.Contains(string(x), "ParameterId") {
			t.Fatalf("%s: no ParameterId", p)
		}
	}
}

func TestSyncUsesFolders(t *testing.T) {
	e := newEnv(t)
	e.add(uidB, "Verb", "Acme", "effect")
	os.WriteFile(e.cfg.FoldersFile, []byte(`{"folders":[{"name":"Reverb","folders":[{"name":"Hall","plugins":["Verb"]}]}]}`), 0o644)
	Sync(e.cfg)
	if !exists(filepath.Join(e.eff, "Reverb", "Hall", "Verb.adg")) {
		t.Fatal("missing")
	}
}

func TestSyncSkipsLiveDevice(t *testing.T) {
	e := newEnv(t)
	b := e.add(uidA, "Mine", "Acme", "instrument")
	os.MkdirAll(filepath.Join(b, "Contents", "Resources"), 0o755)
	os.WriteFile(filepath.Join(b, "Contents", "Resources", "livedevice.json"), []byte("{}"), 0o644)
	r := Sync(e.cfg)
	if r.Written != 0 || exists(filepath.Join(e.inst, "Acme", "Mine.adg")) {
		t.Fatalf("%+v", r)
	}
}

func TestRunSurvivesBadPlugin(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Good", "Acme", "instrument")
	b := e.add(uidB, "Bad", "Acme", "instrument")
	e.run.failInfo[b] = true
	r := Sync(e.cfg)
	if r.Written != 2 || !reflect.DeepEqual(r.Failed, []string{"Bad"}) {
		t.Fatalf("%+v", r)
	}
	// vendor unknown on failure: Other
	if !exists(filepath.Join(e.inst, "Other", "Bad.adg")) || !exists(filepath.Join(e.inst, "Acme", "Good.adg")) {
		t.Fatal("racks missing")
	}
	// failure not cached: Info called again
	e.run.calls = 0
	Sync(e.cfg)
	if e.run.calls != 1 {
		t.Fatalf("calls %d", e.run.calls)
	}
}

func TestUserRackSurvives(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	user := filepath.Join(e.inst, "Acme", "My Patch.adg")
	os.WriteFile(user, []byte("mine"), 0o644)
	e.run.plugins = nil
	Sync(e.cfg)
	if !exists(user) {
		t.Fatal("user rack gone after Sync")
	}
	if exists(filepath.Join(e.inst, "Acme", "Syn.adg")) {
		t.Fatal("generated rack stays")
	}
	Clear(e.cfg)
	if !exists(user) || !exists(filepath.Join(e.inst, "Acme")) {
		t.Fatal("user rack or folder gone after Clear")
	}
}

func TestNameClash(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "A/B", "Acme", "instrument")
	e.add(uidB, "A_B", "Acme", "instrument")
	Sync(e.cfg)
	for _, n := range []string{"A_B.adg", "A_B (2).adg"} {
		if !exists(filepath.Join(e.inst, "Acme", n)) {
			t.Fatalf("missing %s", n)
		}
	}
}

func TestFolderMove(t *testing.T) {
	e := newEnv(t)
	e.add(uidB, "Verb", "Acme", "effect")
	Sync(e.cfg)
	if !exists(filepath.Join(e.eff, "Acme", "Verb.adg")) {
		t.Fatal("first")
	}
	os.WriteFile(e.cfg.FoldersFile, []byte(`{"folders":[{"name":"Reverb","plugins":["Verb"]}]}`), 0o644)
	r := Sync(e.cfg)
	if exists(filepath.Join(e.eff, "Acme")) || !exists(filepath.Join(e.eff, "Reverb", "Verb.adg")) || r.Removed != 1 {
		t.Fatalf("%+v", r)
	}
}

func TestRunNoDatabase(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	e.run.listErr = errors.New("locked")
	r := Sync(e.cfg)
	if r.Err == "" || !exists(filepath.Join(e.inst, "Acme", "Syn.adg")) {
		t.Fatalf("%+v", r)
	}
}

func TestCacheSkipsInfo(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	e.run.calls = 0
	r := Sync(e.cfg)
	if e.run.calls != 0 || r.Written != 0 {
		t.Fatalf("calls %d %+v", e.run.calls, r)
	}
}

func TestClearRemovesAll(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	r := Clear(e.cfg)
	if r.Removed != 1 || exists(filepath.Join(e.inst, "Acme")) || exists(filepath.Join(e.inst, Manifest)) {
		t.Fatalf("%+v", r)
	}
}

func TestManifestRejectsEscape(t *testing.T) {
	e := newEnv(t)
	victim := filepath.Join(e.dir, "victim.adg")
	os.WriteFile(victim, []byte("x"), 0o644)
	os.MkdirAll(e.inst, 0o755)
	os.WriteFile(filepath.Join(e.inst, Manifest), []byte(`["../../victim.adg","/etc/passwd"]`), 0o644)
	Clear(e.cfg)
	if !exists(victim) {
		t.Fatal("escaped root")
	}
}

var _ = livedevice.Rack{}

func TestMultiClassBundle(t *testing.T) {
	e := newEnv(t)
	b := filepath.Join(e.dir, "bundles", "Multi.vst3")
	os.MkdirAll(b, 0o755)
	e.run.plugins = []Plugin{{UID: uidA, Name: "One", Path: b}, {UID: uidB, Name: "Two", Path: b}}
	e.run.infos[b] = Info{Vendor: "Acme", Classes: []Class{
		{UID: uidA, Name: "One", Kind: "instrument"},
		{UID: uidB, Name: "Two", Kind: "effect"},
		{UID: uidC, Name: "Three", Kind: "instrument"},
	}}
	r := Sync(e.cfg)
	if r.Written != 2 || e.run.calls != 1 || len(r.Failed) != 0 {
		t.Fatalf("%+v calls %d", r, e.run.calls)
	}
	if !exists(filepath.Join(e.inst, "Acme", "One.adg")) || !exists(filepath.Join(e.eff, "Acme", "Two.adg")) ||
		exists(filepath.Join(e.inst, "Acme", "Three.adg")) {
		t.Fatal("wrong racks")
	}
}

func TestManifestWriteErrorReported(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root ignores modes")
	}
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	e.add(uidB, "Syn2", "Zed", "instrument")
	os.Chmod(e.inst, 0o500)
	t.Cleanup(func() { os.Chmod(e.inst, 0o755) })
	r := Sync(e.cfg)
	if len(r.Errors) == 0 {
		t.Fatalf("no errors: %+v", r)
	}
}

func TestCorruptManifestNoChange(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	mf := filepath.Join(e.inst, Manifest)
	os.WriteFile(mf, []byte("not json"), 0o644)
	e.add(uidB, "Other1", "Zed", "instrument")
	r := Sync(e.cfg)
	if len(r.Errors) == 0 || exists(filepath.Join(e.inst, "Zed")) || !exists(filepath.Join(e.inst, "Acme", "Syn.adg")) {
		t.Fatalf("%+v", r)
	}
	if d, _ := os.ReadFile(mf); string(d) != "not json" {
		t.Fatal("manifest rewritten")
	}
	if r := Clear(e.cfg); len(r.Errors) == 0 || !exists(filepath.Join(e.inst, "Acme", "Syn.adg")) {
		t.Fatalf("clear %+v", r)
	}
}

func TestRemoveRefusesSymlinkedDir(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	outside := filepath.Join(e.dir, "outside")
	os.MkdirAll(outside, 0o755)
	victim := filepath.Join(outside, "Syn.adg")
	os.WriteFile(victim, []byte("x"), 0o644)
	acme := filepath.Join(e.inst, "Acme")
	os.RemoveAll(acme)
	if err := os.Symlink(outside, acme); err != nil {
		t.Skip(err)
	}
	e.run.plugins = nil
	r := Sync(e.cfg)
	if !exists(victim) || len(r.Errors) == 0 {
		t.Fatalf("%+v", r)
	}
	r = Clear(e.cfg)
	if !exists(victim) || !exists(outside) {
		t.Fatal("outside touched")
	}
}

func TestFailedInfoUsesDBKind(t *testing.T) {
	e := newEnv(t)
	b := e.add(uidB, "Verb", "Acme", "effect")
	e.run.failInfo[b] = true
	r := Sync(e.cfg)
	if r.Written != 1 || len(r.Errors) != 0 || !exists(filepath.Join(e.eff, "Other", "Verb.adg")) {
		t.Fatalf("%+v", r)
	}
	data, _ := os.ReadFile(filepath.Join(e.eff, "Other", "Verb.adg"))
	zr, _ := gzip.NewReader(bytes.NewReader(data))
	x, _ := io.ReadAll(zr)
	if !strings.Contains(string(x), "AudioEffectGroupDevice") {
		t.Fatal("not an Audio Effect Rack")
	}
}

func TestOtherKindUsesDBKind(t *testing.T) {
	e := newEnv(t)
	b := e.add(uidB, "Verb", "Acme", "other")
	e.run.plugins[0].Type = "audiofx"
	_ = b
	r := Sync(e.cfg)
	if r.Written != 1 || len(r.Errors) != 0 || !exists(filepath.Join(e.eff, "Acme", "Verb.adg")) {
		t.Fatalf("%+v", r)
	}
}

func TestUnknownKindReported(t *testing.T) {
	e := newEnv(t)
	e.add(uidB, "Odd", "Acme", "other")
	e.run.plugins[0].Type = "midifx"
	r := Sync(e.cfg)
	if r.Written != 0 || len(r.Errors) != 1 || !strings.Contains(r.Errors[0], "Odd") {
		t.Fatalf("%+v", r)
	}
	if exists(filepath.Join(e.inst, "Acme", "Odd.adg")) || exists(filepath.Join(e.eff, "Acme", "Odd.adg")) {
		t.Fatal("rack written")
	}
}

func TestFolderLookupUsesDBName(t *testing.T) {
	e := newEnv(t)
	e.add(uidB, "Verb DB", "Acme", "effect")
	e.run.infos[e.run.plugins[0].Path] = Info{Vendor: "Acme", Classes: []Class{{UID: uidB, Name: "Verb Class", Kind: "effect"}}}
	os.WriteFile(e.cfg.FoldersFile, []byte(`{"folders":[{"name":"Reverb","plugins":["Verb DB"]}]}`), 0o644)
	Sync(e.cfg)
	if !exists(filepath.Join(e.eff, "Reverb", "Verb Class.adg")) {
		t.Fatal("not in folder")
	}
}

func TestClearRemovesEmptyRoots(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	e.add(uidB, "Verb", "Acme", "effect")
	Sync(e.cfg)
	Clear(e.cfg)
	if exists(e.inst) || exists(e.eff) {
		t.Fatal("root left")
	}
	// a root holding a user file stays
	Sync(e.cfg)
	os.WriteFile(filepath.Join(e.inst, "mine.adg"), []byte("x"), 0o644)
	Clear(e.cfg)
	if !exists(filepath.Join(e.inst, "mine.adg")) || exists(e.eff) {
		t.Fatal("wrong roots")
	}
}

func TestClearKeepsSymlinkRoot(t *testing.T) {
	e := newEnv(t)
	real := filepath.Join(e.dir, "real")
	os.MkdirAll(real, 0o755)
	os.MkdirAll(filepath.Dir(e.inst), 0o755)
	if err := os.Symlink(real, e.inst); err != nil {
		t.Skip("no symlinks")
	}
	Clear(e.cfg)
	if _, err := os.Lstat(e.inst); err != nil {
		t.Fatal("symlink root removed")
	}
}

func TestBundleRootWalksUp(t *testing.T) {
	e := newEnv(t)
	b := e.add(uidA, "Syn", "Acme", "instrument")
	so := filepath.Join(b, "Contents", "x86_64-linux", "Syn.so")
	if got := bundleRoot(so); got != b {
		t.Fatalf("%s", got)
	}
	if got := bundleRoot("/x/y"); got != "/x/y" {
		t.Fatalf("%s", got)
	}
	os.MkdirAll(filepath.Join(b, "Contents", "Resources"), 0o755)
	os.WriteFile(filepath.Join(b, "Contents", "Resources", "livedevice.json"), []byte("{}"), 0o644)
	e.run.plugins[0].Path = so
	if r := Sync(e.cfg); r.Written != 0 {
		t.Fatalf("%+v", r)
	}
	// Info gets the bundle, not the .so
	e2 := newEnv(t)
	b2 := e2.add(uidA, "Syn", "Acme", "instrument")
	e2.run.plugins[0].Path = filepath.Join(b2, "Contents", "x86_64-linux", "Syn.so")
	if r := Sync(e2.cfg); r.Written != 1 || len(r.Errors) != 0 {
		t.Fatalf("%+v", r)
	}
}
