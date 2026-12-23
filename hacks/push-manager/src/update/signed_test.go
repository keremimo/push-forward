package update

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// flow: a made-up GitHub, a checker and an installer of one build.
type flow struct {
	t     *testing.T
	r     *rel // files and tarball
	dir   string
	list  []string
	files map[string][]byte // by path
	gets  []string
	fail  string // path end that answers 500
	srv   *httptest.Server
	now   time.Time
	keys  []string
	have  string // installed version
	mux   *http.ServeMux
	c     *Checker
	a     *Applier
}

func newFlow(t *testing.T, installed string) *flow {
	f := &flow{t: t, r: newRel(t), dir: t.TempDir(), files: map[string][]byte{}, keys: []string{"release", "spare"},
		have: installed, now: time.Date(2026, 12, 23, 12, 0, 0, 0, time.UTC)}
	f.srv = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, q *http.Request) {
		f.gets = append(f.gets, q.URL.Path)
		if f.fail != "" && strings.HasSuffix(q.URL.Path, f.fail) {
			w.WriteHeader(500)
			return
		}
		if q.URL.Path == "/list" {
			w.Write([]byte("[" + strings.Join(f.list, ",") + "]"))
			return
		}
		b, ok := f.files[q.URL.Path]
		if !ok {
			w.WriteHeader(404)
			return
		}
		w.Write(b)
	}))
	t.Cleanup(f.srv.Close)
	f.start()
	return f
}

// start: Push Manager starts, with what is on the disk.
func (f *flow) start() {
	prefixes := []string{f.srv.URL + "/"}
	f.c = New(Config{Installed: f.have, URL: f.srv.URL + "/list", StatePath: filepath.Join(f.dir, "release-state.json"),
		Now: func() time.Time { return f.now }, Keys: testKeys(f.t, f.keys...), AllowedPrefixes: prefixes,
		Targets: f.r.targets, Dirs: f.r.dirs})
	f.a = NewApplier(ApplyConfig{Dir: f.r.dir, Targets: f.r.targets, Installed: f.have, AllowedPrefixes: prefixes, Vet: f.c.Vet,
		ExecFiles:   map[string]bool{pMgr: true, pCat: true},
		RunVersion:  func(string) (string, error) { return f.r.man.Version, nil },
		FreeBytes:   func(string) (uint64, error) { return 1 << 30, nil },
		StartHelper: func(string) (<-chan error, error) { return make(chan error), nil }})
	api := &API{C: f.c, S: OpenStore(filepath.Join(f.dir, "settings.json")), A: f.a, Dir: f.r.dir}
	f.mux = http.NewServeMux()
	api.Register(f.mux)
}

// add puts a release on the server: files of version signed, in the list as listed.
func (f *flow) add(listed, signed string, keys ...string) Release {
	f.t.Helper()
	f.r.build(signed)
	return f.addManifest(listed, keys...)
}

func (f *flow) addManifest(listed string, keys ...string) Release {
	f.t.Helper()
	at := "/" + listed + "/"
	man, _ := json.Marshal(f.r.man)
	files := map[string][]byte{"manifest.json": man, f.r.man.Tarball.Name: f.r.tarGz}
	for _, k := range keys {
		files["manifest.json."+KeyNumber(testKeys(f.t, k)[0])+".minisig"] = testSign(f.t, k, man)
	}
	out := Release{Tag: "v" + listed, Version: listed}
	var assets []string
	for name, b := range files {
		f.files[at+name] = b
		out.Assets = append(out.Assets, Asset{Name: name, URL: f.srv.URL + at + name, Size: int64(len(b))})
		assets = append(assets, `{"name":"`+name+`","browser_download_url":"`+f.srv.URL+at+name+`","size":1}`)
	}
	f.list = append(f.list, `{"tag_name":"v`+listed+`","html_url":"https://github.com/x","assets":[`+strings.Join(assets, ",")+`]}`)
	return out
}

func (f *flow) check() error {
	f.t.Helper()
	f.now = f.now.Add(25 * time.Hour)
	return f.c.Check(context.Background(), true)
}

func (f *flow) offered(want string) {
	f.t.Helper()
	got, _ := f.c.Pending()
	if s := f.c.Status(); got != want || s.Available != (want != "") || s.Visible() != (want != "") {
		f.t.Fatalf("offers %q (available %v, %q), want %q", got, s.Available, s.Refused, want)
	}
}

// refused: not offered, says why, and an install by any way changes nothing.
func (f *flow) refused(rel Release, want error) {
	f.t.Helper()
	f.offered("")
	if s := f.c.Status(); s.Refused != want.Error() {
		f.t.Errorf("status says %q, want %q", s.Refused, want)
	}
	if w := do(f.mux, "GET", "/api/update/status", ""); !strings.Contains(w.Body.String(), `"refused":"`+want.Error()+`"`) {
		f.t.Errorf("page: %s", w.Body)
	}
	if w := do(f.mux, "POST", "/api/update/apply", `{"version":"`+rel.Version+`"}`); w.Code != 409 || f.a.Busy() || w.Body.String() != want.Error()+"\n" {
		f.t.Errorf("apply = %d %s", w.Code, w.Body)
	}
	if err := f.a.Run(rel); !errors.Is(err, want) {
		f.t.Errorf("Run = %v, want %v", err, want)
	}
	f.a.set("", "", "") // Start does this, not Run
	f.r.untouched()
	for _, p := range f.gets {
		if strings.HasSuffix(p, ".tar.gz") {
			f.t.Errorf("downloaded %s", p)
		}
	}
}

func TestSignedIsOfferedAndInstalled(t *testing.T) {
	for _, key := range []string{"release", "spare"} {
		f := newFlow(t, "1.0.0")
		rel := f.add("1.2.0", "1.2.0", key)
		if err := f.check(); err != nil {
			t.Fatal(err)
		}
		f.offered("1.2.0")
		f.start()
		f.offered("1.2.0") // also after a restart, no new request
		if err := f.a.Run(rel); err != nil {
			t.Fatal(err)
		}
		if f.r.read(pMgr) != "new mgr" {
			t.Fatal("not installed")
		}
	}
}

func TestNotSignedIsRefused(t *testing.T) {
	for name, make := range map[string]func(f *flow) Release{
		"no signature file": func(f *flow) Release { return f.add("1.2.0", "1.2.0") },
		"unknown key only": func(f *flow) Release {
			f.keys = []string{"release"}
			f.start()
			return f.add("1.2.0", "1.2.0", "spare")
		},
		"no keys built in": func(f *flow) Release {
			f.keys = nil
			f.start()
			return f.add("1.2.0", "1.2.0", "release", "spare")
		},
		"signature of another version": func(f *flow) Release {
			f.add("1.1.0", "1.1.0", "release")
			rel := f.add("1.2.0", "1.2.0", "release")
			name := "manifest.json.B633F52318D5418D.minisig"
			f.files["/1.2.0/"+name] = f.files["/1.1.0/"+name]
			return rel
		},
		"unknown key under the name of ours": func(f *flow) Release {
			f.keys = []string{"release"}
			f.start()
			rel := f.add("1.2.0", "1.2.0", "release")
			f.files["/1.2.0/manifest.json.B633F52318D5418D.minisig"] = testSign(f.t, "spare", f.files["/1.2.0/manifest.json"])
			return rel
		},
		"manifest changed after signing": func(f *flow) Release {
			rel := f.add("1.2.0", "1.2.0", "release")
			f.files["/1.2.0/manifest.json"] = append(f.files["/1.2.0/manifest.json"], ' ')
			return rel
		},
	} {
		t.Run(name, func(t *testing.T) {
			f := newFlow(t, "1.0.0")
			rel := make(f)
			if err := f.check(); err != nil {
				t.Fatal(err)
			}
			f.refused(rel, ErrNotSigned)
			f.start()
			f.refused(rel, ErrNotSigned)
		})
	}
}

// The screen may have offered it: what counts is what comes at the install.
func TestSwitchedAfterTheOffer(t *testing.T) {
	f := newFlow(t, "1.0.0")
	rel := f.add("1.2.0", "1.2.0", "release")
	f.check()
	f.offered("1.2.0")
	f.r.files[pMgr] = []byte("evil mgr")
	f.list = nil
	f.add("1.2.0", "1.2.0") // same names, no new signature
	f.gets = nil
	if err := f.a.Run(rel); !errors.Is(err, ErrNotSigned) {
		t.Fatalf("%v", err)
	}
	f.r.untouched()
}

func TestListCallsAnOldOneNew(t *testing.T) {
	f := newFlow(t, "1.0.0")
	rel := f.add("9.9.9", "1.2.0", "release")
	f.check()
	f.offered("")
	if s := f.c.Status(); !strings.Contains(s.Refused, "1.2.0") {
		t.Errorf("says %q", s.Refused)
	}
	if err := f.a.Run(rel); err == nil {
		t.Error("installed")
	}
	f.r.untouched()
	// 9.9.9 was never signed, so it is not the newest seen
	f.list = nil
	f.add("1.3.0", "1.3.0", "release")
	f.check()
	f.offered("1.3.0")
}

func TestOlderThanSeen(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.add("1.3.0", "1.3.0", "release")
	f.check()
	f.offered("1.3.0")
	f.list = nil
	old := f.add("1.2.0", "1.2.0", "release")
	f.check()
	f.refused(old, ErrOlder)
	f.start()
	f.refused(old, ErrOlder)
	f.check()
	f.refused(old, ErrOlder)
	f.list = nil
	f.add("1.3.0", "1.3.0", "spare") // the same again is fine
	f.check()
	f.offered("1.3.0")
}

func (f *flow) editState(edit func(m map[string]any)) {
	f.t.Helper()
	file := f.c.cfg.StatePath
	b, err := os.ReadFile(file)
	var m map[string]any
	if err != nil || json.Unmarshal(b, &m) != nil {
		f.t.Fatalf("%v %s", err, b)
	}
	edit(m)
	b, _ = json.Marshal(m)
	if err := os.WriteFile(file, b, 0o644); err != nil {
		f.t.Fatal(err)
	}
	f.start()
}

// No number to compare with: the installed version still counts, and so does the signature.
func TestHighestMissingOrDamaged(t *testing.T) {
	for name, edit := range map[string]func(m map[string]any){
		"missing":   func(m map[string]any) { delete(m, "highest") },
		"empty":     func(m map[string]any) { m["highest"] = "" },
		"damaged":   func(m map[string]any) { m["highest"] = "1.3" },
		"no string": func(m map[string]any) { m["highest"] = 5 },
	} {
		t.Run(name, func(t *testing.T) {
			f := newFlow(t, "1.0.0")
			f.add("1.2.0", "1.2.0", "release")
			f.check()
			if b, _ := os.ReadFile(f.c.cfg.StatePath); !strings.Contains(string(b), `"highest": "1.2.0"`) {
				t.Fatalf("not saved: %s", b)
			}
			f.editState(edit)
			f.list = nil
			bad := f.add("1.4.0", "1.4.0")
			f.check()
			f.refused(bad, ErrNotSigned)
			f.list = nil
			f.add("1.3.0", "1.3.0", "release")
			f.check()
			f.offered("1.3.0")
			f.list = nil
			f.add("1.2.0", "1.2.0", "release") // the number is there again
			f.check()
			f.offered("")
		})
	}
}

// A list in our file that no key of this build stands for: not shown.
func TestSavedOfferNeedsAKeyOfThisBuild(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.add("1.2.0", "1.2.0", "spare")
	f.check()
	f.offered("1.2.0")
	f.keys = []string{"release"} // the next build dropped the key
	f.start()
	f.offered("")
	f.keys = nil
	f.start()
	f.offered("")
	f.keys = []string{"release", "spare"}
	f.editState(func(m map[string]any) { delete(m, "verdict") })
	f.offered("")
}

func TestNeedsReinstallIsNotOffered(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.r.build("1.2.0")
	f.r.man.NeedsReinstall = true
	rel := f.addManifest("1.2.0", "release")
	f.check()
	f.refused(rel, ErrNeedsReinstall)
}

func TestUnknownFileIsNotOffered(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.r.files["etc/passwd"] = []byte("x")
	f.add("1.2.0", "1.2.0", "release")
	f.check()
	f.offered("")
	if s := f.c.Status(); !strings.Contains(s.Refused, "etc/passwd") {
		t.Errorf("says %q", s.Refused)
	}
}

// Bench builds trust a key that is public. Their releases stay among themselves.
func TestBenchAndNormalDoNotMix(t *testing.T) {
	for _, c := range [][3]string{
		{"1.0.0", "1.2.0-bench", ""},
		{"1.0.0-bench", "1.2.0", ""},
		{"1.0.0-bench", "1.2.0-bench", "1.2.0-bench"},
	} {
		f := newFlow(t, c[0])
		rel := f.add(c[1], c[1], "release")
		f.check()
		f.offered(c[2])
		if c[2] == "" {
			if err := f.a.Run(rel); err == nil {
				t.Errorf("%s installed over %s", c[1], c[0])
			}
			if b, _ := os.ReadFile(f.c.cfg.StatePath); strings.Contains(string(b), `"highest": "1.2.0`) {
				t.Errorf("%s counts as seen for %s", c[1], c[0])
			}
		}
	}
}

func TestOtherAddressesAreRefused(t *testing.T) {
	for _, part := range []string{"manifest.json", ".minisig", ".tar.gz"} {
		f := newFlow(t, "1.0.0")
		rel := f.add("1.2.0", "1.2.0", "release")
		other := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { t.Errorf("%s: asked another host", part) }))
		defer other.Close()
		for i := range rel.Assets {
			if strings.HasSuffix(rel.Assets[i].Name, part) {
				rel.Assets[i].URL = other.URL + "/x"
			}
		}
		if err := f.a.Run(rel); err == nil || !strings.Contains(err.Error(), "allowed") {
			t.Errorf("%s: %v", part, err)
		}
		f.r.untouched()
	}
	github := []string{"https://github.com/"}
	for url, want := range map[string]bool{
		"https://github.com/a/b/releases/download/v1/x": true,
		"https://github.com/new-name/b/x":               true,
		"http://github.com/a/b":                         false,
		"https://github.com.evil.example/a":             false,
		"https://github.com@evil.example/a":             false,
		"https://evil.example/https://github.com/":      false,
		"https://api.github.com/a":                      false,
		"file:///etc/passwd":                            false,
		"":                                              false,
	} {
		if allowed(github, url) != want {
			t.Errorf("%s: allowed = %v", url, !want)
		}
	}
	if allowed(nil, "https://github.com/a") {
		t.Error("no prefixes: allowed")
	}
}

// No answer for the manifest is a failed check, not a verdict.
func TestSignatureNotReachable(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.add("1.2.0", "1.2.0", "release")
	f.fail = ".minisig"
	if err := f.check(); err == nil {
		t.Fatal("no error")
	}
	f.offered("")
	if s := f.c.Status(); s.LastError == "" || s.NextCheck.Sub(f.now) != time.Hour {
		t.Fatalf("%+v", s)
	}
	f.fail = ""
	f.check()
	f.offered("1.2.0")
	f.fail = "manifest.json" // later trouble does not take the offer away
	f.check()
	f.offered("1.2.0")
}

func TestApplierWithoutACheckerRefuses(t *testing.T) {
	f := newFlow(t, "1.0.0")
	rel := f.add("1.2.0", "1.2.0", "release")
	f.a.cfg.Vet = nil
	if err := f.a.Run(rel); !errors.Is(err, ErrNotSigned) {
		t.Fatalf("%v", err)
	}
	f.r.untouched()
}

// The switch changes which release is the newest: look at that one soon, not tomorrow.
func TestSwitchAsksForTheOtherRelease(t *testing.T) {
	f := newFlow(t, "1.0.0")
	pre := false
	f.c.cfg.IncludePrerelease = func() bool { return pre }
	f.add("1.1.0", "1.1.0", "release")
	f.add("1.2.0-beta.1", "1.2.0-beta.1", "release")
	f.check()
	f.offered("1.1.0")
	pre = true
	f.offered("")
	if s := f.c.Status(); s.Refused != notChecked {
		t.Errorf("says %q", s.Refused)
	}
	if err := f.c.Check(context.Background(), false); err != nil {
		t.Fatal(err)
	}
	f.offered("1.2.0-beta.1")
	if err := f.c.Check(context.Background(), false); !errors.Is(err, ErrNotDue) {
		t.Fatalf("asks again: %v", err)
	}
}

// Reason is of the program that looked. A new program must look again: it may take the release.
func TestVerdictOfAnotherVersion(t *testing.T) {
	f := newFlow(t, "1.0.0")
	f.r.files["later/file"] = []byte("x")
	f.add("1.2.0", "1.2.0", "release")
	f.check()
	if s := f.c.Status(); !strings.Contains(s.Refused, "later/file") {
		t.Fatalf("says %q", s.Refused)
	}
	f.have = "1.1.0"
	f.start()
	f.offered("")
	if s := f.c.Status(); s.Refused != notChecked {
		t.Errorf("says %q", s.Refused)
	}
	delete(f.r.files, "later/file")
	f.list = nil
	rel := f.add("1.2.0", "1.2.0", "release")
	if err := f.c.Check(context.Background(), false); err != nil { // at once, not tomorrow
		t.Fatal(err)
	}
	f.offered("1.2.0")
	if err := f.a.Run(rel); err != nil {
		t.Error(err)
	}

	// also a good one, and one from a build that did not save its version
	f.have = "1.1.1"
	f.start()
	f.offered("")
	f.have = "1.1.0"
	f.start()
	f.offered("1.2.0")
	f.editState(func(m map[string]any) { delete(m["verdict"].(map[string]any), "installed") })
	f.offered("")
}
