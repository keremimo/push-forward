package main

import (
	"context"
	"encoding/json"
	"errors"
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

	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"

	"push-manager/rustpart"
)

// useSafeStart: a made-up push-display folder, and a push-catalog that runs sh.
func useSafeStart(t *testing.T, catalog string) (guardDir string) {
	t.Helper()
	top := t.TempDir()
	dir := filepath.Join(top, "push-display")
	guardDir = filepath.Join(dir, "guard")
	program := filepath.Join(top, "push-catalog")
	for name, data := range map[string]string{
		filepath.Join(dir, "start-guard"): "#!/bin/sh\necho x >>\"$GUARD_DIR/guard/$1\"\n",
		filepath.Join(dir, "guard-watch"): "#!/bin/sh\n",
		filepath.Join(dir, "known-os"):    "3.23\n",
		filepath.Join(guardDir, "os"):     "3.23\n",
		filepath.Join(guardDir, "last"):   "on\n",
		program:                           "#!/bin/sh\n" + catalog + "\n",
		filepath.Join(top, "push3"):       "H=$(sh " + dir + "/start-guard) || H=; export LD_PRELOAD=\"$H\" # push_hook\n",
	} {
		if err := errors.Join(os.MkdirAll(filepath.Dir(name), 0o755), os.WriteFile(name, []byte(data), 0o755)); err != nil {
			t.Fatal(err)
		}
	}
	old := safeStart
	safeStart = newSafeStart(dir)
	safeStart.Proc = t.TempDir() // no Push3
	safeStart.Catalog = program
	safeStart.Init = filepath.Join(top, "push3")
	t.Cleanup(func() { safeStart = old })
	return guardDir
}

// sendSafe goes the whole way: gate, mux, handler.
func sendSafe(t *testing.T, method, path string, header map[string]string) (code int, a map[string]any) {
	t.Helper()
	mux := http.NewServeMux()
	registerRoutes(mux)
	r := httptest.NewRequest(method, "http://push.local:7701"+path, nil)
	for k, v := range header {
		r.Header.Set(k, v)
	}
	rec := httptest.NewRecorder()
	webHandler(mux).ServeHTTP(rec, r)
	_ = json.Unmarshal(rec.Body.Bytes(), &a)
	return rec.Code, a
}

func TestSafeStartRoutes(t *testing.T) {
	usePlugins(t)
	dir := useSafeStart(t, "exit 0")
	is := func(what string, a map[string]any, screen, reason, next string) {
		t.Helper()
		if a["screen"] != screen || a["reason"] != reason || a["next"] != next || a["os"] != "3.23" {
			t.Errorf("%s: %v", what, a)
		}
	}
	code, a := sendSafe(t, "GET", "/api/safestart", nil)
	if plugins, ok := a["newest_plugins"].([]any); code != 200 || !ok || len(plugins) != 0 {
		t.Errorf("%d %v", code, a)
	}
	is("fine", a, "on", "", "on")

	code, a = sendSafe(t, "POST", "/api/safestart/prepare", nil)
	if code != 200 || a["ok"] != true || !there(filepath.Join(dir, "off")) {
		t.Fatalf("%d %v", code, a)
	}
	is("the answer has the new state", a["state"].(map[string]any), "on", "update", "off")
	_, a = sendSafe(t, "GET", "/api/safestart", nil)
	is("prepared", a, "on", "update", "off")

	code, a = sendSafe(t, "POST", "/api/safestart/on", nil)
	if code != 200 || a["ok"] != true || there(filepath.Join(dir, "off")) {
		t.Fatalf("%d %v", code, a)
	}
	is("on again", a["state"].(map[string]any), "on", "", "on")

	for _, c := range [][2]string{{"POST", "/api/safestart"}, {"GET", "/api/safestart/prepare"}, {"GET", "/api/safestart/on"}} {
		if code, _ := sendSafe(t, c[0], c[1], nil); code != http.StatusMethodNotAllowed || there(filepath.Join(dir, "off")) {
			t.Errorf("%v: %d", c, code)
		}
	}
	for _, p := range []string{"/api/safestart/prepare", "/api/safestart/on"} {
		code, a := sendSafe(t, "POST", p, map[string]string{"Origin": "https://evil.example"})
		if code != http.StatusForbidden || !strings.Contains(a["error"].(string), "another web site") || there(filepath.Join(dir, "off")) {
			t.Errorf("%s: %d %v", p, code, a)
		}
	}
}

func TestSafeStartErrors(t *testing.T) {
	usePlugins(t)
	dir := useSafeStart(t, `[ "$1" = -resume ] || { echo ">> stacks: could not be turned off"; exit 1; }`)
	code, a := sendSafe(t, "POST", "/api/safestart/prepare", nil)
	if code != http.StatusInternalServerError || a["ok"] != false || !strings.Contains(a["error"].(string), "stacks: could not be turned off") {
		t.Errorf("%d %v", code, a)
	}
	// old install
	if err := errors.Join(os.WriteFile(safeStart.Init, []byte("export LD_PRELOAD="+filepath.Dir(dir)+"/push_hook.so\n"), 0o755), os.RemoveAll(dir), os.Remove(filepath.Join(filepath.Dir(dir), "start-guard"))); err != nil {
		t.Fatal(err)
	}
	for _, p := range []string{"/api/safestart/prepare", "/api/safestart/on"} {
		if code, a := sendSafe(t, "POST", p, nil); code != http.StatusNotImplemented || a["error"] != "Run install.sh once from a computer." {
			t.Errorf("%s: %d %v", p, code, a)
		}
	}
	if code, a := sendSafe(t, "GET", "/api/safestart", nil); code != 200 || a["screen"] != "on" || a["reason"] != "" {
		t.Errorf("%d %v", code, a)
	}
}

func TestSafeStartNotNow(t *testing.T) {
	f := usePlugins(t)
	dir := useSafeStart(t, "exit 0")
	busy := func(what string) {
		t.Helper()
		for _, p := range []string{"/api/safestart/prepare", "/api/safestart/on"} {
			if code, a := sendSafe(t, "POST", p, nil); code != http.StatusConflict || a["error"] == "" {
				t.Errorf("%s, %s: %d %v", what, p, code, a)
			}
		}
		if code, _ := sendSafe(t, "GET", "/api/safestart", nil); code != 200 {
			t.Errorf("%s: GET %d", what, code)
		}
	}
	f.block = make(chan struct{})
	f.post(handlePluginsInstall, `{"id":"vital"}`, 200)
	<-f.entered
	busy("job")
	close(f.block)
	f.waitJob()

	set := func(b bool) { f.mu.Lock(); f.busy = b; f.mu.Unlock() }
	set(true)
	busy("restart")
	set(false)

	was := updateRunningFn
	updateRunningFn = func() bool { return true }
	busy("update")
	updateRunningFn = was
	if there(filepath.Join(dir, "off")) {
		t.Error("prepared")
	}

	// plugins cannot be installed on this system: no reason not to prepare
	pluginsState.Lock()
	pluginsState.err, pluginsState.ready = errors.New("no user"), false
	pluginsState.Unlock()
	if code, a := sendSafe(t, "POST", "/api/safestart/prepare", nil); code != 200 {
		t.Errorf("%d %v", code, a)
	}
}

// While hacks go off nothing of ours restarts Live or push-manager.
func TestNothingStartsDuringPrepare(t *testing.T) {
	f := usePlugins(t)
	gate := filepath.Join(t.TempDir(), "gate")
	useSafeStart(t, "touch '"+gate+"'; while [ -e '"+gate+"' ]; do sleep 0.05; done")
	done := make(chan int)
	go func() {
		code, _ := sendSafe(t, "POST", "/api/safestart/prepare", nil)
		done <- code
	}()
	until(t, "suspend", func() bool { return there(gate) })
	if code, _ := sendSafe(t, "POST", "/api/safestart/on", nil); code != http.StatusConflict {
		t.Errorf("on: %d", code)
	}
	f.post(handlePluginsRestart, ``, http.StatusConflict)
	f.post(handlePluginsInstall, `{"id":"vital"}`, http.StatusConflict)
	// it says what runs, and 409: no job, no fault
	if rec := post(handleVst3, `{"enabled":true}`); rec.Code != http.StatusConflict || !strings.Contains(rec.Body.String(), "Hacks are being turned") {
		t.Errorf("VST3 switch: %d %s", rec.Code, rec.Body)
	}
	if err := guardUpdate(func() error { return nil }); err == nil || !strings.Contains(err.Error(), "Hacks are being turned") {
		t.Errorf("update: %v", err)
	}
	os.Remove(gate)
	if code := <-done; code != 200 {
		t.Errorf("prepare: %d", code)
	}
}

// Live crashes after a Restart Live: these plugins are named.
func TestNewestPluginsAreKept(t *testing.T) {
	f := usePlugins(t)
	useSafeStart(t, "exit 0")
	newest := func() []string { return safeStart.State().NewestPlugins }
	f.install()
	if len(newest()) != 0 {
		t.Errorf("before the restart: %v", newest())
	}
	f.restart()
	if !slices.Equal(newest(), []string{"Vital"}) {
		t.Errorf("%v", newest())
	}
	f.restart() // nothing new in this one
	if len(newest()) != 0 {
		t.Errorf("still %v", newest())
	}
}

func TestRestartsAreNoted(t *testing.T) {
	dir := useSafeStart(t, "exit 0")
	if vst3.Planned == nil {
		t.Fatal("not wired")
	}
	if err := vst3.Planned(); err != nil || !there(filepath.Join(dir, "planned")) {
		t.Errorf("%v", err)
	}
}

type routeList map[string]http.HandlerFunc

func (l routeList) HandleFunc(p string, h func(http.ResponseWriter, *http.Request)) { l[p] = h }

// Prepared for an update: no screen, no MIDI, and every route still answers.
func TestQuietStart(t *testing.T) {
	f := usePlugins(t)
	useSafeStart(t, "exit 0")
	top := t.TempDir()
	o2, o3, o4, o5, o6, o7 := fileOps, hacksDir, uiTabsPath, liveBridgeAddr, remoteScriptsRoot, pluginFoldersFile
	quietStart.Store(true)
	fileOps, hacksDir, uiTabsPath = NewFileOps(nil, false), top, filepath.Join(top, "ui_tabs.json")
	liveBridgeAddr, remoteScriptsRoot, pluginFoldersFile = "127.0.0.1:1", top, filepath.Join(top, "folders.json")
	midiFiltMu.Lock()
	tried := midiFiltLastAttempt
	midiFiltMu.Unlock()
	t.Cleanup(func() {
		quietStart.Store(false)
		fileOps, hacksDir, uiTabsPath, liveBridgeAddr, remoteScriptsRoot, pluginFoldersFile = o2, o3, o4, o5, o6, o7
	})

	routes := routeList{}
	registerRoutes(routes)
	if len(routes) < 65 {
		t.Fatalf("only %d routes", len(routes))
	}
	if err := savePluginracksEnabled(true); err != nil {
		t.Fatal(err)
	}
	startScreen()
	startDevices()
	time.Sleep(300 * time.Millisecond)
	f.racks.mu.Lock()
	if f.racks.syncs != 0 || shm.OnConnect != nil {
		t.Error("started the screen or the racks")
	}
	f.racks.mu.Unlock()
	for path, h := range routes {
		for _, c := range [][2]string{{"GET", ""}, {"POST", "{}"}} {
			if path == "/api/input/usbhid" && c[0] == "POST" {
				continue // modprobe on this computer
			}
			r := httptest.NewRequest(c[0], path, strings.NewReader(c[1]))
			ctx, cancel := context.WithTimeout(r.Context(), 300*time.Millisecond) // streams
			h(httptest.NewRecorder(), r.WithContext(ctx))                         // a panic ends the test
			cancel()
		}
	}
	for path, body := range map[string]string{
		"/api/surface/open":    `{"id":"files"}`,
		"/api/surface/session": `{}`,
		"/api/midi/filter":     `{"enabled":true}`,
		"/api/display/mode":    `{"mode":2}`,
		"/api/display/mirror":  ``,
	} {
		method := http.MethodPost
		if body == "" {
			method = http.MethodGet
		}
		rec := httptest.NewRecorder()
		routes[path](rec, httptest.NewRequest(method, path, strings.NewReader(body)))
		if rec.Code != http.StatusServiceUnavailable || path == "/api/display/mirror" && !strings.Contains(rec.Body.String(), "system update") {
			t.Errorf("%s: %d %s", path, rec.Code, rec.Body)
		}
	}
	rec := httptest.NewRecorder()
	routes["/api/midi/ports"](rec, httptest.NewRequest("GET", "/api/midi/ports", nil))
	if rec.Code != 200 || strings.TrimSpace(rec.Body.String()) != "[]" || !strings.Contains(rec.Header().Get("X-Push-Hack-Note"), "system update") {
		t.Errorf("ports: %d %s %v", rec.Code, rec.Body, rec.Header())
	}
	if rec := post(routes["/api/display/direct"], `{"enabled":true}`); rec.Code != http.StatusConflict || !strings.Contains(rec.Body.String(), "system update") || directDisplayOn() {
		t.Errorf("direct: %d %s", rec.Code, rec.Body)
	}
	if o, _ := surface.Owner(); o != ownOutside || shadowUIIsActive() {
		t.Errorf("owner %v", o)
	}
	midiFiltMu.Lock()
	defer midiFiltMu.Unlock()
	midiPassMu.Lock()
	defer midiPassMu.Unlock()
	if midiFiltData != nil || midiPassData != nil || midiFiltLastAttempt != tried || shm.Connected() || mirrorSrc.Connected() || midiOut != nil {
		t.Error("touched the screen or MIDI")
	}
}

func TestSafeStartCatalogBusy(t *testing.T) {
	usePlugins(t)
	useSafeStart(t, `echo "Something else is running in Push Catalog." >&2; exit 75`)
	if code, a := sendSafe(t, "POST", "/api/safestart/prepare", nil); code != http.StatusConflict || !strings.Contains(a["error"].(string), "Something else is running in Push Catalog.") {
		t.Errorf("%d %v", code, a)
	}
}

// A removal is no plugin job, and no fault of the server.
func TestHeldIsNoServerError(t *testing.T) {
	usePlugins(t)
	pluginsState.Lock()
	pluginsState.held = true
	pluginsState.Unlock()
	defer func() { pluginsState.Lock(); pluginsState.held = false; pluginsState.Unlock() }()
	if rec := post(handleVst3, `{"enabled":true}`); rec.Code != http.StatusConflict || strings.Contains(rec.Body.String(), "plugin job") {
		t.Errorf("%d %s", rec.Code, rec.Body)
	}
}

// fakeProc: one process that looks like Push3, or like Live.
func fakeProc(t *testing.T, comm, cmdline, maps string) string {
	t.Helper()
	dir := t.TempDir()
	if comm == "" {
		return dir
	}
	p := filepath.Join(dir, "77")
	if err := errors.Join(os.MkdirAll(p, 0o755), os.WriteFile(filepath.Join(p, "comm"), []byte(comm+"\n"), 0o644), os.WriteFile(filepath.Join(p, "cmdline"), []byte(cmdline+"\x00"), 0o644),
		os.WriteFile(filepath.Join(p, "environ"), []byte("HOME=/x\x00"), 0o644)); err != nil {
		t.Fatal(err)
	}
	if maps == "unreadable" {
		if err := os.Mkdir(filepath.Join(p, "maps"), 0o755); err != nil { // root reads all but a folder
			t.Fatal(err)
		}
	} else if err := os.WriteFile(filepath.Join(p, "maps"), []byte(maps), 0o644); err != nil {
		t.Fatal(err)
	}
	return dir
}

const (
	mapsPlain = "7f00-7f01 r-xp 00000000 08:01 1 /opt/push3/Push3\n"
	mapsHook  = mapsPlain + "7f02-7f03 r-xp 00000000 08:01 2 /data/push-hack/hacks/push-display/push_hook.so\n"
	mapsOld   = mapsPlain + "7f02-7f03 r-xp 00000000 08:01 2 /data/push-hack/hacks/push-display/push_hook.so (deleted)\n"
)

// stale: an app had the buttons and the screen when push-manager died.
func stale(t *testing.T, guardDir string) (taken func() (buttons, screen byte)) {
	t.Helper()
	dir := filepath.Dir(guardDir)
	flt, buf := filepath.Join(dir, "midiflt"), filepath.Join(dir, "framebuf")
	fl := append([]byte("TLFM"), 1, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
	fb := append([]byte("HSUP"), 1, 0, 0, 0, 2, 0, 0, 0, 9, 0, 0, 0, 0xaa)
	if err := errors.Join(os.WriteFile(flt, fl, 0o666), os.WriteFile(buf, fb, 0o666)); err != nil {
		t.Fatal(err)
	}
	oldFile, oldDir, oldTick := midiFiltFile, pushDisplayDir, quietTick
	midiFiltFile, pushDisplayDir, quietTick = flt, dir, 5*time.Millisecond
	midiFiltMu.Lock()
	oldTry := midiFiltLastAttempt
	midiFiltLastAttempt = time.Time{}
	midiFiltMu.Unlock()
	t.Cleanup(func() {
		quietStart.Store(false)
		midiFiltMu.Lock()
		midiFiltData, midiFiltLastAttempt = nil, oldTry
		midiFiltMu.Unlock()
		midiFiltFile, pushDisplayDir, quietTick = oldFile, oldDir, oldTick
		restoreLEDsAtStart = false
		ledsCleared.Store(false)
	})
	return func() (byte, byte) {
		a, err1 := os.ReadFile(flt)
		b, err2 := os.ReadFile(buf)
		if err := errors.Join(err1, err2); err != nil || len(a) != len(fl) || len(b) != len(fb) || b[len(b)-1] != 0xaa || a[0] != 'T' {
			t.Fatalf("damaged: %v %v %v", err, a, b)
		}
		return a[4] | a[5], b[8]
	}
}

func TestQuietOnlyWithoutTheHook(t *testing.T) {
	for name, c := range map[string]struct {
		comm, cmdline, maps string
		prepared, quiet     bool
		word                string
	}{
		"hook mapped":      {"Push3", "/opt/push3/Push3", mapsHook, true, false, "restart"},
		"hook replaced":    {"Push3", "/opt/push3/Push3", mapsOld, true, false, "restart"},
		"other name":       {"MainThread", "/opt/push3/Push3", mapsHook, true, false, "restart"},
		"not mapped":       {"Push3", "/opt/push3/Push3", mapsPlain, true, true, "ready"},
		"boot, no Push3":   {"", "", "", true, true, "starting"},
		"only Live has it": {"MainThread", "/opt/push3/Live", mapsHook, true, true, "starting"},
		"not readable":     {"Push3", "/opt/push3/Push3", "unreadable", true, true, "unchecked"},
		"not prepared":     {"Push3", "/opt/push3/Push3", mapsPlain, false, false, ""},
	} {
		t.Run(name, func(t *testing.T) {
			dir := useSafeStart(t, "exit 0")
			taken := stale(t, dir)
			safeStart.Proc = fakeProc(t, c.comm, c.cmdline, c.maps)
			if c.prepared {
				if err := os.WriteFile(filepath.Join(dir, "off"), []byte("update\n"), 0o644); err != nil {
					t.Fatal(err)
				}
			}
			chooseStart()
			if quietStart.Load() != c.quiet {
				t.Fatalf("quiet %v", quietStart.Load())
			}
			if !c.quiet { // the normal start gives the buttons back
				clearStaleSurface()
			}
			buttons, screen := taken()
			if buttons != 0 || c.quiet && screen != 0 { // display memory of a normal start has a fixed path
				t.Errorf("still taken: buttons %d, screen %d", buttons, screen)
			}
			if c.quiet && midiFiltData != nil {
				t.Error("mapped")
			}
			if st := safeStart.State(); st.Quiet != c.quiet || st.Prepared != c.word {
				t.Errorf("state %+v, want %q", st, c.word)
			}
		})
	}
}

// Another installer put the old line back: Push3 comes with the hook.
func TestQuietEndsWhenTheHookComes(t *testing.T) {
	useSafeStart(t, "exit 0")
	stale(t, t.TempDir()+"/guard")
	started := make(chan struct{}, 9)
	quietStart.Store(true)
	oldParts := parts
	parts = new(rustpart.Part) // the Rust part must hear it too, else it never opens the picture
	parts.Quiet(true)
	t.Cleanup(func() { parts = oldParts })
	var maps sync.Map
	maps.Store("dir", fakeProc(t, "", "", ""))
	seen := func() bool { d, _ := maps.Load("dir"); return hookInPush3(d.(string)) }
	go endQuiet(seen, func() { started <- struct{}{} })
	for _, m := range []string{mapsPlain, "unreadable"} {
		maps.Store("dir", fakeProc(t, "Push3", "/opt/push3/Push3", m))
		time.Sleep(50 * time.Millisecond)
	}
	if !quietStart.Load() || len(started) != 0 {
		t.Fatal("ended without the hook")
	}
	maps.Store("dir", fakeProc(t, "Push3", "/opt/push3/Push3", mapsHook))
	until(t, "normal", func() bool { return len(started) == 1 })
	if quietStart.Load() || reflect.ValueOf(parts).Elem().FieldByName("quiet").Bool() {
		t.Error("still quiet")
	}
	time.Sleep(50 * time.Millisecond)
	if len(started) != 1 {
		t.Error("started twice")
	}
}

// The way from quiet to normal, from the call in startDevices. The web server
// is up by then: an app may have the surface already, and requests read shm.
func TestStartDevicesEndsQuiet(t *testing.T) {
	stale(t, useSafeStart(t, "exit 0"))
	// real size: Ensure maps it
	buf := filepath.Join(pushDisplayDir, "framebuf")
	if err := os.Truncate(buf, 16+dispBytes); err != nil {
		t.Fatal(err)
	}
	oldShm := shm
	shm = &coredisplay.Shm{Path: buf}
	startupSplashOnce = sync.Once{}
	safeStart.Proc = fakeProc(t, "Push3", "/opt/push3/Push3", mapsHook)
	oldScreen, oldDevices, oldConnect := screenWorkers, openDevices, shm.OnConnect
	screens, devices := make(chan struct{}, 9), make(chan struct{}, 9)
	screenWorkers = func() { screens <- struct{}{} }
	openDevices = func() { devices <- struct{}{} }
	kept := false
	shm.OnConnect = func(uint32) { kept = true }
	t.Cleanup(func() {
		screenWorkers, openDevices, shm = oldScreen, oldDevices, oldShm
		shm.OnConnect = oldConnect
	})

	oldOurs := screenOurs
	screenOurs = make(chan struct{})
	t.Cleanup(func() { screenOurs = oldOurs })
	quietStart.Store(true)
	startDevices()
	until(t, "loud", func() bool { return !quietStart.Load() })
	time.Sleep(50 * time.Millisecond)
	if len(screens)+len(devices) != 0 {
		t.Error("the Rust part has the screen, and we too")
	}
	close(screenOurs)
	until(t, "devices", func() bool { return len(devices) == 1 })
	if len(screens) != 1 || quietStart.Load() {
		t.Errorf("screen %d, quiet %v", len(screens), quietStart.Load())
	}
	if a, err := os.ReadFile(midiFiltFile); err != nil || a[4] == 0 {
		t.Errorf("took the buttons from the app that has them: %v %v", a, err)
	}
	if !shm.Connected() || shm.Mode() != ModeTakeover {
		t.Errorf("connected %v, mode %d: took the screen from the app that has it", shm.Connected(), shm.Mode())
	}
	splash := true
	if startupSplashOnce.Do(func() { splash = false }); !splash {
		t.Error("the splash can still come, over the app")
	}
	if shm.OnConnect(0); !kept {
		t.Error("OnConnect was set again")
	}
}
