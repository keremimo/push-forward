package pluginracks

import (
	"bytes"
	"compress/gzip"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// liveSaves: what Live writes when the user saves the rack at p: the plugin's
// state is in it.
func liveSaves(t *testing.T, p string) []byte {
	t.Helper()
	data, err := os.ReadFile(p)
	if err != nil {
		t.Fatal(err)
	}
	z, err := gzip.NewReader(bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	xml, err := io.ReadAll(z)
	if err != nil {
		t.Fatal(err)
	}
	return zipped(strings.Replace(string(xml), "<ProcessorState />", "<ProcessorState>\n\t0011AABB\n</ProcessorState>", 1))
}

func zipped(xml string) []byte {
	var b bytes.Buffer
	z := gzip.NewWriter(&b)
	_, _ = z.Write([]byte(xml))
	_ = z.Close()
	return b.Bytes()
}

func (e *env) files(root string) map[string]bool {
	m, err := loadManifest(root)
	if err != nil {
		e.t.Fatal(err)
	}
	return m.files
}

// The user turns knobs on a rack of ours and saves it under the same name.
func TestSavedOverOurs(t *testing.T) {
	for name, theirs := range map[string]func(p string) []byte{
		"saved by Live": func(p string) []byte { return liveSaves(t, p) },
		"not a rack":    func(string) []byte { return []byte("mine") },
		"cut":           func(p string) []byte { return liveSaves(t, p)[:100] },
	} {
		t.Run(name, func(t *testing.T) {
			e := newEnv(t)
			e.add(uidA, "Syn", "Acme", "instrument", Param{ID: 7, Flags: 1})
			e.add(uidB, "Verb", "Acme", "effect", Param{ID: 8, Flags: 1})
			Sync(e.cfg)
			syn, second := filepath.Join(e.inst, "Acme", "Syn.adg"), filepath.Join(e.inst, "Acme", "Syn (2).adg")
			verb := filepath.Join(e.eff, "Acme", "Verb.adg")
			saved := theirs(syn)
			if err := errors.Join(os.WriteFile(syn, saved, 0o600), os.Chmod(syn, 0o600)); err != nil {
				t.Fatal(err)
			}
			same := func(when string) {
				t.Helper()
				got, err := os.ReadFile(syn)
				if err != nil || !bytes.Equal(got, saved) {
					t.Fatalf("%s: the user's rack is changed: %v, %d bytes", when, err, len(got))
				}
				if fi, _ := os.Stat(syn); fi.Mode().Perm() != 0o600 {
					t.Errorf("%s: mode %v", when, fi.Mode())
				}
			}

			r := Sync(e.cfg)
			same("sync")
			if !exists(second) || r.Written != 1 || r.Removed != 0 || len(r.Errors) != 0 {
				t.Errorf("sync: %+v, second there: %v", r, exists(second))
			}
			if got := e.files(e.inst); len(got) != 1 || !got["Acme/Syn (2).adg"] {
				t.Errorf("list: %v", got)
			}
			if r = Sync(e.cfg); r.Written != 0 || r.Removed != 0 { // and it stays so
				t.Errorf("second sync: %+v", r)
			}

			all := e.run.plugins
			e.run.plugins = slices.DeleteFunc(slices.Clone(all), func(p Plugin) bool { return p.UID == uidA })
			Sync(e.cfg)
			same("plugin gone")
			if exists(second) || !exists(verb) {
				t.Error("plugin gone: ours stays, or another one went")
			}
			e.run.plugins = all
			Sync(e.cfg)
			Clear(e.cfg)
			same("switched off")
			if exists(second) || exists(verb) {
				t.Error("switched off: ours stays")
			}
			Sync(e.cfg)
			same("switched on")
			if !exists(second) {
				t.Error("switched on: no rack of ours")
			}
		})
	}
}

// Switched off, or plugin gone, before any sync has seen the change.
func TestSavedOverOursThenGone(t *testing.T) {
	for name, do := range map[string]func(e *env){
		"off":         func(e *env) { Clear(e.cfg) },
		"plugin gone": func(e *env) { e.run.plugins = nil; Sync(e.cfg) },
	} {
		e := newEnv(t)
		e.add(uidA, "Syn", "Acme", "instrument")
		Sync(e.cfg)
		syn := filepath.Join(e.inst, "Acme", "Syn.adg")
		saved := liveSaves(t, syn)
		_ = os.WriteFile(syn, saved, 0o644)
		do(e)
		if got, _ := os.ReadFile(syn); !bytes.Equal(got, saved) {
			t.Errorf("%s: %d bytes left", name, len(got))
		}
		if e.files(e.inst)["Acme/Syn.adg"] {
			t.Errorf("%s: still on our list", name)
		}
	}
}

// A bare rack is ours, also one from an older version of our template.
func TestBareRackStaysOurs(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	syn := filepath.Join(e.inst, "Acme", "Syn.adg")
	ours, _ := os.ReadFile(syn)
	_ = os.WriteFile(syn, zipped("<Ableton><ProcessorState /></Ableton>"), 0o644)
	if r := Sync(e.cfg); r.Written != 1 || exists(filepath.Join(e.inst, "Acme", "Syn (2).adg")) {
		t.Errorf("%+v", r)
	}
	if got, _ := os.ReadFile(syn); !bytes.Equal(got, ours) {
		t.Error("not written again")
	}
	if r := Clear(e.cfg); r.Removed != 1 || exists(syn) {
		t.Errorf("%+v", r)
	}
}

// Empty is what a power cut leaves. No user made it.
func TestEmptyRackIsOurs(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	syn := filepath.Join(e.inst, "Acme", "Syn.adg")
	ours, _ := os.ReadFile(syn)
	_ = os.WriteFile(syn, nil, 0o644)
	if r := Sync(e.cfg); r.Written != 1 || exists(filepath.Join(e.inst, "Acme", "Syn (2).adg")) {
		t.Errorf("%+v", r)
	}
	if got, _ := os.ReadFile(syn); !bytes.Equal(got, ours) {
		t.Error("not repaired")
	}
	_ = os.WriteFile(syn, nil, 0o644)
	if r := Clear(e.cfg); r.Removed != 1 || exists(syn) {
		t.Errorf("%+v", r)
	}
}

// A disk error says nothing about whose rack it is. It is left alone, stays on our
// list, and gets no second one beside it.
func TestUnreadableRack(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root can read all")
	}
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument", Param{ID: 7, Flags: 1})
	Sync(e.cfg)
	syn := filepath.Join(e.inst, "Acme", "Syn.adg")
	ours, _ := os.ReadFile(syn)
	alone := func(when string, r Result) {
		t.Helper()
		if !exists(syn) || exists(filepath.Join(e.inst, "Acme", "Syn (2).adg")) || !e.files(e.inst)["Acme/Syn.adg"] ||
			r.Written != 0 || r.Removed != 0 || len(r.Errors) != 1 {
			t.Errorf("%s: %+v, list %v", when, r, e.files(e.inst))
		}
	}
	if err := os.Chmod(syn, 0); err != nil {
		t.Fatal(err)
	}
	alone("sync", Sync(e.cfg))
	alone("sync again", Sync(e.cfg))
	all := e.run.plugins
	e.run.plugins = nil
	alone("plugin gone", Sync(e.cfg))
	alone("switched off", Clear(e.cfg))
	e.run.plugins = all
	_ = os.Chmod(syn, 0o644)
	if r := Sync(e.cfg); r.Written != 0 || len(r.Errors) != 0 {
		t.Errorf("readable again: %+v", r)
	}
	if got, _ := os.ReadFile(syn); !bytes.Equal(got, ours) {
		t.Error("changed")
	}
	if r := Clear(e.cfg); r.Removed != 1 || exists(syn) {
		t.Errorf("%+v", r)
	}
}

// A link at our place is not ours, and what it leads to is not touched.
func TestLinkOverOurs(t *testing.T) {
	e := newEnv(t)
	e.add(uidA, "Syn", "Acme", "instrument")
	Sync(e.cfg)
	syn, to := filepath.Join(e.inst, "Acme", "Syn.adg"), filepath.Join(e.dir, "mine.adg")
	if err := os.Rename(syn, to); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(to, syn); err != nil {
		t.Skip(err)
	}
	Sync(e.cfg)
	Clear(e.cfg)
	if fi, err := os.Lstat(syn); err != nil || fi.Mode()&os.ModeSymlink == 0 || !exists(to) {
		t.Errorf("link: %v %v, its file there: %v", fi, err, exists(to))
	}
}
