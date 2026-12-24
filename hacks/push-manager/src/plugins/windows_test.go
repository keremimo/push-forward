package plugins

import (
	"os"
	"path/filepath"
	"testing"
)

// The Rust part has put a Windows plugin aside. We leave it there.
func TestWindowsLeftAlone(t *testing.T) {
	sh := newShop(t)
	bundle := sh.inStaged("Win.vst3")
	contents := filepath.Join(bundle, "Contents")
	if err := os.MkdirAll(contents, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(contents, windowsMark), nil, 0o644); err != nil {
		t.Fatal(err)
	}
	hash, err := hashTree(bundle)
	if err != nil {
		t.Fatal(err)
	}
	p := Plugin{ID: "user-win", Name: "Win", Phase: phaseStaged, Bundles: map[string]string{bundle: hash}}
	if err := sh.save(State{Plugins: []Plugin{p}}); err != nil {
		t.Fatal(err)
	}
	for name, do := range map[string]func() error{
		"FillEmpty": sh.FillEmpty,
		"CleanUp":   sh.CleanUp,
		"Apply":     func() error { return sh.ApplyWhileStopped(t.Context()) },
	} {
		if err := do(); err != nil {
			t.Errorf("%s: %v", name, err)
		}
		if exists(sh.vst3("Win.vst3")) || !exists(bundle) {
			t.Errorf("%s moved it", name)
		}
		sh.wantPhase("user-win", phaseStaged)
	}
	st, err := sh.Load()
	if err != nil {
		t.Fatal(err)
	}
	if !st.NeedsRestart() || sh.Moving(st).NeedsRestart() {
		t.Error("needs a restart")
	}
	if rows := sh.Rows(st, nil); len(rows) != 1 || !rows[0].Windows {
		t.Errorf("%+v", rows)
	}
	if err := sh.MarkRemove("user-win"); err != nil {
		t.Fatal(err)
	}
	if err := sh.ApplyWhileStopped(t.Context()); err != nil {
		t.Fatal(err)
	}
	if exists(bundle) {
		t.Error("removed, and still there")
	}
}

func TestWindowsRecipeRefused(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	r.Package.System = "windows"
	if _, err := sh.Install(t.Context(), r, nil); err == nil || err.Error() != ErrWindows.Error() {
		t.Errorf("%v", err)
	}
	sh.nothing()
}
