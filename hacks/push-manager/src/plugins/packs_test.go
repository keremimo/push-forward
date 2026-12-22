package plugins

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"syscall"
	"testing"
	"time"
	"unicode/utf8"
)

const vital = "56535456697461766974616C00000000"
const surge = "ABCDEF019182FAEB566D624153675854"

type fakeHelper func(args []string) (string, error)

func (f fakeHelper) Run(_ time.Duration, args ...string) ([]byte, error) {
	out, err := f(args)
	return []byte(out), err
}

type env struct {
	*Store
	t       *testing.T
	chowned []string
}

func newEnv(t *testing.T) *env {
	top := t.TempDir()
	e := &env{t: t}
	lib := filepath.Join(top, "User Library")
	e.Store = &Store{
		Dir: filepath.Join(top, "plugins"), VST3Dir: filepath.Join(top, "vst3"),
		Library: lib, PresetRoot: filepath.Join(lib, "Plugin Presets"),
		Chown: func(p string) error { e.chowned = append(e.chowned, p); return nil },
	}
	for _, d := range []string{lib, filepath.Join(e.Dir, "tmp")} {
		e.ok(os.MkdirAll(d, 0o755))
	}
	return e
}

func (e *env) ok(err error) {
	e.t.Helper()
	if err != nil {
		e.t.Fatal(err)
	}
}

func (e *env) put(path, data string) string {
	e.t.Helper()
	e.ok(os.MkdirAll(filepath.Dir(path), 0o755))
	e.ok(os.WriteFile(path, []byte(data), 0o644))
	return path
}

// job makes a job folder with these preset files.
func (e *env) job(names ...string) string {
	e.t.Helper()
	dir, err := os.MkdirTemp(filepath.Join(e.Dir, "tmp"), "job")
	e.ok(err)
	for _, n := range names {
		e.put(filepath.Join(dir, n+".vstpreset"), "data of "+n)
	}
	return dir
}

func (e *env) add(plugin, name string, files ...string) Pack {
	e.t.Helper()
	p, err := e.AddPack(Pack{Plugin: plugin, ClassID: vital, Name: name, Source: "user"}, e.job(files...))
	e.ok(err)
	return p
}

func (e *env) state() State {
	e.t.Helper()
	st, err := e.Load()
	e.ok(err)
	return st
}

func (e *env) preset(parts ...string) string {
	return filepath.Join(append([]string{e.PresetRoot}, parts...)...)
}

// tree: every path under dir, relative.
func tree(t *testing.T, dir string) []string {
	t.Helper()
	got := []string{}
	err := filepath.WalkDir(dir, func(p string, d os.DirEntry, err error) error {
		if p != dir && err == nil {
			rel, _ := filepath.Rel(dir, p)
			got = append(got, rel)
		}
		return err
	})
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		t.Fatal(err)
	}
	return got
}

func (e *env) wantTree(want ...string) {
	e.t.Helper()
	if got := tree(e.t, e.PresetRoot); !slices.Equal(got, want) {
		e.t.Fatalf("tree %q, want %q", got, want)
	}
}

func wantErr(t *testing.T, err error, word string) {
	t.Helper()
	if err == nil || !strings.Contains(err.Error(), word) {
		t.Fatalf("error %v, want %q", err, word)
	}
}

func TestAddPack(t *testing.T) {
	e := newEnv(t)
	defer syscall.Umask(syscall.Umask(0o077))
	dir := e.job("Bass - Örnek", "Pad - Two")
	p, err := e.AddPack(Pack{Plugin: "Vital", ClassID: vital, Name: "Factory", Source: "recipe", Same: 3, Bad: 1}, dir)
	e.ok(err)
	want := Pack{Plugin: "Vital", ClassID: vital, Name: "Factory", Source: "recipe", Same: 3, Bad: 1, Files: map[string]string{
		e.preset("Vital", "Factory", "Bass - Örnek.vstpreset"): hashOf([]byte("data of Bass - Örnek")),
		e.preset("Vital", "Factory", "Pad - Two.vstpreset"):    hashOf([]byte("data of Pad - Two")),
	}}
	if !reflect.DeepEqual(p, want) {
		t.Fatalf("got %+v", p)
	}
	if st := e.state(); !reflect.DeepEqual(st.Packs, []Pack{want}) {
		t.Fatalf("state %+v", st)
	}
	e.wantTree("Vital", "Vital/Factory", "Vital/Factory/Bass - Örnek.vstpreset", "Vital/Factory/Pad - Two.vstpreset")
	for path, mode := range map[string]os.FileMode{e.PresetRoot: 0o755, e.preset("Vital"): 0o755, e.preset("Vital", "Factory"): 0o755,
		e.preset("Vital", "Factory", "Pad - Two.vstpreset"): 0o644} {
		fi, err := os.Stat(path)
		e.ok(err)
		if fi.Mode().Perm() != mode {
			t.Errorf("%s: mode %v", path, fi.Mode())
		}
	}
	n := e.preset("Vital", "Factory.new")
	if want := []string{e.PresetRoot, e.preset("Vital"), n, n + "/Bass - Örnek.vstpreset", n + "/Pad - Two.vstpreset"}; !slices.Equal(e.chowned, want) {
		t.Errorf("chowned %q", e.chowned)
	}
	if left := tree(t, dir); len(left) != 0 {
		t.Errorf("left in job: %q", left)
	}
	var raw map[string]any
	data, _ := os.ReadFile(filepath.Join(e.Dir, "state.json"))
	e.ok(json.Unmarshal(data, &raw))
	if raw["version"] != 1.0 {
		t.Errorf("version %v", raw["version"])
	}
}

func TestAddPackSameName(t *testing.T) {
	e := newEnv(t)
	first := e.add("Vital", "Mine", "A")
	if got := e.add("Vital", "Mine"); !reflect.DeepEqual(got, first) {
		t.Errorf("all same: got %+v", got)
	}
	for _, want := range []string{"Mine (2)", "Mine (3)"} {
		if got := e.add("Vital", "Mine", "A"); got.Name != want {
			t.Errorf("got %q, want %q", got.Name, want)
		}
	}
	// other plugin: own names
	if got := e.add("Surge XT", "Mine", "A"); got.Name != "Mine" {
		t.Errorf("got %q", got.Name)
	}
	// user's own folder: not touched
	own := e.put(e.preset("Vital", "Own", "x.vstpreset"), "x")
	if got := e.add("Vital", "Own", "x"); got.Name != "Own (2)" {
		t.Errorf("got %q", got.Name)
	}
	if b, _ := os.ReadFile(own); string(b) != "x" {
		t.Error("user's file changed")
	}
	if n := len(e.state().Packs); n != 5 {
		t.Errorf("%d packs", n)
	}
}

func TestAllSameIsAPack(t *testing.T) {
	e := newEnv(t)
	p, err := e.AddPack(Pack{Plugin: "Vital", Name: "Factory", Source: "recipe", Same: 50}, "")
	e.ok(err)
	if p.Same != 50 || len(e.state().Packs) != 1 {
		t.Fatalf("%+v", p)
	}
	e.wantTree()
	if kept, err := e.RemovePack("Vital", "Factory"); kept != 0 || err != nil {
		t.Fatal(kept, err)
	}
	if len(e.state().Packs) != 0 {
		t.Fatal("still there")
	}
}

func TestCleanName(t *testing.T) {
	for in, want := range map[string]string{
		"Factory": "Factory", "../../etc": "-..-etc", "a/b\\c": "a-b-c", "...hidden": "hidden", "": "Unnamed",
		"..": "Unnamed", ".new": "new", "Pack.new": "Pack", "Pack.NEW.new ": "Pack", "a\x00b\nc\x7f": "abc",
		" . x ": "x", "\xff": "_", "Bäss 1.5": "Bäss 1.5",
	} {
		if got := cleanName(in); got != want {
			t.Errorf("%q: got %q, want %q", in, got, want)
		}
	}
	for _, in := range []string{strings.Repeat("ö", 200), strings.Repeat("a", 196) + ".newer", strings.Repeat(". ", 300) + "x"} {
		got := cleanName(in)
		if len(got) > 200 || !utf8.ValidString(got) || strings.HasSuffix(got, ".new") || cleanName(got) != got || got == "" {
			t.Errorf("%q", got)
		}
	}
	long := freeName(strings.Repeat("ö", 100), func(n string) bool { return !strings.HasSuffix(n, "(12)") })
	if len(long) > 200 || !utf8.ValidString(long) || !strings.HasSuffix(long, "ö (12)") {
		t.Errorf("%q", long)
	}
}

// The source is a folder user ableton writes. The target too.
func TestAddPackRefuses(t *testing.T) {
	e := newEnv(t)
	secret := e.put(filepath.Join(e.t.TempDir(), "secret"), "secret")
	pack := Pack{Plugin: "Vital", Name: "P", Source: "user"}
	try := func(dir, word string) {
		t.Helper()
		_, err := e.AddPack(pack, dir)
		wantErr(t, err, word)
		if len(e.state().Packs) != 0 {
			t.Fatal("in the state")
		}
		if got := tree(t, e.preset("Vital")); len(got) != 0 {
			t.Fatalf("left %q", got)
		}
	}
	link := e.job("A")
	e.ok(os.Symlink(secret, filepath.Join(link, "B.vstpreset")))
	try(link, "plain preset file")
	fifo := e.job("A")
	e.ok(syscall.Mkfifo(filepath.Join(fifo, "B.vstpreset"), 0o644))
	try(fifo, "plain preset file")
	sub := e.job("A")
	e.ok(os.Mkdir(filepath.Join(sub, "B.vstpreset"), 0o755))
	try(sub, "plain preset file")
	other := e.job("A")
	e.put(filepath.Join(other, "passwd"), "x")
	try(other, "plain preset file")
	outside := e.t.TempDir()
	e.put(filepath.Join(outside, "A.vstpreset"), "x")
	try(outside, "outside")
	jobLink := filepath.Join(e.Dir, "tmp", "link")
	e.ok(os.Symlink(outside, jobLink))
	try(jobLink, "not a plain folder")
	try(filepath.Join(e.Dir, "tmp", "no"), "no such file")

	// plugin folder is a link
	e.ok(os.MkdirAll(e.PresetRoot, 0o755))
	e.ok(os.Symlink(outside, e.preset("Vital")))
	_, err := e.AddPack(pack, e.job("A"))
	wantErr(t, err, "not a plain folder")
	if got := tree(t, outside); !slices.Equal(got, []string{"A.vstpreset"}) {
		t.Fatalf("outside: %q", got)
	}
}

func TestPresetRootIsALink(t *testing.T) {
	e := newEnv(t)
	outside := e.t.TempDir()
	e.put(filepath.Join(outside, "Vital", "P.new", "x"), "x")
	e.ok(e.save(State{Plugins: []Plugin{{Name: "Vital"}}}))
	e.ok(os.Symlink(outside, e.PresetRoot))
	_, err := e.AddPack(Pack{Plugin: "Vital", Name: "P"}, e.job("A"))
	wantErr(t, err, "not a plain folder")
	wantErr(t, e.CleanUp(), "not a plain folder")
	if got := tree(t, outside); len(got) != 3 {
		t.Fatalf("%q", got)
	}
}

func TestAddPackUndo(t *testing.T) {
	e := newEnv(t)
	n := 0
	e.Chown = func(string) error {
		if n++; n == 5 {
			return errors.New("chown failed")
		}
		return nil
	}
	dir := e.job("A", "B")
	_, err := e.AddPack(Pack{Plugin: "Vital", Name: "P"}, dir)
	wantErr(t, err, "chown failed")
	e.wantTree()
	if got := tree(t, dir); len(got) != 2 {
		t.Fatalf("job %q", got)
	}
	// state cannot be saved
	e.ok(os.Mkdir(filepath.Join(e.Dir, "state.json.tmp"), 0o755))
	_, err = e.AddPack(Pack{Plugin: "Vital", Name: "P"}, dir)
	if err == nil {
		t.Fatal("want error")
	}
	e.wantTree()
}

func TestRemoveKeepsChanged(t *testing.T) {
	e := newEnv(t)
	e.add("Vital", "P", "A", "B", "C", "D")
	e.put(e.preset("Vital", "P", "B.vstpreset"), "mine now")
	e.ok(os.Remove(e.preset("Vital", "P", "C.vstpreset")))
	// same content through a link: not ours
	real := e.put(e.preset("real"), "data of D")
	e.ok(os.Remove(e.preset("Vital", "P", "D.vstpreset")))
	e.ok(os.Symlink(real, e.preset("Vital", "P", "D.vstpreset")))
	kept, err := e.RemovePack("Vital", "P")
	if kept != 2 || err != nil {
		t.Fatal(kept, err)
	}
	e.wantTree("Vital", "Vital/P", "Vital/P/B.vstpreset", "Vital/P/D.vstpreset", "real")
	if len(e.state().Packs) != 0 {
		t.Fatal("still in the state")
	}
	// nothing changed: empty folders go, the root stays
	e.add("Surge XT", "P", "A")
	if kept, err := e.RemovePack("Surge XT", "P"); kept != 0 || err != nil {
		t.Fatal(kept, err)
	}
	e.wantTree("Vital", "Vital/P", "Vital/P/B.vstpreset", "Vital/P/D.vstpreset", "real")
}

func TestRemoveKeepsOtherPacks(t *testing.T) {
	e := newEnv(t)
	e.add("Vital", "One", "A")
	two := e.add("Vital", "Two", "A")
	if kept, err := e.RemovePack("Vital", "One"); kept != 0 || err != nil {
		t.Fatal(kept, err)
	}
	e.wantTree("Vital", "Vital/Two", "Vital/Two/A.vstpreset")
	if st := e.state(); !reflect.DeepEqual(st.Packs, []Pack{two}) {
		t.Fatalf("%+v", st)
	}
	_, err := e.RemovePack("Vital", "One")
	wantErr(t, err, "no pack")
}

func TestRemoveStaysInside(t *testing.T) {
	e := newEnv(t)
	out := e.put(filepath.Join(e.Library, "Samples", "a.wav"), "x")
	in := e.put(e.preset("Vital", "P", "A.vstpreset"), "x")
	for _, bad := range []string{out, e.PresetRoot + "/../Samples/a.wav", e.PresetRoot, "Vital/P/A.vstpreset"} {
		before := State{Packs: []Pack{{Plugin: "Vital", Name: "P", Files: map[string]string{in: hashOf([]byte("x")), bad: hashOf([]byte("x"))}}}}
		e.ok(e.save(before))
		_, err := e.RemovePack("Vital", "P")
		wantErr(t, err, "outside")
		if !reflect.DeepEqual(e.state(), before) {
			t.Fatal("state changed")
		}
		for _, f := range []string{out, in} {
			if _, err := os.Stat(f); err != nil {
				t.Fatal(err)
			}
		}
	}
	// a parent became a link
	e.ok(e.save(State{Packs: []Pack{{Plugin: "Vital", Name: "L", Files: map[string]string{
		in: hashOf([]byte("x")), e.preset("Link", "L", "a.wav"): hashOf([]byte("x"))}}}}))
	e.ok(os.MkdirAll(e.preset("Link"), 0o755))
	e.ok(os.Symlink(filepath.Dir(out), e.preset("Link", "L")))
	_, err := e.RemovePack("Vital", "L")
	wantErr(t, err, "not a plain folder")
	for _, f := range []string{out, in} {
		if _, err := os.Stat(f); err != nil {
			t.Fatal(err)
		}
	}
}

func TestStartCleansUp(t *testing.T) {
	e := newEnv(t)
	e.add("Vital", "Done", "A")
	half := e.add("Vital", "Half", "A")
	// stopped after the state, before the rename
	e.ok(os.Rename(e.preset("Vital", "Half"), e.preset("Vital", "Half.new")))
	// stopped before the state
	e.put(e.preset("Vital", "Lost.new", "A.vstpreset"), "x")
	// plugin known, no pack yet
	st := e.state()
	st.Plugins = []Plugin{{ID: "surge", Name: "Surge XT"}}
	e.ok(e.save(st))
	e.put(e.preset("Surge XT", "Factory.new", "A.vstpreset"), "x")
	// job leftovers, with a link to outside
	out := e.put(filepath.Join(e.Library, "keep"), "x")
	e.put(filepath.Join(e.Dir, "tmp", "job", "deep", "f"), "x")
	e.ok(os.Symlink(e.Library, filepath.Join(e.Dir, "tmp", "link")))

	e.ok(e.CleanUp())
	e.wantTree("Surge XT", "Vital", "Vital/Done", "Vital/Done/A.vstpreset", "Vital/Half", "Vital/Half/A.vstpreset")
	if got := tree(t, filepath.Join(e.Dir, "tmp")); len(got) != 0 {
		t.Fatalf("tmp %q", got)
	}
	if _, err := os.Stat(out); err != nil {
		t.Fatal(err)
	}
	if kept, err := e.RemovePack("Vital", half.Name); kept != 0 || err != nil {
		t.Fatal(kept, err)
	}
	// second run: nothing to do
	e.ok(e.CleanUp())
}

func TestCleanUpLeavesOthers(t *testing.T) {
	e := newEnv(t)
	e.add("Vital", "P", "A")
	e.put(e.preset("Diva", "Mine.new", "A.vstpreset"), "x") // not our plugin folder
	outside := e.t.TempDir()
	e.put(filepath.Join(outside, "keep"), "x")
	e.ok(os.Symlink(outside, e.preset("Vital", "Link.new")))
	err := e.CleanUp()
	wantErr(t, err, e.preset("Diva", "Mine.new"))
	wantErr(t, err, e.preset("Vital", "Link.new"))
	e.wantTree("Diva", "Diva/Mine.new", "Diva/Mine.new/A.vstpreset", "Vital", "Vital/Link.new", "Vital/P", "Vital/P/A.vstpreset")
	if got := tree(t, outside); len(got) != 1 {
		t.Fatalf("%q", got)
	}
}

func TestCleanUpNothingThere(t *testing.T) {
	e := newEnv(t)
	e.ok(os.RemoveAll(e.Dir))
	e.ok(e.CleanUp())
}

func TestBadStateFile(t *testing.T) {
	for _, bad := range []string{"", "{", "null", "{}", `{"version": 2}`, `{"version": 1} x`, `{"version": 1, "packs": 3}`} {
		e := newEnv(t)
		e.add("Vital", "P", "A")
		state := e.put(filepath.Join(e.Dir, "state.json"), bad)
		job := e.job("B")
		e.put(e.preset("Vital", "Lost.new", "A.vstpreset"), "x")
		before := append(tree(t, e.PresetRoot), tree(t, e.Dir)...)
		if _, err := e.Load(); err == nil {
			t.Errorf("%q: no error", bad)
		}
		if _, err := e.AddPack(Pack{Plugin: "Vital", Name: "Q"}, job); err == nil {
			t.Error("AddPack worked")
		}
		if _, err := e.RemovePack("Vital", "P"); err == nil {
			t.Error("RemovePack worked")
		}
		if err := e.CleanUp(); err == nil {
			t.Error("CleanUp worked")
		}
		if after := append(tree(t, e.PresetRoot), tree(t, e.Dir)...); !slices.Equal(before, after) {
			t.Errorf("before %q\nafter %q", before, after)
		}
		if b, _ := os.ReadFile(state); string(b) != bad {
			t.Error("state changed")
		}
	}
	e := newEnv(t)
	if st := e.state(); len(st.Packs)+len(st.Plugins) != 0 {
		t.Errorf("%+v", st)
	}
}

func TestConvertAsksHelper(t *testing.T) {
	e := newEnv(t)
	out := filepath.Join(e.job(), "out")
	digest := strings.Repeat("ab", 32)
	var calls [][]string
	e.Helper = fakeHelper(func(args []string) (string, error) {
		calls = append(calls, args)
		if args[0] == "digests" {
			return `{"digests": {"` + digest + `": "/x"}}`, nil
		}
		known := strings.TrimPrefix(args[len(args)-1], "--known=")
		if b, err := os.ReadFile(known); err != nil || string(b) != digest+"\n" {
			t.Errorf("known %q %v", b, err)
		}
		return fmt.Sprintf(`{"made": [{"file": %q, "class_id": %q}, {"file": %q, "class_id": %q}],
			"same": 3, "same_ids": {%q: 1, %q: 2}, "bad": [{"file": "x", "why": "y"}]}`,
			filepath.Join(out, vital, "a"), vital, filepath.Join(out, vital, "b"), vital, vital, surge), nil
	})
	got, err := e.Convert("/src", "a/**", out)
	e.ok(err)
	want := map[string]*Converted{
		vital: {Dir: filepath.Join(out, vital), Files: 2, Same: 1}, surge: {Same: 2}, "": {Bad: 1}}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got %v", got)
	}
	if !slices.Equal(calls[0], []string{"digests", e.Library}) || !slices.Equal(calls[1][:4], []string{"convert", "/src", out, "--glob=a/**"}) {
		t.Errorf("calls %q", calls)
	}
	if got := tree(t, filepath.Dir(out)); len(got) != 0 {
		t.Errorf("left %q", got)
	}
	// helper output is not trusted
	for _, bad := range []string{`x`, `{"made": [{"file": "/etc/a", "class_id": "` + vital + `"}]}`, `{"made": [{"file": "/etc/a", "class_id": "../.."}]}`} {
		e.Helper = fakeHelper(func(args []string) (string, error) {
			if args[0] == "digests" {
				return `{"digests": {}}`, nil
			}
			return bad, nil
		})
		if _, err := e.Convert("/src", "", out); err == nil {
			t.Errorf("%s: no error", bad)
		}
	}
}

func TestTryDeletesBad(t *testing.T) {
	e := newEnv(t)
	dir := e.job("A", "B", "C")
	c := &Converted{Dir: dir, Files: 3, Bad: 1}
	e.Helper = fakeHelper(func(args []string) (string, error) {
		if !slices.Equal(args, []string{"try", "/b.vst3", vital, dir}) {
			t.Errorf("args %q", args)
		}
		return `{"ok": 2, "bad": [{"file": "B.vstpreset", "why": "crash"}]}`, nil
	})
	e.ok(e.Try("/b.vst3", vital, c))
	if c.Files != 2 || c.Bad != 2 || !slices.Equal(tree(t, dir), []string{"A.vstpreset", "C.vstpreset"}) {
		t.Errorf("%+v %q", c, tree(t, dir))
	}
	keep := e.put(filepath.Join(e.Dir, "tmp", "keep"), "x")
	e.Helper = fakeHelper(func([]string) (string, error) { return `{"bad": [{"file": "../keep"}]}`, nil })
	if err := e.Try("/b.vst3", vital, c); err == nil {
		t.Error("want error")
	}
	if _, err := os.Stat(keep); err != nil {
		t.Error(err)
	}
	// no files: plugin not started
	e.Helper = fakeHelper(func([]string) (string, error) { t.Error("called"); return "", nil })
	e.ok(e.Try("/b.vst3", vital, &Converted{Same: 2}))
}

func TestHashTree(t *testing.T) {
	e := newEnv(t)
	hash := func(files ...string) string {
		dir := t.TempDir()
		for i := 0; i < len(files); i += 2 {
			e.put(filepath.Join(dir, files[i]), files[i+1])
		}
		h, err := hashTree(dir)
		e.ok(err)
		return h
	}
	base := hash("a/b", "1", "a.c", "2")
	if base != hash("a.c", "2", "a/b", "1") {
		t.Error("order matters")
	}
	seen := map[string]bool{base: true}
	for _, files := range [][]string{{"a/b", "2", "a.c", "1"}, {"a/b", "1"}, {"a/b", "1", "a.d", "2"}, {"a/b", "12", "a.c", ""}, {}} {
		h := hash(files...)
		if seen[h] {
			t.Errorf("%q: same hash", files)
		}
		seen[h] = true
	}
	dir := t.TempDir()
	e.ok(os.Symlink("/etc/hosts", filepath.Join(dir, "l")))
	_, err := hashTree(dir)
	wantErr(t, err, "link")
	link := filepath.Join(t.TempDir(), "l")
	e.ok(os.Symlink(t.TempDir(), link))
	if _, err := hashTree(link); err == nil {
		t.Error("link as bundle")
	}
}

// asMe runs the real helper with no user switch.
func asMe(t *testing.T) ExecHelper {
	if _, err := exec.LookPath("python3"); err != nil {
		t.Skip("no python3")
	}
	return ExecHelper{Dir: filepath.Join(t.TempDir(), "helper"), run: func(_ time.Duration, argv []string) ([]byte, error) {
		return exec.Command(argv[0], argv[1:]...).Output()
	}}
}

func TestSameContentSkipped(t *testing.T) {
	e := newEnv(t)
	e.Helper = asMe(t)
	src := filepath.Join(e.job(), "in")
	e.put(filepath.Join(src, "One.vital"), `{"preset_style": "Bass", "settings": {"volume": 1.5}}`)
	first, err := e.Convert(src, "", filepath.Join(e.job(), "out"))
	e.ok(err)
	c := first[vital]
	if len(first) != 1 || c == nil || c.Files != 1 || c.Same != 0 {
		t.Fatalf("%+v", first)
	}
	p, err := e.AddPack(Pack{Plugin: "Vital", ClassID: vital, Name: "Mine", Source: "user"}, c.Dir)
	e.ok(err)
	e.wantTree("Vital", "Vital/Mine", "Vital/Mine/Bass - One.vstpreset")
	// anywhere in the User Library, any name
	e.ok(os.Rename(e.preset("Vital", "Mine", "Bass - One.vstpreset"), filepath.Join(e.Library, "x.vstpreset")))
	second, err := e.Convert(src, "", filepath.Join(e.job(), "out"))
	e.ok(err)
	if want := (map[string]*Converted{vital: {Same: 1}}); !reflect.DeepEqual(second, want) {
		t.Fatalf("%+v", second[vital])
	}
	again, err := e.AddPack(Pack{Plugin: "Vital", ClassID: vital, Name: "Mine", Source: "user", Same: 1}, second[vital].Dir)
	e.ok(err)
	if !reflect.DeepEqual(again, p) {
		t.Errorf("%+v", again)
	}
}

func TestHelperError(t *testing.T) {
	h := asMe(t)
	_, err := h.Run(time.Minute, "scan", "/no/such/folder")
	if err == nil || err.Error() != "There is no folder /no/such/folder." {
		t.Fatalf("%v", err)
	}
	// plugin_info.py is beside it: the plugin fails, not the import
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "a.vstpreset"), []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	_, err = h.Run(time.Minute, "try", "/no.vst3", vital, dir)
	wantErr(t, err, "did not load")
	if strings.Contains(err.Error(), "plugin_info") {
		t.Fatal(err)
	}
	h.run = func(time.Duration, []string) ([]byte, error) { return []byte("junk"), errors.New("exit 1") }
	_, err = h.Run(time.Minute, "scan")
	wantErr(t, err, "exit 1")
}
