package wholefile

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"testing"
)

// A power cut before any step must leave the whole old or the whole new file.
// So the order counts: data on the disk, then the name, then the folder.
func TestOrder(t *testing.T) {
	dir := t.TempDir()
	p := filepath.Join(dir, "a.cfg")
	if err := os.WriteFile(p, []byte("old"), 0o600); err != nil {
		t.Fatal(err)
	}
	var steps []string
	Before = func(step, path string) error {
		steps = append(steps, step)
		if path != p {
			t.Errorf("%s: %s", step, path)
		}
		want := "old"
		if step == SyncFolder {
			want = "new text"
		}
		if got, _ := os.ReadFile(p); string(got) != want {
			t.Errorf("before %s: %q", step, got)
		}
		return nil
	}
	defer func() { Before = nil }()
	if err := Write(p, []byte("new text"), 0o640, nil); err != nil {
		t.Fatal(err)
	}
	if want := []string{WriteNew, Sync, Rename, SyncFolder}; !slices.Equal(steps, want) {
		t.Errorf("%v", steps)
	}
	if fi, _ := os.Stat(p); fi.Mode().Perm() != 0o640 {
		t.Errorf("%v", fi.Mode())
	}
}

// Trouble in a step: old file as it was, nothing left beside it.
func TestTrouble(t *testing.T) {
	defer func() { Before = nil }()
	for _, bad := range []string{WriteNew, Sync, Rename} {
		dir := t.TempDir()
		p := filepath.Join(dir, "a.cfg")
		_ = os.WriteFile(p, []byte("old"), 0o600)
		no := errors.New("no")
		Before = func(step, _ string) error {
			if step == bad {
				return no
			}
			return nil
		}
		if err := Write(p, []byte("new"), 0o600, nil); !errors.Is(err, no) {
			t.Errorf("%s: %v", bad, err)
		}
		got, _ := os.ReadFile(p)
		if list, _ := os.ReadDir(dir); string(got) != "old" || len(list) != 1 {
			t.Errorf("%s: %q, %d files", bad, got, len(list))
		}
	}
	if err := Write(filepath.Join(t.TempDir(), "no", "a"), nil, 0o600, nil); err == nil {
		t.Error("no folder, no error")
	}
}

// Last step fails, but the file is in place: nobody may say that it did not work.
func TestOnlyFolderNotSynced(t *testing.T) {
	defer func() { Before = nil }()
	for name, now := range map[string]string{"ours": "new", "somebody else's": "other"} {
		p := filepath.Join(t.TempDir(), "a.cfg")
		no := errors.New("no")
		Before = func(step, _ string) error {
			if step != SyncFolder {
				return nil
			}
			_ = os.WriteFile(p, []byte(now), 0o600)
			return no
		}
		if err := Write(p, []byte("new"), 0o600, nil); (err == nil) != (now == "new") {
			t.Errorf("%s: %v", name, err)
		}
	}
}

func TestOwnerFrom(t *testing.T) {
	dir := t.TempDir()
	like := filepath.Join(dir, "like")
	_ = os.WriteFile(like, nil, 0o600)
	fi, err := os.Stat(like)
	if err != nil {
		t.Fatal(err)
	}
	if err := Write(filepath.Join(dir, "a"), []byte("x"), fi.Mode(), fi); err != nil {
		t.Fatal(err)
	}
}
