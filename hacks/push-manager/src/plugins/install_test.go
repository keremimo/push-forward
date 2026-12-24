package plugins

import (
	"archive/tar"
	"archive/zip"
	"bytes"
	"compress/gzip"
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"push-manager/brand"
	"push-manager/pluginracks"
)

const (
	preset1   = `{"preset_style": "Bass", "settings": {"volume": 1}}`
	preset2   = `{"preset_style": "Pad", "settings": {"volume": 2}}`
	linuxFile = "Contents/x86_64-linux/a.so"
)

type fakeCheck func(bundle string) (pluginracks.Info, error)

func (f fakeCheck) Info(b string) (pluginracks.Info, error) { return f(b) }

func classes(ids ...string) (in pluginracks.Info) {
	for _, id := range ids {
		in.Classes = append(in.Classes, pluginracks.Class{UID: id})
	}
	return in
}

// zipped: name, content, ...
func zipped(t *testing.T, files ...string) []byte {
	t.Helper()
	var b bytes.Buffer
	z := zip.NewWriter(&b)
	for i := 0; i < len(files); i += 2 {
		w, err := z.Create(files[i])
		if err != nil {
			t.Fatal(err)
		}
		_, _ = w.Write([]byte(files[i+1]))
	}
	if err := z.Close(); err != nil {
		t.Fatal(err)
	}
	return b.Bytes()
}

type shop struct {
	*env
	srv    *httptest.Server
	files  map[string][]byte // path -> body
	checks []string
	hits   atomic.Int32
}

// newShop: real unpack, scan and convert. Fake server, plugin check and try.
func newShop(t *testing.T) *shop {
	e := newEnv(t)
	sh := &shop{env: e, files: map[string][]byte{}}
	sh.srv = httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		sh.hits.Add(1)
		if got := r.Header.Get("User-Agent"); got != brand.Slug {
			t.Errorf("user agent %q", got)
		}
		b, ok := sh.files[r.URL.Path]
		if !ok {
			http.NotFound(w, r)
			return
		}
		_, _ = w.Write(b)
	}))
	t.Cleanup(sh.srv.Close)
	real := asMe(t)
	e.Helper = helperFunc(func(d time.Duration, args ...string) ([]byte, error) {
		if args[0] == "try" {
			if _, err := os.Stat(args[1]); err != nil {
				t.Errorf("try: %v", err)
			}
			return []byte(`{"ok": 1, "bad": []}`), nil
		}
		return real.Run(d, args...)
	})
	e.HTTP = sh.srv.Client()
	e.Free = func(string) (uint64, error) { return minFree, nil }
	e.Check = fakeCheck(func(b string) (pluginracks.Info, error) {
		sh.checks = append(sh.checks, b)
		if _, err := os.Stat(filepath.Join(b, linuxFile)); err != nil {
			return pluginracks.Info{}, err
		}
		return classes(vital), nil
	})
	return sh
}

type helperFunc func(time.Duration, ...string) ([]byte, error)

func (f helperFunc) Run(d time.Duration, args ...string) ([]byte, error) { return f(d, args...) }

func (sh *shop) serve(path string, body []byte) (address, sum string, size int64) {
	sh.files[path] = body
	return sh.srv.URL + path, hashOf(body), int64(len(body))
}

// recipe: two bundles, one pack inside, one with its own address.
func (sh *shop) recipe() Recipe {
	r := Recipe{ID: "vital", Name: "Vital", Kind: "synth", Presets: []PresetSource{{Name: "Factory", From: "share/**"}, {Name: "muted.io", From: "**/*.vitalbank"}}}
	p := &r.Package
	p.Version, p.Bundles, p.ClassIDs = "1", []string{"lib/Vital.vst3", "lib/Vital FX.vst3"}, []string{vital}
	p.URL, p.SHA256, p.Size = sh.serve("/vital.zip", zipped(sh.t, "lib/Vital.vst3/"+linuxFile, "one", "lib/Vital FX.vst3/"+linuxFile, "fx",
		"share/Bass/One.vital", preset1, "bin/Vital", "not needed"))
	m := &r.Presets[1]
	m.URL, m.SHA256, m.Size = sh.serve("/muted.zip", zipped(sh.t, "m/a.vitalbank", string(zipped(sh.t, "Two.vital", preset2)), "m/README", "x"))
	return r
}

func (sh *shop) install(r Recipe) Result {
	sh.t.Helper()
	res, err := sh.Install(context.Background(), r, nil)
	sh.ok(err)
	return res
}

func (sh *shop) vst3(name string) string { return filepath.Join(sh.VST3Dir, name) }

// clean: no job leftovers.
func (sh *shop) clean() {
	sh.t.Helper()
	if got := tree(sh.t, filepath.Join(sh.Dir, "tmp")); len(got) != 0 {
		sh.t.Fatalf("tmp %q", got)
	}
}

// nothing: nothing placed, nothing in the state.
func (sh *shop) nothing() {
	sh.t.Helper()
	sh.clean()
	if got := append(tree(sh.t, sh.VST3Dir), tree(sh.t, filepath.Join(sh.Dir, "staged"))...); len(got) != 0 {
		sh.t.Fatalf("plugins %q", got)
	}
	if st := sh.state(); len(st.Plugins)+len(st.Packs) != 0 || st.Pending != nil {
		sh.t.Fatalf("state %+v", st)
	}
	sh.wantTree()
}

func (sh *shop) wantResult(got, want Result) {
	sh.t.Helper()
	if !reflect.DeepEqual(got, want) {
		sh.t.Fatalf("got  %+v\nwant %+v", got, want)
	}
}

func (sh *shop) wantFile(path, data string) {
	sh.t.Helper()
	if b, err := os.ReadFile(path); err != nil || string(b) != data {
		sh.t.Fatalf("%s: %q %v", path, b, err)
	}
}

func TestInstallNew(t *testing.T) {
	sh := newShop(t)
	var steps []string
	r := sh.recipe()
	res, err := sh.Install(context.Background(), r, func(step string, _, _ int64) { steps = append(steps, step) })
	sh.ok(err)
	sh.wantResult(res, Result{Plugins: []string{"Vital"}, Packs: []string{"Factory", "muted.io"}})
	sh.wantFile(sh.vst3("Vital.vst3/"+linuxFile), "one")
	sh.wantFile(sh.vst3("Vital FX.vst3/"+linuxFile), "fx")
	sh.wantTree("Vital", "Vital/Factory", "Vital/Factory/Bass - One.vstpreset", "Vital/muted.io", "Vital/muted.io/Pad - Two.vstpreset")
	sh.clean()
	st := sh.state()
	p := st.Plugins[0]
	if len(st.Plugins) != 1 || p.ID != "vital" || p.Version != "1" || p.Phase != "restart" || len(p.Bundles) != 2 {
		t.Fatalf("%+v", st.Plugins)
	}
	for path, want := range p.Bundles {
		if got, err := hashTree(path); err != nil || got != want {
			t.Errorf("%s: %s %v", path, got, err)
		}
	}
	for _, p := range st.Packs {
		if p.Source != "recipe" || p.ClassID != vital {
			t.Errorf("%+v", p)
		}
	}
	for _, b := range sh.checks {
		if !strings.HasPrefix(b, filepath.Join(sh.Dir, "tmp", "job-")) {
			t.Errorf("checked %s", b)
		}
	}
	// all of the bundle has its owner, folder last
	for _, end := range []string{"/Vital.vst3", "/Vital.vst3/Contents/x86_64-linux/a.so", "/vst3"} {
		if !slices.ContainsFunc(sh.chowned, func(c string) bool { return strings.HasSuffix(c, end) }) {
			t.Errorf("no owner: %s in %q", end, sh.chowned)
		}
	}
	if steps[0] != "Downloading Vital" || !slices.Contains(steps, "Checking Vital") {
		t.Errorf("steps %q", steps)
	}

	// again: no download
	hits := sh.hits.Load()
	sh.wantResult(sh.install(r), Result{Notes: []string{"Vital is already installed."}})
	if sh.hits.Load() != hits {
		t.Error("downloaded again")
	}
	// one pack is gone: only that one
	_, err = sh.RemovePack("Vital", "Factory")
	sh.ok(err)
	checks := len(sh.checks)
	sh.wantResult(sh.install(r), Result{Packs: []string{"Factory"}})
	if len(sh.checks) != checks || len(sh.state().Plugins) != 1 {
		t.Error("plugin part ran")
	}
	// marked for removal: taken back
	st = sh.state()
	st.Plugins[0].Phase, st.Plugins[0].Was = "removing", "restart"
	sh.ok(sh.save(st))
	sh.install(r)
	if p := sh.state().Plugins[0]; p.Phase != "restart" {
		t.Errorf("phase %s", p.Phase)
	}
}

func TestWrongHash(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	r.Package.SHA256 = hashOf(nil)
	_, err := sh.Install(context.Background(), r, nil)
	wantErr(t, err, "Vital could not be downloaded: the file is not the one we tested")
	sh.nothing()

	r = sh.recipe()
	r.Presets[1].SHA256 = hashOf(nil)
	res := sh.install(r)
	if len(res.Plugins) != 1 || !slices.Equal(res.Packs, []string{"Factory"}) || len(res.Notes) != 1 ||
		!strings.HasPrefix(res.Notes[0], "The presets from muted.io could not be downloaded: the file is not") {
		t.Fatalf("%+v", res)
	}
	sh.clean()
	sh.wantFile(sh.vst3("Vital.vst3/"+linuxFile), "one")
}

func TestFetchRefuses(t *testing.T) {
	sh := newShop(t)
	for name, c := range map[string]struct {
		edit func(p *Package)
		want string
	}{
		"size":  {func(p *Package) { p.Size-- }, "the file changed"},
		"404":   {func(p *Package) { p.URL += "x" }, "404"},
		"plain": {func(p *Package) { p.URL = strings.Replace(p.URL, "https", "http", 1) }, "not https"},
	} {
		r := sh.recipe()
		c.edit(&r.Package)
		_, err := sh.Install(context.Background(), r, nil)
		if err == nil || !strings.Contains(err.Error(), c.want) || strings.Contains(err.Error(), "127.0.0.1") {
			t.Errorf("%s: %v", name, err)
		}
		sh.nothing()
	}
}

func TestRedirectToHTTP(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	plain := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { t.Error("asked over http") }))
	defer plain.Close()
	hops := 0
	mux := http.NewServeMux()
	mux.HandleFunc("/http", func(w http.ResponseWriter, r *http.Request) { http.Redirect(w, r, plain.URL, http.StatusFound) })
	mux.HandleFunc("/hop", func(w http.ResponseWriter, r *http.Request) {
		if hops--; hops < 0 {
			_, _ = w.Write(sh.files["/vital.zip"])
			return
		}
		http.Redirect(w, r, "/hop", http.StatusFound)
	})
	srv := httptest.NewTLSServer(mux)
	defer srv.Close()
	sh.HTTP = srv.Client()
	r.Package.URL = srv.URL + "/http"
	_, err := sh.Install(context.Background(), r, nil)
	wantErr(t, err, "not https")
	sh.nothing()
	r.Package.URL, hops = srv.URL+"/hop", 6
	_, err = sh.Install(context.Background(), r, nil)
	wantErr(t, err, "too many redirects")
	sh.nothing()
	hops, r.Presets = 5, nil
	sh.install(r)
}

func TestStalledDownload(t *testing.T) {
	sh := newShop(t)
	was := stallTime
	defer func() { stallTime = was }()
	stallTime = 100 * time.Millisecond
	r := sh.recipe()
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, q *http.Request) {
		_, _ = w.Write([]byte("PK"))
		w.(http.Flusher).Flush()
		<-q.Context().Done()
	}))
	defer srv.Close()
	sh.HTTP, r.Package.URL = srv.Client(), srv.URL
	_, err := sh.Install(context.Background(), r, nil)
	wantErr(t, err, "no data came")
	sh.nothing()
}

func TestCheckFails(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	for want, check := range map[string]fakeCheck{
		"Vital does not work on Push: needs GLIBC_2.38": func(b string) (pluginracks.Info, error) {
			if strings.HasSuffix(b, "FX.vst3") { // second one: first is not placed either
				return pluginracks.Info{}, errors.New("needs GLIBC_2.38")
			}
			return classes(vital), nil
		},
		"The package of Vital holds another plugin.":    func(string) (pluginracks.Info, error) { return classes(surge), nil },
		"Vital does not work on Push: no plugin inside": func(string) (pluginracks.Info, error) { return classes(), nil },
	} {
		sh.Check = check
		_, err := sh.Install(context.Background(), r, nil)
		wantErr(t, err, want)
		sh.nothing()
	}
	r.Package.Bundles = append(r.Package.Bundles, "lib/No.vst3")
	sh.Check = fakeCheck(func(string) (pluginracks.Info, error) { return classes(vital), nil })
	_, err := sh.Install(context.Background(), r, nil)
	wantErr(t, err, "does not hold No.vst3")
	sh.nothing()
}

func TestTakeOver(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.put(sh.vst3("Vital.vst3/"+linuxFile), "by hand")
	staged := func(name string) string { return filepath.Join(sh.Dir, "staged", name) }
	res := sh.install(r)
	if len(res.Packs) != 2 || len(res.Notes) != 0 {
		t.Fatalf("%+v", res)
	}
	sh.wantFile(sh.vst3("Vital.vst3/"+linuxFile), "by hand")
	sh.wantFile(staged("Vital.vst3/"+linuxFile), "one")
	sh.wantFile(staged("Vital FX.vst3/"+linuxFile), "fx")
	p := sh.state().Plugins[0]
	if p.Phase != "staged" || len(p.Bundles) != 2 || p.Bundles[staged("Vital.vst3")] == "" {
		t.Fatalf("%+v", p)
	}
	sh.wantResult(sh.install(r), Result{Notes: []string{"Vital is already installed."}})
	// new version while the first one waits
	r.Package.Version = "2"
	sh.install(r)
	if st := sh.state(); len(st.Plugins) != 1 || st.Plugins[0].Version != "2" || st.Plugins[0].Phase != "staged" {
		t.Fatalf("%+v", st.Plugins)
	}
	sh.wantFile(staged("Vital.vst3/"+linuxFile), "one")
	sh.clean()
	sh.ok(sh.CleanUp())
	if len(sh.state().Plugins) != 1 {
		t.Error("CleanUp dropped it")
	}
}

func TestUpdateAndRepair(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.install(r)
	sh.put(sh.vst3("Vital.vst3/"+linuxFile), "changed")
	sh.install(r)
	p := sh.state().Plugins[0]
	// the old ones stay ours until the swap
	if p.Phase != "staged" || len(p.Bundles) != 4 {
		t.Fatalf("%+v", p)
	}
	sh.wantFile(sh.vst3("Vital.vst3/"+linuxFile), "changed")
	sh.wantFile(filepath.Join(sh.Dir, "staged", "Vital.vst3", linuxFile), "one")
}

// A plugin added by hand gets a recipe: one entry, not two.
func TestRecipeAfterAdd(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.put(sh.vst3("Vital.vst3/"+linuxFile), "mine")
	hash, err := hashTree(sh.vst3("Vital.vst3"))
	sh.ok(err)
	sh.ok(sh.save(State{Plugins: []Plugin{{ID: "user-vital", Name: "Vital", Phase: "ready",
		Bundles: map[string]string{sh.vst3("Vital.vst3"): hash}, Classes: map[string]string{vital: "Vital.vst3"}}}}))
	sh.install(r)
	st := sh.state()
	if len(st.Plugins) != 1 || st.Plugins[0].ID != "vital" || st.Plugins[0].Bundles[sh.vst3("Vital.vst3")] != hash || len(st.Plugins[0].Bundles) != 3 {
		t.Fatalf("%+v", st.Plugins)
	}
}

func TestPlaceFails(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	block := sh.stateFile() + ".tmp" // state cannot be saved
	sh.ok(os.MkdirAll(block, 0o755))
	_, err := sh.Install(context.Background(), r, nil)
	wantErr(t, err, "Vital could not be installed")
	sh.ok(os.Remove(block))
	sh.nothing()
	// one of two renames fails, first or second: order is random
	sh.Chown = func(r *os.Root, name string) error {
		if filepath.Base(r.Name()) == "Vital FX.vst3" && name == "." {
			return os.RemoveAll(r.Name())
		}
		return nil
	}
	for range 5 {
		_, err = sh.Install(context.Background(), r, nil)
		wantErr(t, err, "Vital could not be installed")
		sh.nothing()
	}
}

func TestCleanUpForgetsLost(t *testing.T) {
	sh := newShop(t)
	r := sh.recipe()
	sh.install(r)
	sh.ok(os.RemoveAll(sh.vst3("Vital FX.vst3")))
	sh.ok(sh.CleanUp())
	if st := sh.state(); len(st.Plugins) != 1 || len(st.Plugins[0].Bundles) != 1 {
		t.Fatalf("%+v", st.Plugins)
	}
	st := sh.state()
	st.Plugins = append(st.Plugins, Plugin{ID: "x", Phase: "staged", Bundles: map[string]string{"/no": ""}},
		Plugin{ID: "y", Phase: "ready", Bundles: map[string]string{"/no": ""}})
	sh.ok(sh.save(st))
	sh.ok(os.RemoveAll(sh.vst3("Vital.vst3")))
	sh.ok(sh.CleanUp())
	st = sh.state()
	if len(st.Plugins) != 2 || st.Plugins[0].ID != "x" || len(st.Packs) != 2 {
		t.Fatalf("%+v", st)
	}
}

func TestNoRoom(t *testing.T) {
	sh := newShop(t)
	sh.Free = func(string) (uint64, error) { return minFree - 1, nil }
	_, err := sh.Install(context.Background(), sh.recipe(), nil)
	wantErr(t, err, "3 GB are needed")
	sh.nothing()
}

func TestCancel(t *testing.T) {
	steps := []string{"Downloading Vital", "Unpacking Vital", "Checking Vital", "Installing Vital", "Adding presets from Factory",
		"Downloading presets from muted.io", "Adding presets from muted.io"}
	for _, at := range steps {
		sh := newShop(t)
		ctx, cancel := context.WithCancel(context.Background())
		_, err := sh.Install(ctx, sh.recipe(), func(step string, _, _ int64) {
			if step == at {
				cancel()
			}
		})
		if !errors.Is(err, context.Canceled) || !strings.HasPrefix(err.Error(), "The job was stopped") {
			t.Fatalf("%s: %v", at, err)
		}
		sh.nothing()
	}
	// in the middle of a download that hangs
	sh := newShop(t)
	r := sh.recipe()
	ctx, cancel := context.WithCancel(context.Background())
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, q *http.Request) {
		_, _ = w.Write([]byte("PK"))
		w.(http.Flusher).Flush()
		cancel()
		<-q.Context().Done()
	}))
	defer srv.Close()
	sh.HTTP, r.Package.URL = srv.Client(), srv.URL
	_, err := sh.Install(ctx, r, nil)
	wantErr(t, err, "The job was stopped")
	sh.nothing()
}

func TestProgressIsRare(t *testing.T) {
	sh := newShop(t)
	body := bytes.Repeat([]byte("x"), 8<<20)
	address, sum, size := sh.serve("/big", body)
	var calls []int64
	start := time.Now()
	file := filepath.Join(t.TempDir(), "f")
	sh.ok(sh.fetch(context.Background(), address, sum, size, file, func(done, total int64) {
		if total != size {
			t.Errorf("total %d", total)
		}
		calls = append(calls, done)
	}))
	if limit := int(time.Since(start)/reportEvery) + 1; len(calls) > limit {
		t.Errorf("%d calls, at most %d", len(calls), limit)
	}
}

// ---- AddFiles ----

// upload makes an upload folder. path, content, ...
func (sh *shop) upload(files ...string) string {
	sh.t.Helper()
	dir, err := os.MkdirTemp(filepath.Join(sh.Dir, "tmp"), "up")
	sh.ok(err)
	for i := 0; i < len(files); i += 2 {
		sh.put(filepath.Join(dir, files[i]), files[i+1])
	}
	return dir
}

func (sh *shop) addFiles(files ...string) Result {
	sh.t.Helper()
	res, err := sh.AddFiles(context.Background(), sh.upload(files...), nil)
	sh.ok(err)
	sh.clean()
	return res
}

func notes(n ...string) Result { return Result{Notes: n} }

func TestAddPackForMissingPlugin(t *testing.T) {
	sh := newShop(t)
	sh.wantResult(sh.addFiles("One.vital", preset1), notes("These presets need Vital, which is not installed."))
	sh.nothing()
}

func TestAddUnknown(t *testing.T) {
	sh := newShop(t)
	want := notes("No plugin or known preset in this file.")
	sh.wantResult(sh.addFiles("a.txt", "hello"), want)
	sh.wantResult(sh.addFiles("a.zip", string(zipped(t, "b.txt", "x", "c.txt", "y"))), want)
	sh.wantResult(sh.addFiles(), want)
	res := sh.addFiles("a.zip", "PK\x03\x04 broken")
	if len(res.Notes) != 1 || !strings.HasPrefix(res.Notes[0], "a.zip could not be unpacked: ") {
		t.Fatalf("%q", res.Notes)
	}
	sh.nothing()
}

func TestAddWindows(t *testing.T) {
	sh := newShop(t)
	windows, mac := "This is a Windows plugin. Push needs the Linux version.", "This is a Mac plugin. Push needs the Linux version."
	sh.wantResult(sh.addFiles("Foo.vst3", "MZ"), notes(windows))
	sh.wantResult(sh.addFiles("Foo.vst3/Contents/x86_64-win/Foo.vst3", "MZ"), notes(windows))
	sh.wantResult(sh.addFiles("f.zip", string(zipped(t, "Foo.vst3/Contents/MacOS/Foo", "x", "r.txt", "x"))), notes(mac, "1 file was not recognised."))
	sh.nothing()
}

func targz(t *testing.T, files ...string) string {
	t.Helper()
	var b bytes.Buffer
	z := gzip.NewWriter(&b)
	w := tar.NewWriter(z)
	for i := 0; i < len(files); i += 2 {
		if err := w.WriteHeader(&tar.Header{Name: files[i], Mode: 0o644, Size: int64(len(files[i+1]))}); err != nil {
			t.Fatal(err)
		}
		_, _ = w.Write([]byte(files[i+1]))
	}
	if err := errors.Join(w.Close(), z.Close()); err != nil {
		t.Fatal(err)
	}
	return b.String()
}

func TestAddPluginWithPresets(t *testing.T) {
	sh := newShop(t)
	pack := targz(t, "My Synth.vst3/"+linuxFile, "so", "One.vital", preset1, "a.txt", "", "b.txt", "", ".DS_Store", "x")
	sh.wantResult(sh.addFiles("Pack 1.5.tar.gz", pack), Result{
		Plugins: []string{"My Synth"}, Packs: []string{"Pack 1.5"},
		Notes: []string{"My Synth: 1 preset added.", "2 files were not recognised."},
	})
	sh.wantFile(sh.vst3("My Synth.vst3/"+linuxFile), "so")
	sh.wantTree("My Synth", "My Synth/Pack 1.5", "My Synth/Pack 1.5/Bass - One.vstpreset")
	st := sh.state()
	if p := st.Plugins[0]; p.ID != "user-my-synth" || p.Version != "" || p.Phase != "restart" || st.Packs[0].Source != "user" {
		t.Fatalf("%+v", st)
	}
	// again, with one more preset, as a folder
	sh.wantResult(sh.addFiles("Up/my synth.vst3/"+linuxFile, "new", "Up/One.vital", preset1, "Up/Two.vital", preset2, "Up/bad.vital", "x"), Result{
		Packs: []string{"Up"},
		Notes: []string{"my synth is already installed. Nothing changed.", "My Synth: 1 preset added.",
			"My Synth: 1 preset was in your library already.", "1 preset from Up could not be used."},
	})
	sh.wantFile(sh.vst3("My Synth.vst3/"+linuxFile), "so")
}

func TestAddCheckFails(t *testing.T) {
	sh := newShop(t)
	sh.Check = fakeCheck(func(string) (pluginracks.Info, error) { return pluginracks.Info{}, errors.New("timeout after 20s") })
	sh.wantResult(sh.addFiles("A.vst3/"+linuxFile, "so"), notes("A does not work on Push: timeout after 20s"))
	sh.nothing()
}

// Packs for a plugin the user copied by hand, also in a subfolder.
func TestAddToHandCopied(t *testing.T) {
	sh := newShop(t)
	sh.put(sh.vst3("Ours.vst3/livedevice.json"), "{}")
	sh.put(sh.vst3("Ours.vst3/"+linuxFile), "x")
	bundle := sh.vst3("yabridge/Vee.vst3")
	sh.put(filepath.Join(bundle, linuxFile), "x")
	bank := string(zipped(t, "One.vital", preset1))
	inner := string(zipped(t, "in/deep.zip", string(zipped(t, "x.txt", "x")), "Two.vital", preset2))
	sh.wantResult(sh.addFiles("Bank.vitalbank", bank, "Stuff/inner.zip", inner), Result{
		Packs: []string{"inner", "Bank"}, Notes: []string{"Vee: 1 preset added.", "1 file was not recognised."}})
	if !slices.Equal(sh.checks, []string{bundle}) {
		t.Errorf("checks %q", sh.checks)
	}
	// it changed: asked again
	later := time.Now().Add(time.Hour)
	sh.ok(os.Chtimes(bundle, later, later))
	sh.wantResult(sh.addFiles("One.vital", preset1), Result{Packs: []string{"One"}, Notes: []string{"Vee: 1 preset was in your library already."}})
	if len(sh.checks) != 2 {
		t.Errorf("checks %q", sh.checks)
	}
	res := sh.addFiles("A.vital", strings.Replace(preset1, "1", "7", 1), "B.vital", strings.Replace(preset1, "1", "8", 1))
	sh.wantResult(res, Result{Packs: []string{"My presets"}, Notes: []string{"Vee: 2 presets added."}})
}

func TestAddCancel(t *testing.T) {
	for _, at := range []string{"Unpacking p.zip", "Looking at p", "Checking A", "Installing A", "Adding presets from p", "Looking at Bank"} {
		sh := newShop(t)
		ctx, cancel := context.WithCancel(context.Background())
		dir := sh.upload("p.zip", string(zipped(t, "A.vst3/"+linuxFile, "so", "One.vital", preset1)), "Bank.vitalbank", string(zipped(t, "Two.vital", preset2)))
		_, err := sh.AddFiles(ctx, dir, func(step string, _, _ int64) {
			if step == at {
				cancel()
			}
		})
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("%s: %v", at, err)
		}
		sh.nothing()
	}
}

func TestAddOutside(t *testing.T) {
	sh := newShop(t)
	for _, dir := range []string{sh.Library, filepath.Join(sh.Dir, "tmp"), sh.Dir + "/tmp/../x", ""} {
		_, err := sh.AddFiles(context.Background(), dir, nil)
		wantErr(t, err, "not in the work folder")
		if _, err := os.Stat(sh.Library); err != nil {
			t.Fatal(err)
		}
	}
	// a link in the upload is not followed
	secret := sh.put(filepath.Join(t.TempDir(), "One.vital"), preset1)
	dir := sh.upload()
	sh.ok(os.Symlink(secret, filepath.Join(dir, "One.vital")))
	sh.ok(os.Symlink(filepath.Dir(secret), filepath.Join(dir, "folder")))
	res, err := sh.AddFiles(context.Background(), dir, nil)
	sh.ok(err)
	sh.wantResult(res, notes("No plugin or known preset in this file."))
}

func TestUserID(t *testing.T) {
	st := State{Plugins: []Plugin{{ID: "user-a-b"}}}
	for name, want := range map[string]string{"A+B": "user-a-b-2", "Örnek 2": "user--rnek-2"} {
		if got := st.userID(name); got != want {
			t.Errorf("%s: %s", name, got)
		}
	}
}

func TestRecipesValid(t *testing.T) {
	https := func(s string) bool {
		u, err := url.Parse(s)
		return err == nil && u.Scheme == "https" && u.Host != ""
	}
	seen := map[string]bool{}
	for _, r := range Recipes() {
		p := r.Package
		if r.ID == "" || strings.HasPrefix(r.ID, "user-") || seen[r.ID] || r.Kind != "synth" && r.Kind != "effect" || !https(r.Homepage) {
			t.Errorf("%+v", r)
		}
		seen[r.ID] = true
		if !https(p.URL) || !hexDigest.MatchString(p.SHA256) || p.Size <= 0 || p.Version == "" || len(p.Bundles) == 0 || len(p.ClassIDs) == 0 {
			t.Errorf("%s: %+v", r.ID, p)
		}
		for _, b := range p.Bundles {
			if !isBundle(b) || !filepath.IsLocal(b) || regexp.MustCompile(`[*?]`).MatchString(b) {
				t.Errorf("%s: bundle %q", r.ID, b)
			}
		}
		if p.System != "" && !r.IsWindows() {
			t.Errorf("%s: system %q", r.ID, p.System)
		}
		// presets go to that folder. A Windows plugin has the name that its installer gives it
		if r.Name != cleanName(r.Name) || !r.IsWindows() && bundleName(p.Bundles[0]) != r.Name {
			t.Errorf("name %q", r.Name)
		}
		for _, id := range p.ClassIDs {
			if !hexClassID.MatchString(id) {
				t.Errorf("%s: class %q", r.ID, id)
			}
		}
		names := map[string]bool{}
		for _, s := range r.Presets {
			if s.Name == "" || s.From == "" || names[s.Name] {
				t.Errorf("%s: %+v", r.ID, s)
			}
			names[s.Name] = true
			if s.URL == "" && s.SHA256 == "" && s.Size == 0 {
				continue
			}
			if !https(s.URL) || !hexDigest.MatchString(s.SHA256) || s.Size <= 0 {
				t.Errorf("%s: %+v", r.ID, s)
			}
		}
	}
	if len(seen) != 3 {
		t.Errorf("%d recipes", len(seen))
	}
}
