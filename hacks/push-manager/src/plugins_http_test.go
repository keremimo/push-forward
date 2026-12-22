package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"push-manager/pluginracks"
	"push-manager/plugins"
)

const vitalClass = "56535456697461766974616C00000000"

// fakePush: a Store in temp folders, fake helper, fake Live.
type fakePush struct {
	t         *testing.T
	s         *plugins.Store
	racks     *fakeRuns
	mu        sync.Mutex
	block     chan struct{} // unpack waits for it
	entered   chan struct{}
	scan      string
	busy      bool
	startErr  string
	restarts  []bool // scan of each
	dbTime    time.Time
	list      []pluginracks.Plugin
	lists     int
	scanned   string   // folder of the last scan
	scanFiles []string // what was in it
}

type helperFn func(args []string) string

func (f helperFn) Run(_ time.Duration, args ...string) ([]byte, error) { return []byte(f(args)), nil }

type checkFn func(string) (pluginracks.Info, error)

func (f checkFn) Info(b string) (pluginracks.Info, error) { return f(b) }

func (f *fakePush) put(path, data string) string {
	f.t.Helper()
	if err := errors.Join(os.MkdirAll(filepath.Dir(path), 0o755), os.WriteFile(path, []byte(data), 0o644)); err != nil {
		f.t.Fatal(err)
	}
	return path
}

func usePlugins(t *testing.T) *fakePush {
	t.Helper()
	top := t.TempDir()
	f := &fakePush{t: t, scan: "on", racks: useFakeRacks(t), entered: make(chan struct{}, 9), dbTime: time.Unix(5, 0)}
	lib := filepath.Join(top, "User Library")
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "pkg") }))
	t.Cleanup(srv.Close)
	f.s = &plugins.Store{
		Dir: filepath.Join(top, "plugins"), VST3Dir: filepath.Join(top, "vst3"), Library: lib, PresetRoot: filepath.Join(lib, "Plugin Presets"),
		HTTP: srv.Client(), Free: func(string) (uint64, error) { return 4 << 30, nil },
		Chown: func(*os.Root, string) error { return nil },
		Check: checkFn(func(string) (pluginracks.Info, error) {
			return pluginracks.Info{Classes: []pluginracks.Class{{UID: vitalClass}}}, nil
		}),
		Helper: helperFn(func(args []string) string {
			switch args[0] {
			case "unpack":
				f.entered <- struct{}{}
				if f.block != nil {
					<-f.block
				}
				f.put(filepath.Join(args[2], "lib/Vital.vst3/Contents/x86_64-linux/a.so"), "one")
				return `{"files": 1, "bytes": 3}`
			case "scan":
				f.mu.Lock()
				defer f.mu.Unlock()
				f.scanned = args[1]
				filepath.WalkDir(args[1], func(p string, d os.DirEntry, err error) error {
					if err == nil && !d.IsDir() {
						rel, _ := filepath.Rel(args[1], p)
						f.scanFiles = append(f.scanFiles, rel)
					}
					return nil
				})
				return `{"bundles": [], "presets": 0, "unknown": 0}`
			}
			t.Errorf("helper %q", args)
			return `{}`
		}),
	}
	for _, d := range []string{lib, f.s.VST3Dir} {
		if err := os.MkdirAll(d, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	sum := sha256.Sum256([]byte("pkg"))
	recipe := plugins.Recipe{ID: "vital", Name: "Vital", Kind: "synth", Homepage: "https://vital.audio", Package: plugins.Package{
		URL: srv.URL + "/v.zip", Version: "1", SHA256: hex.EncodeToString(sum[:]), Size: 3, Bundles: []string{"lib/Vital.vst3"}, ClassIDs: []string{vitalClass}}}

	oe, or := pluginsStartErr, pluginsRecoverFn
	pluginsRecoverFn = func() {}
	pluginsStartErr = func() string { f.mu.Lock(); defer f.mu.Unlock(); return f.startErr }
	o1, o2, o3, o4, o5, o6, o7, ro := pushDisplayDir, pluginsRecipes, pluginsRestartFn, pluginsBusyFn, pluginsScanFn, pluginsDBTimeFn, pluginsListFn, config.Settings.ReadOnly
	pushDisplayDir = filepath.Join(top, "push-display")
	pluginsRecipes = func() []plugins.Recipe { return []plugins.Recipe{recipe} }
	pluginsRestartFn = func(scan bool, work func() error) error {
		f.mu.Lock()
		f.restarts, f.busy = append(f.restarts, scan), true
		f.mu.Unlock()
		go func() {
			_ = work()
			f.mu.Lock()
			f.busy = false
			f.mu.Unlock()
		}()
		return nil
	}
	pluginsBusyFn = func() bool { f.mu.Lock(); defer f.mu.Unlock(); return f.busy }
	pluginsScanFn = func() string { f.mu.Lock(); defer f.mu.Unlock(); return f.scan }
	pluginsDBTimeFn = func() time.Time { f.mu.Lock(); defer f.mu.Unlock(); return f.dbTime }
	pluginsListFn = func() ([]pluginracks.Plugin, error) {
		f.mu.Lock()
		defer f.mu.Unlock()
		f.lists++
		return f.list, nil
	}
	config.Settings.ReadOnly = false
	reset := func() {
		st := &pluginsState
		st.Lock()
		st.store, st.err, st.ready, st.held, st.job, st.seen, st.looking = nil, nil, false, false, pluginJob{}, time.Time{}, false
		st.Unlock()
	}
	reset()
	t.Cleanup(func() {
		f.waitJob()
		until(t, "racks", func() bool {
			pluginracksState.Lock()
			defer pluginracksState.Unlock()
			return !pluginracksState.running
		})
		until(t, "database", func() bool { pluginsState.Lock(); defer pluginsState.Unlock(); return !pluginsState.looking })
		until(t, "restart", func() bool { return !pluginsBusyFn() })
		until(t, "tidy", func() bool { pluginsState.Lock(); defer pluginsState.Unlock(); return !pluginsState.held })
		reset()
		pluginsStartErr, pluginsRecoverFn = oe, or
		pushDisplayDir, pluginsRecipes, pluginsRestartFn, pluginsBusyFn, pluginsScanFn, pluginsDBTimeFn, pluginsListFn, config.Settings.ReadOnly = o1, o2, o3, o4, o5, o6, o7, ro
	})
	beginPlugins(f.s, nil)
	return f
}

type pluginsAnswer struct {
	Rows          []plugins.Row
	Job           pluginJob
	Scan          string
	RestartNeeded bool `json:"restart_needed"`
	Restarting    bool
	Error         string
}

func (f *fakePush) get() (a pluginsAnswer) {
	f.t.Helper()
	rec := httptest.NewRecorder()
	handlePlugins(rec, httptest.NewRequest(http.MethodGet, "/", nil))
	if err := json.Unmarshal(rec.Body.Bytes(), &a); rec.Code != 200 || err != nil {
		f.t.Fatalf("GET: %d %v %s", rec.Code, err, rec.Body)
	}
	return a
}

func until(t *testing.T, what string, ok func() bool) {
	t.Helper()
	for range 600 {
		if ok() {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatalf("not in time: %s", what)
}

func (f *fakePush) waitJob() pluginJob {
	f.t.Helper()
	var j pluginJob
	until(f.t, "job", func() bool {
		pluginsState.Lock()
		defer pluginsState.Unlock()
		j = pluginsState.job
		return !j.Running
	})
	return j
}

func (f *fakePush) post(h http.HandlerFunc, body string, code int) map[string]any {
	f.t.Helper()
	rec := post(h, body)
	var a map[string]any
	if err := json.Unmarshal(rec.Body.Bytes(), &a); rec.Code != code || err != nil {
		f.t.Fatalf("want %d: %d %v %s", code, rec.Code, err, rec.Body)
	}
	return a
}

func (f *fakePush) install() pluginJob {
	f.t.Helper()
	f.post(handlePluginsInstall, `{"id":"vital"}`, 200)
	return f.waitJob()
}

func (f *fakePush) restart() {
	f.t.Helper()
	f.post(handlePluginsRestart, ``, 200)
	until(f.t, "restart", func() bool { return !pluginsBusyFn() })
	until(f.t, "tidy", func() bool { pluginsState.Lock(); defer pluginsState.Unlock(); return !pluginsState.held })
}

func (f *fakePush) vst3(name string) string { return filepath.Join(f.s.VST3Dir, name) }

func there(path string) bool { _, err := os.Lstat(path); return err == nil }

func TestPluginsInstallRestartRemove(t *testing.T) {
	f := usePlugins(t)
	a := f.get()
	if len(a.Rows) != 1 || a.Rows[0].Installed || a.Job.Notes == nil || a.Scan != "on" || a.RestartNeeded || a.Error != "" {
		t.Fatalf("%+v", a)
	}
	if j := f.install(); j.Error != "" || j.What != "install" || j.ID != "vital" {
		t.Fatalf("%+v", j)
	}
	if a = f.get(); !a.RestartNeeded || a.Rows[0].Phase != "restart" || !a.Rows[0].Installed || !a.Rows[0].Managed {
		t.Fatalf("%+v", a)
	}
	f.mu.Lock()
	f.scan = "off"
	f.mu.Unlock()
	f.restart()
	if a = f.get(); a.RestartNeeded || a.Rows[0].Phase != "ready" {
		t.Fatalf("%+v", a)
	}
	f.post(handlePluginsRemove, `{"id":"vital"}`, 200)
	if a = f.get(); !a.RestartNeeded || a.Rows[0].Phase != "removing" {
		t.Fatalf("%+v", a)
	}
	f.restart()
	if a = f.get(); a.RestartNeeded || a.Rows[0].Managed || there(f.vst3("Vital.vst3")) {
		t.Fatalf("%+v", a)
	}
	// scan goes on with a plugin of ours, not for one that leaves
	if want := []bool{true, false}; !slices.Equal(f.restarts, want) {
		t.Errorf("restarts %v", f.restarts)
	}
	until(t, "empty trash", func() bool { l, _ := os.ReadDir(filepath.Join(f.s.Dir, "tmp")); return len(l) == 0 })
	f.post(handlePluginsInstall, `{"id":"no"}`, 404)
	f.post(handlePluginsRemove, `{"id":"vital"}`, 404)
	f.post(handlePluginsPackRemove, `{"plugin":"Vital","pack":"No"}`, 404)
	f.post(handlePluginsInstall, `{`, 400)
	f.post(handlePluginsInstall, `{"id":"`+strings.Repeat("a", 5000)+`"}`, 400)
}

func TestBusy(t *testing.T) {
	f := usePlugins(t)
	f.block = make(chan struct{})
	f.post(handlePluginsInstall, `{"id":"vital"}`, 200)
	<-f.entered
	others := []struct {
		h    http.HandlerFunc
		body string
	}{{handlePluginsInstall, `{"id":"vital"}`}, {handlePluginsRemove, `{"id":"vital"}`}, {handlePluginsPackRemove, `{"plugin":"a","pack":"b"}`}, {handlePluginsRestart, ``}, {handlePluginsAdd, ``}}
	for _, o := range others {
		f.post(o.h, o.body, http.StatusConflict)
	}
	if a := f.get(); !a.Job.Running || a.Job.Step != "Unpacking Vital" || a.Job.Stopping {
		t.Errorf("%+v", a.Job)
	}
	f.post(handlePluginsCancel, ``, 200)
	if a := f.get(); !a.Job.Running || !a.Job.Stopping {
		t.Errorf("%+v", a.Job)
	}
	close(f.block)
	if j := f.waitJob(); j.Error != "The job was stopped." || j.Stopping {
		t.Errorf("%+v", j)
	}
	f.post(handlePluginsCancel, ``, http.StatusConflict)
	if len(f.restarts) != 0 || there(f.vst3("Vital.vst3")) {
		t.Error("restarted or installed")
	}
	f.mu.Lock()
	f.busy = true
	f.mu.Unlock()
	for _, o := range others {
		f.post(o.h, o.body, http.StatusConflict)
	}
	if !f.get().Restarting {
		t.Error("not restarting")
	}
	pluginsState.Lock()
	pluginsState.ready = false
	pluginsState.Unlock()
	f.mu.Lock()
	f.busy = false
	f.mu.Unlock()
	f.post(handlePluginsInstall, `{"id":"vital"}`, http.StatusConflict)
	f.get()
}

func TestRowsHandCopied(t *testing.T) {
	f := usePlugins(t)
	f.put(f.vst3("Vital.vst3/Contents/x86_64-linux/a.so"), "by hand")
	f.put(f.vst3("Mine.vst3/a"), "x")
	a := f.get()
	if len(a.Rows) != 2 || !a.Rows[0].Installed || a.Rows[0].Managed || a.Rows[0].Phase != "" || a.Rows[1].Name != "Mine" || a.Rows[1].Managed {
		t.Fatalf("%+v", a.Rows)
	}
	f.install()
	f.restart()
	a = f.get()
	if !a.Rows[0].Managed || a.Rows[0].Phase != "ready" || len(a.Job.Notes) == 0 || !strings.HasPrefix(a.Job.Notes[len(a.Job.Notes)-1], "Your own copy of Vital.vst3") {
		t.Fatalf("%+v", a)
	}
}

// Presets of the recipe that are not here: in the JSON, but not while a job
// runs, it may be getting them.
func TestMissingPresetsShown(t *testing.T) {
	f := usePlugins(t)
	f.install()
	raw := func() string {
		rec := httptest.NewRecorder()
		handlePlugins(rec, httptest.NewRequest(http.MethodGet, "/", nil))
		return strings.Join(strings.Fields(rec.Body.String()), "")
	}
	const none = `"missing":{"names":[],"size":0,"hosts":[],"removed":[]}`
	if got := raw(); !strings.Contains(got, none) {
		t.Errorf("none missing: %s", got)
	}
	r := pluginsRecipes()[0]
	r.Presets = []plugins.PresetSource{{Name: "Inside", From: "x/**"}}
	pluginsRecipes = func() []plugins.Recipe { return []plugins.Recipe{r} } // usePlugins puts the old one back
	if got := raw(); !strings.Contains(got, `"missing":{"names":["Inside"],"size":3,"hosts":["127.0.0.1"],"removed":[]}`) {
		t.Errorf("one missing: %s", got)
	}
	st := &pluginsState
	st.Lock()
	st.job.Running = true
	st.Unlock()
	got := raw()
	st.Lock()
	st.job.Running = false
	st.Unlock()
	if !strings.Contains(got, none) {
		t.Errorf("while a job runs: %s", got)
	}
}

func TestInstallTurnsOnSwitches(t *testing.T) {
	f := usePlugins(t)
	j := f.install() // no Push Display
	if len(j.Notes) != 2 || !strings.Contains(j.Notes[0], "Push Display is not installed") {
		t.Errorf("%q", j.Notes)
	}
	f.racks.wait(t)
	if !pluginracksEnabledNow() || !strings.Contains(j.Notes[1], "Racks and encoders") {
		t.Errorf("racks off, %q", j.Notes)
	}
	flag := filepath.Join(pushDisplayDir, "show-plugins")
	if err := os.MkdirAll(pushDisplayDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if j = f.install(); !there(flag) || !strings.Contains(strings.Join(j.Notes, " "), "next restart") {
		t.Errorf("%q", j.Notes)
	}
	if j = f.install(); len(j.Notes) != 1 { // "already installed"
		t.Errorf("%q", j.Notes)
	}
	if s, _ := f.racks.counts(); s != 1 {
		t.Errorf("%d syncs", s)
	}
	// failed: nothing goes on
	f = usePlugins(t)
	f.s.Check = checkFn(func(string) (pluginracks.Info, error) { return pluginracks.Info{}, errors.New("no") })
	if j = f.install(); j.Error == "" || pluginracksEnabledNow() {
		t.Errorf("%+v", j)
	}
}

func TestReadOnlyRefused(t *testing.T) {
	f := usePlugins(t)
	config.Settings.ReadOnly = true
	for _, h := range []http.HandlerFunc{handlePluginsInstall, handlePluginsAdd, handlePluginsCancel, handlePluginsRemove, handlePluginsPackRemove, handlePluginsRestart} {
		f.post(h, `{"id":"vital"}`, http.StatusForbidden)
		rec := httptest.NewRecorder()
		h(rec, httptest.NewRequest(http.MethodGet, "/", nil))
		if rec.Code != http.StatusMethodNotAllowed {
			t.Errorf("GET: %d", rec.Code)
		}
	}
	if f.get(); len(f.restarts) != 0 {
		t.Error("restarted")
	}
}

func TestPluginsPanicRecorded(t *testing.T) {
	f := usePlugins(t)
	f.s.Check = checkFn(func(string) (pluginracks.Info, error) { panic("boom") })
	if j := f.install(); !strings.Contains(j.Error, "boom") {
		t.Errorf("%+v", j)
	}
}

// Someone power-cycled the Push: Live's list tells.
func TestRestartSeenInDatabase(t *testing.T) {
	f := usePlugins(t)
	f.install()
	f.get()
	time.Sleep(30 * time.Millisecond)
	if f.lists != 0 {
		t.Fatal("asked with no change since the install")
	}
	move := func(sec int64, list ...pluginracks.Plugin) {
		f.mu.Lock()
		f.dbTime, f.list = time.Unix(sec, 0), list
		f.mu.Unlock()
	}
	asked := func(n int) func() bool {
		return func() bool { f.mu.Lock(); defer f.mu.Unlock(); return f.lists == n }
	}
	move(6)
	f.get()
	until(t, "first look", asked(1))
	time.Sleep(30 * time.Millisecond)
	if a := f.get(); a.Rows[0].Phase != "restart" {
		t.Fatalf("%+v", a.Rows)
	}
	move(7, pluginracks.Plugin{Path: f.vst3("Vital.vst3/Contents/x86_64-linux/a.so")})
	f.get()
	until(t, "ready", func() bool { return f.get().Rows[0].Phase == "ready" })
	move(8)
	f.get()
	time.Sleep(30 * time.Millisecond)
	if !asked(2)() {
		t.Errorf("%d looks", f.lists)
	}
}

func TestPluginsErrorsShown(t *testing.T) {
	f := usePlugins(t)
	state := filepath.Join(f.s.Dir, "state.json")
	f.put(state, `{"version": 1, "pending": {"plugin": "..", "name": "P", "folder": "x"}}`)
	if a := f.get(); !strings.Contains(a.Error, "was not finished") || len(a.Rows) != 1 {
		t.Errorf("%+v", a)
	}
	f.put(state, `{`)
	if a := f.get(); a.Error == "" || a.Rows == nil || len(a.Rows) != 0 {
		t.Errorf("%+v", a)
	}
	beginPlugins(nil, errors.New("no user ableton"))
	if a := f.get(); a.Error != "no user ableton" || a.Rows == nil {
		t.Errorf("%+v", a)
	}
	f.post(handlePluginsInstall, `{"id":"vital"}`, http.StatusServiceUnavailable)
}

// ---- add ----

// form: relativePath or "", file name, content, ...
func form(t *testing.T, parts ...string) (string, *bytes.Buffer) {
	var b bytes.Buffer
	m := multipart.NewWriter(&b)
	for i := 0; i < len(parts); i += 3 {
		if parts[i] != "" {
			_ = m.WriteField("relativePath", parts[i])
		}
		w, err := m.CreateFormFile("file", parts[i+1])
		if err != nil {
			t.Fatal(err)
		}
		_, _ = io.WriteString(w, parts[i+2])
	}
	m.Close()
	return m.FormDataContentType(), &b
}

func (f *fakePush) add(code int, ctype string, body io.Reader) {
	f.t.Helper()
	r := httptest.NewRequest(http.MethodPost, "/", body)
	r.Header.Set("Content-Type", ctype)
	rec := httptest.NewRecorder()
	handlePluginsAdd(rec, r)
	if rec.Code != code {
		f.t.Fatalf("want %d: %d %s", code, rec.Code, rec.Body)
	}
}

func (f *fakePush) noUpload() {
	f.t.Helper()
	if l, _ := os.ReadDir(filepath.Join(f.s.Dir, "tmp")); len(l) != 0 {
		f.t.Fatalf("tmp: %v", l)
	}
}

func TestAddUpload(t *testing.T) {
	f := usePlugins(t)
	ctype, body := form(t, "My Set/deep/a.vital", "a.vital", "A", "My Set/b.vital", "b.vital", "B", "", "c.txt", "C")
	f.add(200, ctype, body)
	if j := f.waitJob(); j.Error != "" || j.What != "add" || len(j.Notes) != 1 || !strings.HasPrefix(j.Notes[0], "No plugin or known preset") {
		t.Fatalf("%+v", j)
	}
	slices.Sort(f.scanFiles)
	if want := []string{"My Set/b.vital", "My Set/deep/a.vital", "c.txt"}; !reflect.DeepEqual(f.scanFiles, want) {
		t.Errorf("%q", f.scanFiles)
	}
	f.noUpload()
	if pluginracksEnabledNow() {
		t.Error("no plugin came, but racks went on")
	}
}

func TestAddRefusesPaths(t *testing.T) {
	f := usePlugins(t)
	for _, bad := range []string{"../a", "a/../../b", "/etc/a", "a//b", "a/./b", "a/", ".", "..", "a\\b", "a\x01b", "a\xffb",
		strings.Repeat("d/", 32) + "f", strings.Repeat("n", 256), strings.Repeat("p", 9000)} {
		ctype, body := form(t, "", "ok.txt", "x", bad, "f", "x")
		f.add(400, ctype, body)
		if j := f.waitJob(); j.Error == "" {
			t.Errorf("%q: no error in the job", bad)
		}
		f.noUpload()
	}
	for _, twice := range [][]string{{"a", "f", "1", "a", "f", "2"}, {"a", "f", "1", "a/b", "f", "2"}} {
		ctype, body := form(t, twice...)
		f.add(400, ctype, body)
		f.noUpload()
	}
	ctype, body := form(t)
	f.add(400, ctype, body)
	f.add(400, "text/plain", strings.NewReader("x"))
	f.noUpload()
	if f.scanned != "" {
		t.Error("a job ran")
	}
	ctype, body = form(t, strings.Repeat("d/", 31)+"f", "f", "x") // 32 parts are fine
	f.add(200, ctype, body)
	f.waitJob()
}

func TestAddLimits(t *testing.T) {
	if uploadBytes != 2<<30 || uploadFiles != 20000 {
		t.Errorf("%d %d", uploadBytes, uploadFiles)
	}
	defer func(b int64, n int) { uploadBytes, uploadFiles = b, n }(uploadBytes, uploadFiles)
	uploadBytes, uploadFiles = 10, 3
	f := usePlugins(t)
	ctype, body := form(t, "", "a", "12345", "", "b", "123456")
	f.add(http.StatusRequestEntityTooLarge, ctype, body)
	ctype, body = form(t, "", "a", "1", "", "b", "1", "", "c", "1", "", "d", "1")
	f.add(http.StatusRequestEntityTooLarge, ctype, body)
	f.noUpload()
	ctype, body = form(t, "", "a", "12345", "", "b", "12345", "", "c", "")
	f.add(200, ctype, body)
	f.waitJob()
	f.s.Free = func(string) (uint64, error) { return 1 << 30, nil }
	ctype, body = form(t, "", "a", "1")
	f.add(http.StatusInsufficientStorage, ctype, body)
	f.noUpload()
}

// A real server: upload is cut, stopped, or slow; a second one is refused.
func TestAddOverNetwork(t *testing.T) {
	f := usePlugins(t)
	srv := httptest.NewUnstartedServer(http.HandlerFunc(handlePluginsAdd))
	srv.Config.ReadTimeout, srv.Config.WriteTimeout = 300*time.Millisecond, 300*time.Millisecond // as core/httpx, but short
	srv.Start()
	defer srv.Close()
	send := func(body io.Reader, ctype string) chan int {
		ch := make(chan int, 1)
		go func() {
			res, err := http.Post(srv.URL, ctype, body)
			if err != nil {
				ch <- 0
				return
			}
			res.Body.Close()
			ch <- res.StatusCode
		}()
		return ch
	}
	running := func() bool { pluginsState.Lock(); defer pluginsState.Unlock(); return pluginsState.job.Running }
	ctype, whole := form(t, "", "a.txt", "slow")
	half := whole.Bytes()[:whole.Len()/2]

	pr, pw := io.Pipe() // slower than both timeouts
	got := send(pr, ctype)
	_, _ = pw.Write(half)
	until(t, "claim", running)
	c2, b2 := form(t, "", "b", "x")
	f.add(http.StatusConflict, c2, b2)
	time.Sleep(500 * time.Millisecond)
	_, _ = pw.Write(whole.Bytes()[len(half):])
	pw.Close()
	if code := <-got; code != 200 {
		t.Errorf("slow upload: %d, %+v", code, f.waitJob())
	}
	f.waitJob()

	pr, pw = io.Pipe()
	got = send(pr, ctype)
	_, _ = pw.Write(half)
	until(t, "claim", running)
	pw.CloseWithError(errors.New("cut"))
	<-got
	if j := f.waitJob(); j.Error == "" {
		t.Errorf("%+v", j)
	}
	f.noUpload()

	pr, pw = io.Pipe()
	got = send(pr, ctype)
	_, _ = pw.Write(half)
	until(t, "claim", running)
	f.post(handlePluginsCancel, ``, 200)
	if j := f.waitJob(); j.Error != "The job was stopped." {
		t.Errorf("%+v", j)
	}
	pw.Close()
	<-got
	f.noUpload()
}

func TestCrossOriginRefused(t *testing.T) {
	f := usePlugins(t)
	all := []http.HandlerFunc{handlePluginsInstall, handlePluginsAdd, handlePluginsCancel, handlePluginsRemove, handlePluginsPackRemove, handlePluginsRestart}
	send := func(h http.HandlerFunc, host, origin, site string) int {
		r := httptest.NewRequest(http.MethodPost, "http://"+host+"/", strings.NewReader(`{"id":"no"}`))
		if origin != "" {
			r.Header.Set("Origin", origin)
		}
		if site != "" {
			r.Header.Set("Sec-Fetch-Site", site)
		}
		rec := httptest.NewRecorder()
		h(rec, r)
		return rec.Code
	}
	for i, h := range all {
		for _, c := range [][3]string{{"push.local:7701", "https://evil.example", ""}, {"push.local:7701", "http://push.local:7702", ""},
			{"push.local:7701", "null", ""}, {"push.local:7701", "https://evil.example", "cross-site"}} {
			if code := send(h, c[0], c[1], c[2]); code != http.StatusForbidden {
				t.Errorf("%d %v: %d", i, c, code)
			}
		}
	}
	if len(f.restarts) != 0 || f.get().Job.What != "" {
		t.Error("something ran")
	}
	for _, c := range [][3]string{{"push.local:7701", "http://push.local:7701", ""}, {"192.168.1.9:7701", "http://192.168.1.9:7701", ""},
		{"push.local", "http://push.local", "same-origin"}, {"push.local:7701", "", ""}} {
		if code := send(handlePluginsInstall, c[0], c[1], c[2]); code != http.StatusNotFound { // got as far as the ID
			t.Errorf("%v: %d", c, code)
		}
	}
}

func TestVst3SwitchDuringJob(t *testing.T) {
	f := usePlugins(t)
	f.block = make(chan struct{})
	f.post(handlePluginsInstall, `{"id":"vital"}`, 200)
	<-f.entered
	if rec := post(handleVst3, `{"enabled":true}`); rec.Code != http.StatusConflict || !strings.Contains(rec.Body.String(), "plugin job") {
		t.Errorf("%d %s", rec.Code, rec.Body)
	}
	if _, err := switchVst3(true); !errors.Is(err, errPluginJob) { // Shadow UI
		t.Errorf("%v", err)
	}
	close(f.block)
	f.waitJob()
	if rec := post(handleVst3, `{"enabled":true}`); rec.Code == http.StatusConflict {
		t.Errorf("%d %s", rec.Code, rec.Body)
	}
}

// An update kills push-manager: not in a plugin job, and no job in an update.
func TestUpdateAndPluginJob(t *testing.T) {
	f := usePlugins(t)
	started := 0
	start := func() error { started++; return nil }
	f.block = make(chan struct{})
	f.post(handlePluginsInstall, `{"id":"vital"}`, 200)
	<-f.entered
	if err := guardUpdate(start); !errors.Is(err, errPluginJob) {
		t.Errorf("%v", err)
	}
	close(f.block)
	f.waitJob()
	f.mu.Lock()
	f.busy = true
	f.mu.Unlock()
	if err := guardUpdate(start); err == nil || err.Error() != "Live is restarting. Try again when it is done." {
		t.Errorf("%v", err)
	}
	f.mu.Lock()
	f.busy = false
	f.mu.Unlock()
	if started != 0 {
		t.Error("started")
	}
	if err := guardUpdate(start); err != nil || started != 1 {
		t.Errorf("%v, %d", err, started)
	}

	defer func(was func() bool) { updateRunningFn = was }(updateRunningFn)
	updateRunningFn = func() bool { return true }
	for _, h := range []http.HandlerFunc{handlePluginsInstall, handlePluginsAdd, handlePluginsRemove, handlePluginsRestart} {
		if a := f.post(h, `{"id":"vital"}`, http.StatusConflict); a["error"] != errUpdateRuns.Error() {
			t.Errorf("%v", a)
		}
	}
	if rec := post(handleVst3, `{"enabled":true}`); rec.Code != http.StatusConflict {
		t.Errorf("%d %s", rec.Code, rec.Body)
	}
	if len(f.restarts) != 0 {
		t.Error("restarted")
	}
}

func TestStartErrorShown(t *testing.T) {
	f := usePlugins(t)
	f.startErr = "Live could not be started again: x. Turn Push off and on."
	if a := f.get(); a.Error != f.startErr || len(a.Rows) != 1 {
		t.Errorf("%+v", a)
	}
	f.put(filepath.Join(f.s.Dir, "state.json"), `{`)
	if a := f.get(); !strings.HasPrefix(a.Error, f.startErr+" ") {
		t.Errorf("%+v", a)
	}
}

func TestReadOnlyKeepsState(t *testing.T) {
	f := usePlugins(t)
	f.install()
	config.Settings.ReadOnly = true
	f.mu.Lock()
	f.dbTime, f.list = time.Unix(9, 0), []pluginracks.Plugin{{Path: f.vst3("Vital.vst3")}}
	f.mu.Unlock()
	f.get()
	time.Sleep(50 * time.Millisecond)
	if a := f.get(); a.Rows[0].Phase != "restart" {
		t.Errorf("%+v", a.Rows)
	}
}

// Presets of a removed plugin and old bundles go when Live is back. Until
// then no job starts.
func TestTidyAfterRestart(t *testing.T) {
	f := usePlugins(t)
	f.install()
	f.post(handlePluginsRemove, `{"id":"vital"}`, 200)
	hold, live := make(chan struct{}), pluginsRestartFn
	pluginsRestartFn = func(scan bool, work func() error) error {
		return live(scan, func() error { err := work(); <-hold; return err })
	}
	f.post(handlePluginsRestart, ``, 200)
	until(t, "apply", func() bool { return !there(f.vst3("Vital.vst3")) })
	left := func() int { l, _ := os.ReadDir(filepath.Join(f.s.Dir, "tmp")); return len(l) }
	time.Sleep(30 * time.Millisecond)
	if left() == 0 {
		t.Error("deleted while Live is stopped")
	}
	close(hold)
	until(t, "tidy", func() bool { return left() == 0 })
	until(t, "free", func() bool { pluginsState.Lock(); defer pluginsState.Unlock(); return !pluginsState.held })
	f.install()
}

func TestUploadHasTotalLimit(t *testing.T) {
	if uploadTime != time.Hour {
		t.Errorf("%v", uploadTime)
	}
	defer func(d time.Duration) { uploadTime = d }(uploadTime)
	uploadTime = 300 * time.Millisecond
	f := usePlugins(t)
	srv := httptest.NewServer(http.HandlerFunc(handlePluginsAdd))
	defer srv.Close()
	ctype, whole := form(t, "", "a.txt", strings.Repeat("x", 4000))
	pr, pw := io.Pipe()
	code := make(chan int, 1)
	go func() {
		res, err := http.Post(srv.URL, ctype, pr)
		if err != nil {
			code <- 0
			return
		}
		res.Body.Close()
		code <- res.StatusCode
	}()
	go func() { // never stalls
		for _, b := range whole.Bytes() {
			if _, err := pw.Write([]byte{b}); err != nil {
				return
			}
			time.Sleep(5 * time.Millisecond)
		}
		pw.Close()
	}()
	until(t, "job", func() bool { pluginsState.Lock(); defer pluginsState.Unlock(); return pluginsState.job.What == "add" })
	if j := f.waitJob(); !strings.Contains(j.Error, "too long") {
		t.Errorf("%+v", j)
	}
	pr.CloseWithError(io.ErrClosedPipe)
	<-code
	f.noUpload()
}

// Live comes back before the slow part, and after its plugins are in place.
func TestStartOrder(t *testing.T) {
	f := usePlugins(t)
	f.put(f.vst3("Vital.vst3/a"), "by hand")
	f.install()
	if err := os.RemoveAll(f.vst3("Vital.vst3")); err != nil { // cut between two renames
		t.Fatal(err)
	}
	junk := f.put(filepath.Join(f.s.Dir, "tmp", "job-1", "a"), "x")
	ran := 0
	pluginsRecoverFn = func() {
		ran++
		if !there(f.vst3("Vital.vst3/Contents/x86_64-linux/a.so")) {
			t.Error("Live starts without its plugin")
		}
		if !there(junk) {
			t.Error("Live waits for the slow part")
		}
		f.post(handlePluginsInstall, `{"id":"vital"}`, http.StatusConflict)
	}
	beginPlugins(f.s, nil)
	if ran != 1 || there(junk) {
		t.Errorf("ran %d times, junk %v", ran, there(junk))
	}
	f.install()
	pluginsRecoverFn = func() { ran++ }
	beginPlugins(nil, errors.New("no user ableton"))
	if ran != 2 {
		t.Error("Live is not started without a Store")
	}
}
