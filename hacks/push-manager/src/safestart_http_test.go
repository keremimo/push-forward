package main

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"push-manager/safestart"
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
	} {
		if err := errors.Join(os.MkdirAll(filepath.Dir(name), 0o755), os.WriteFile(name, []byte(data), 0o755)); err != nil {
			t.Fatal(err)
		}
	}
	old := safeStart
	safeStart = safestart.New(dir)
	safeStart.Catalog = program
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
	if err := errors.Join(os.RemoveAll(dir), os.Remove(filepath.Join(filepath.Dir(dir), "start-guard"))); err != nil {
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
	if _, err := switchVst3(true); !errors.Is(err, errPluginJob) {
		t.Errorf("VST3 switch: %v", err)
	}
	if guardUpdate(func() error { return nil }) == nil {
		t.Error("update")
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
	o1, o2, o3, o4, o5, o6, o7 := quietStart, fileOps, hacksDir, uiTabsPath, liveBridgeAddr, remoteScriptsRoot, pluginFoldersFile
	quietStart, fileOps, hacksDir, uiTabsPath = true, NewFileOps(nil, false), top, filepath.Join(top, "ui_tabs.json")
	liveBridgeAddr, remoteScriptsRoot, pluginFoldersFile = "127.0.0.1:1", top, filepath.Join(top, "folders.json")
	midiFiltMu.Lock()
	tried := midiFiltLastAttempt
	midiFiltMu.Unlock()
	t.Cleanup(func() {
		quietStart, fileOps, hacksDir, uiTabsPath, liveBridgeAddr, remoteScriptsRoot, pluginFoldersFile = o1, o2, o3, o4, o5, o6, o7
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
