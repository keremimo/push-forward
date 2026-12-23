package update

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// scripts writes one file per text, "-" = no file, and returns the paths.
func scripts(t *testing.T, texts ...string) []string {
	t.Helper()
	dir := t.TempDir()
	var paths []string
	for i, text := range texts {
		p := filepath.Join(dir, string(rune('a'+i)))
		if text != "-" {
			if err := os.WriteFile(p, []byte(text), 0o755); err != nil {
				t.Fatal(err)
			}
		}
		paths = append(paths, p)
	}
	return paths
}

func TestInstalledLayout(t *testing.T) {
	with := func(line string) string { return "#!/bin/sh\nstart\n" + line + "\n" }
	one, two := with("# push-hack-layout: 1"), with("# push-hack-layout: 2")
	for name, c := range map[string]struct {
		texts []string
		want  int
	}{
		"all the same":            {[]string{two, two, two}, 2},
		"one smaller":             {[]string{two, one, two}, 1},
		"last one smaller":        {[]string{two, two, one}, 1},
		"one without the line":    {[]string{two, with("exit"), two}, 0},
		"one is missing":          {[]string{two, two, "-"}, 0},
		"all missing":             {[]string{"-", "-", "-"}, 0},
		"no scripts at all":       {nil, 0},
		"empty file":              {[]string{two, ""}, 0},
		"no newline at the end":   {[]string{strings.TrimSpace(two)}, 2},
		"more digits":             {[]string{with("# push-hack-layout: 12")}, 12},
		"no number":               {[]string{with("# push-hack-layout:")}, 0},
		"not filled in":           {[]string{with("# push-hack-layout: {{LAYOUT}}")}, 0},
		"text after the number":   {[]string{with("# push-hack-layout: 2x")}, 0},
		"Windows line end":        {[]string{with("# push-hack-layout: 2\r")}, 0},
		"negative":                {[]string{with("# push-hack-layout: -2")}, 0},
		"plus":                    {[]string{with("# push-hack-layout: +2")}, 0},
		"zero":                    {[]string{with("# push-hack-layout: 0")}, 0},
		"far too big":             {[]string{with("# push-hack-layout: 99999999999999999999999")}, 0},
		"two different numbers":   {[]string{with("# push-hack-layout: 2\n# push-hack-layout: 3")}, 0},
		"good and damaged":        {[]string{with("# push-hack-layout: 2\n# push-hack-layout: ?")}, 0},
		"not at the line's start": {[]string{with("echo # push-hack-layout: 2")}, 0},
	} {
		if got := InstalledLayout(scripts(t, c.texts...)...); got != c.want {
			t.Errorf("%s: %d, want %d", name, got, c.want)
		}
	}
	dir := t.TempDir() // a folder in place of the script
	if got := InstalledLayout(dir); got != 0 {
		t.Errorf("folder: %d", got)
	}
}

// installer: the bar shows and names the installer, nothing offers an install.
func (f *flow) installer(version string) {
	f.t.Helper()
	s := f.c.Status()
	if !s.NeedsInstaller || s.Available || !s.Visible() || s.Refused != ErrNeedsInstaller.Error() {
		f.t.Errorf("status: %+v", s)
	}
	if v, ok := f.c.Pending(); ok {
		f.t.Errorf("offers %s", v)
	}
	if v, ok := f.c.NeedsInstaller(); !ok || v != version {
		f.t.Errorf("bar for %q %v, want %s", v, ok, version)
	}
	body := do(f.mux, "GET", "/api/update/status", "").Body.String()
	for _, want := range []string{`"needs_installer":true`, `"visible":true`, `"available":false`, "installer on a computer"} {
		if !strings.Contains(body, want) {
			f.t.Errorf("page has no %s: %s", want, body)
		}
	}
}

func TestHigherLayoutNeedsTheInstaller(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.r.build("1.2.0")
	f.r.man.Layout = 2
	rel := f.addManifest("1.2.0", "release")
	if err := f.check(); err != nil {
		t.Fatal(err)
	}
	f.installer("1.2.0")
	f.refused(rel, ErrNeedsInstaller) // also: archive never asked for
	f.start()
	f.installer("1.2.0") // also after a restart

	f.c.Dismiss("1.2.0")
	if _, ok := f.c.NeedsInstaller(); ok || f.c.Status().Visible() {
		t.Error("dismissed, but the bar shows")
	}
	f.c.Dismiss("")

	// --repair of the new version: the number goes up, no new check needed
	f.layout = 2
	f.now = f.now.Add(10 * time.Second)
	f.offered("1.2.0")
	if _, ok := f.c.NeedsInstaller(); ok {
		t.Error("still wants the installer")
	}
	// a system update takes the scripts away
	f.layout = 0
	f.now = f.now.Add(10 * time.Second)
	f.installer("1.2.0")
	f.layout = 3
	f.now = f.now.Add(10 * time.Second)
	f.offered("1.2.0")
	if err := f.a.Run(rel); err != nil {
		t.Fatal(err)
	}
}

// What counts is the number at the install, not the one of the offer.
func TestLayoutGoneAfterTheOffer(t *testing.T) {
	f := newFlow(t, "1.0.0")
	rel := f.add("1.2.0", "1.2.0", "release")
	f.check()
	f.offered("1.2.0")
	f.layout = 0
	if err := f.a.Run(rel); err != ErrNeedsInstaller {
		t.Fatalf("%v", err)
	}
	f.r.untouched()
}

// A new layout often comes with files this version does not know: the installer is the answer.
func TestInstallerComesBeforeUnknownFiles(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.r.files["later/file"] = []byte("x")
	f.r.build("1.2.0")
	f.r.man.Layout = 2
	f.refusedLater(f.addManifest("1.2.0", "release"))
}

func (f *flow) refusedLater(rel Release) {
	f.t.Helper()
	f.check()
	f.installer(rel.Version)
	f.layout = 2
	f.now = f.now.Add(10 * time.Second)
	f.offered("")
	if s := f.c.Status(); !strings.Contains(s.Refused, "later/file") || s.NeedsInstaller {
		f.t.Errorf("status: %+v", s)
	}
}

func TestManifestWithoutLayoutIsRefused(t *testing.T) {
	for name, text := range map[string]string{
		"missing":         `"x":1`,
		"needs_reinstall": `"needs_reinstall":false`,
		"zero":            `"layout":0`,
		"negative":        `"layout":-1`,
		"null":            `"layout":null`,
		"text":            `"layout":"1"`,
		"fraction":        `"layout":1.5`,
	} {
		f := newFlow(t, "1.0.0")
		rel := f.add("1.2.0", "1.2.0", "release")
		man := f.files["/1.2.0/manifest.json"]
		changed := []byte(strings.Replace(string(man), `"layout":1`, text, 1))
		if string(changed) == string(man) {
			t.Fatal("manifest not changed")
		}
		f.files["/1.2.0/manifest.json"] = changed
		f.files["/1.2.0/manifest.json.B633F52318D5418D.minisig"] = testSign(t, "release", changed)
		f.check()
		f.offered("")
		if s := f.c.Status(); s.Refused == "" || s.NeedsInstaller {
			t.Errorf("%s: %+v", name, s)
		}
		if err := f.a.Run(rel); err == nil {
			t.Errorf("%s: installed", name)
		}
		f.r.untouched()
		for _, p := range f.gets {
			if strings.HasSuffix(p, ".tar.gz") {
				t.Errorf("%s: downloaded %s", name, p)
			}
		}
	}
}

// Not told where the scripts are: as if there were none.
func TestNoLayoutFunction(t *testing.T) {
	f := newFlow(t, "1.0.0")
	rel := f.add("1.2.0", "1.2.0", "release")
	f.c.cfg.Layout, f.a.cfg.Layout = nil, nil
	f.check()
	f.installer("1.2.0")
	if err := f.a.Run(rel); err != ErrNeedsInstaller {
		t.Errorf("%v", err)
	}
}

// Verdict in the file is from a build that did not save the layout: look again, at once.
func TestSavedVerdictWithoutLayout(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.add("1.2.0", "1.2.0", "release")
	f.check()
	f.editState(func(m map[string]any) { delete(m["verdict"].(map[string]any), "layout") })
	f.offered("")
	if err := f.c.Check(context.Background(), false); err != nil {
		t.Fatal(err)
	}
	f.offered("1.2.0")
}
