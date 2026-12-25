package main

import (
	"errors"
	"fmt"
	"image"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/gfx/widgets"

	"push-manager/brand"
	"push-manager/rustpart"
)

// wireUpdates starts the update routes in a temp folder that has the cache of
// the original project's build. settings: content of settings.json, or "".
func wireUpdates(t *testing.T, settings string) http.Handler {
	t.Helper()
	return wireUpdatesAs(t, "0.2.1-alpha", settings)
}

const oldState = `{"format":1,"releases":[{"tag":"v9.9.9","version":"9.9.9","url":"https://github.com/x"}]}`

func wireUpdatesAs(t *testing.T, as, settings string) http.Handler {
	t.Helper()
	root := t.TempDir()
	dir := filepath.Join(root, "update")
	hack := filepath.Join(root, "hacks", "push-manager")
	for _, d := range []string{dir, hack} {
		if err := os.MkdirAll(d, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	files := map[string]string{"state.json": oldState}
	if settings != "" {
		files["settings.json"] = settings
	}
	for name, text := range files {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	version, own, was := buildVersion, ownUpdates.Load(), updateDir
	t.Cleanup(func() {
		buildVersion, updateDir = version, was
		ownUpdates.Store(own)
	})
	buildVersion, updateDir = as, dir
	startUpdateChecker(filepath.Join(hack, "hack.json"))
	return http.HandlerFunc(handleUpdate)
}

func ask(h http.Handler, method, path, body string) (int, string) {
	w := httptest.NewRecorder()
	h.ServeHTTP(w, httptest.NewRequest(method, path, strings.NewReader(body)))
	return w.Code, w.Body.String()
}

func TestNoUpdateAddress(t *testing.T) {
	if brand.UpdateURL != "" {
		t.Fatal("a plain build has an update address")
	}
	mux := wireUpdates(t, "")
	const text = "This build has no update address"
	if _, body := ask(mux, "GET", "/api/update/status", ""); !strings.Contains(body, text) || !strings.Contains(body, `"visible":false`) {
		t.Errorf("status: %s", body)
	}
	if code, body := ask(mux, "POST", "/api/update/apply", `{"version":"9.9.9"}`); code != http.StatusConflict || !strings.Contains(body, text) {
		t.Errorf("apply: %d %s", code, body)
	}
	if v, ok := updatePending(); ok {
		t.Errorf("the screen offers %s", v)
	}
	sp := &StatsPanel{loaded: true, busy: true}
	if _, right := sp.lines(); !strings.Contains(fmt.Sprint(right), text) {
		t.Errorf("System tab: %v", right)
	}
}

// releaseList serves the list, and counts how often it is asked for.
func releaseList(t *testing.T, list string) (string, *atomic.Int32) {
	hits := new(atomic.Int32)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		fmt.Fprint(w, strings.ReplaceAll(list, "HOST", r.Host))
	}))
	t.Cleanup(srv.Close)
	return srv.URL + "/releases.json", hits
}

func setAddress(t *testing.T, address string) {
	was := brand.UpdateURL
	t.Cleanup(func() { brand.UpdateURL = was })
	brand.UpdateURL = address
}

const notSignedList = `[{"tag_name":"v9.9.8","html_url":"http://HOST/page","assets":[{"name":"manifest.json","browser_download_url":"http://HOST/manifest.json"}]}]`

// Older builds took another address from settings.json. User ableton can write that file.
func TestAddressInSettingsIsIgnored(t *testing.T) {
	address, hits := releaseList(t, notSignedList)
	for _, version := range []string{"0.2.1-alpha", "0.2.1-bench"} {
		mux := wireUpdatesAs(t, version, `{"auto_check":true,"include_prerelease":true,"url":"`+address+`"}`)
		if code, body := ask(mux, "POST", "/api/update/check", ""); code != http.StatusConflict {
			t.Errorf("%s: check: %d %s", version, code, body)
		}
	}
	if hits.Load() != 0 {
		t.Errorf("%d requests to it", hits.Load())
	}
}

// state.json is from the original or an old build of ours. With an address too,
// its release never shows, and this build has no keys: new ones neither.
func TestOldCacheIsNeverShown(t *testing.T) {
	for version, file := range map[string]string{"0.2.1-alpha": "release-state.json", "0.2.1-bench": "release-state-bench.json"} {
		address, hits := releaseList(t, notSignedList)
		setAddress(t, address)
		mux := wireUpdatesAs(t, version, "")
		nothing := func(when string) {
			t.Helper()
			_, body := ask(mux, "GET", "/api/update/status", "")
			if strings.Contains(body, "9.9.9") || !strings.Contains(body, `"available":false`) || !strings.Contains(body, `"visible":false`) {
				t.Errorf("%s, %s: %s", version, when, body)
			}
			if v, ok := updatePending(); ok {
				t.Errorf("%s, %s: the screen offers %s", version, when, v)
			}
			for _, v := range []string{"9.9.9", "9.9.8"} {
				if code, body := ask(mux, "POST", "/api/update/apply", `{"version":"`+v+`"}`); code != http.StatusConflict {
					t.Errorf("%s, %s: apply %s: %d %s", version, when, v, code, body)
				}
			}
		}
		nothing("at the start")
		if code, body := ask(mux, "POST", "/api/update/check", ""); code != 200 || hits.Load() != 1 || !strings.Contains(body, "not signed by us") {
			t.Errorf("%s: check: %d, %d requests, %s", version, code, hits.Load(), body)
		}
		nothing("after a check")
		sp := &StatsPanel{loaded: true, busy: true}
		if _, right := sp.lines(); !strings.Contains(fmt.Sprint(right), "not signed by us") {
			t.Errorf("System tab: %v", right)
		}
		if b, _ := os.ReadFile(filepath.Join(updateDir, "state.json")); string(b) != oldState {
			t.Errorf("state.json changed: %s", b)
		}
		if _, err := os.Stat(filepath.Join(updateDir, file)); err != nil {
			t.Error(err)
		}
	}
}

// The Rust part owns the updates: the screen shows its news.
func TestScreenShowsNewsOfThePart(t *testing.T) {
	was := partUpdate.Load()
	t.Cleanup(func() { partUpdate.Store(was) })
	news := func(u rustpart.Update) { partUpdate.Store(&u) }
	news(rustpart.Update{Offer: "1.2.0"})
	if v, ok := updatePending(); !ok || v != "1.2.0" {
		t.Errorf("%q %v", v, ok)
	}
	news(rustpart.Update{Installer: "1.3.0", Refused: "not signed by us"})
	if v, ok := updateNeedsInstaller(); !ok || v != "1.3.0" {
		t.Errorf("%q %v", v, ok)
	}
	sp := &StatsPanel{loaded: true, busy: true}
	if _, right := sp.lines(); !strings.Contains(fmt.Sprint(right), "not signed by us") {
		t.Errorf("System tab: %v", right)
	}
	news(rustpart.Update{Phase: "installing", Version: "1.2.0"})
	if s := updateBarText("1.2.0", time.Now()); s != "Updating Push Hack to 1.2.0: installing..." {
		t.Error(s)
	}
	news(rustpart.Update{Phase: "failed", Error: "no room"})
	if s := updateBarText("1.2.0", time.Now()); s != "Update failed: no room" {
		t.Error(s)
	}
	if code, body := ask(http.HandlerFunc(handleUpdate), "GET", "/api/update/status", ""); code != http.StatusConflict {
		t.Errorf("our own code answers: %d %s", code, body)
	}
}

// The Rust part owns the presets: we read its files when they are new.
func TestPresetsOfThePart(t *testing.T) {
	index, meta := presetIndexPath, presetMetaPath
	t.Cleanup(func() { presetIndexPath, presetMetaPath = index, meta; presetIndex = nil })
	dir := t.TempDir()
	presetIndexPath, presetMetaPath = filepath.Join(dir, "presets.json"), filepath.Join(dir, "preset_meta.json")
	put := func(path, text string, age time.Duration) {
		at := time.Now().Add(-age)
		if err := errors.Join(os.WriteFile(path, []byte(text), 0o644), os.Chtimes(path, at, at)); err != nil {
			t.Fatal(err)
		}
	}
	put(presetIndexPath, `[{"name":"a","path":"/a","type":"preset"}]`, time.Hour)
	if n, favs := len(QueryPresets(PresetFilter{})), len(QueryPresets(PresetFilter{FavOnly: true})); n != 1 || favs != 0 {
		t.Errorf("%d, %d", n, favs)
	}
	put(presetIndexPath, `[{"name":"a","path":"/a","type":"preset"},{"name":"b","path":"/b","type":"preset"}]`, time.Minute)
	put(presetMetaPath, `{"/b":{"favourite":true,"tags":null}}`, time.Minute)
	if n, favs := len(QueryPresets(PresetFilter{})), len(QueryPresets(PresetFilter{FavOnly: true})); n != 2 || favs != 1 {
		t.Errorf("%d, %d", n, favs)
	}
}

// Number of the three service scripts, and only of these.
func TestInstalledLayoutReadsOurScripts(t *testing.T) {
	was := initdDir
	t.Cleanup(func() { initdDir = was })
	initdDir = t.TempDir()
	write := func(id string, n int) {
		text := fmt.Sprintf("#!/bin/sh\n# push-hack-layout: %d\n", n)
		if err := os.WriteFile(filepath.Join(initdDir, "push-hack-"+id), []byte(text), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	write("another-hack", 1)
	for _, id := range []string{"push-manager", "push-catalog", "push-display"} {
		if n := installedLayout(); n != 0 {
			t.Errorf("without %s: %d", id, n)
		}
		write(id, 7)
	}
	if n := installedLayout(); n != 7 {
		t.Errorf("all: %d", n)
	}
	for _, id := range []string{"push-manager", "push-catalog", "push-display"} {
		write(id, 6)
		if n := installedLayout(); n != 6 {
			t.Errorf("%s has 6: %d", id, n)
		}
		write(id, 7)
	}
}

// Needs install.sh: the bar says so, and no button installs.
func TestBarNamesTheInstaller(t *testing.T) {
	bar := func(version string, ok bool) bool {
		was, wasPending := updateNeedsInstaller, updatePending
		defer func() { updateNeedsInstaller, updatePending = was, wasPending }()
		updateNeedsInstaller = func() (string, bool) { return version, ok }
		updatePending = func() (string, bool) { return "", false }
		if b, _ := updateStrip([8]widgets.SoftButton{}, ""); b[7].Label != "" {
			t.Errorf("button %q", b[7].Label)
		}
		if updateCC(CCScreenBot8, 127) {
			t.Error("the button is taken from the panel")
		}
		img := image.NewNRGBA(image.Rect(0, 0, suiW, 160))
		drawUpdate(img)
		dark := 0
		for x := 0; x < suiW; x++ {
			for y := suiContentBot - updBarH; y < suiContentBot; y++ {
				if img.NRGBAAt(x, y) == updDark {
					dark++
				}
			}
		}
		return img.NRGBAAt(0, suiContentBot-1) == updYellow && dark > 100 // bar with text
	}
	if !bar("1.2.0", true) {
		t.Error("no bar")
	}
	if bar("", false) {
		t.Error("bar without a reason")
	}
}
