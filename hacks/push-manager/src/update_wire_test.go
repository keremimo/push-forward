package main

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"push-manager/brand"
)

// wireUpdates starts the update routes in a temp folder that has the cache of
// the original project's build. settings: content of settings.json, or "".
func wireUpdates(t *testing.T, settings string) *http.ServeMux {
	t.Helper()
	root := t.TempDir()
	dir := filepath.Join(root, "update")
	hack := filepath.Join(root, "hacks", "push-manager")
	for _, d := range []string{dir, hack} {
		if err := os.MkdirAll(d, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	files := map[string]string{"state.json": `{"format":1,"releases":[{"tag":"v9.9.9","version":"9.9.9","url":"https://github.com/x"}]}`}
	if settings != "" {
		files["settings.json"] = settings
	}
	for name, text := range files {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	version, checker, applier, api, was := buildVersion, updateChecker, updateApplier, updateAPI, updateDir
	t.Cleanup(func() {
		buildVersion, updateChecker, updateApplier, updateAPI, updateDir = version, checker, applier, api, was
	})
	buildVersion = "0.2.1-alpha"
	mux := http.NewServeMux()
	startUpdateChecker(filepath.Join(hack, "hack.json"), mux)
	return mux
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

// README, "Bench test without GitHub"
func TestBenchAddressInSettings(t *testing.T) {
	var hits atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		fmt.Fprintf(w, `[{"tag_name":"v9.9.8","html_url":"http://%s/page"}]`, r.Host)
	}))
	defer srv.Close()
	mux := wireUpdates(t, `{"auto_check":true,"include_prerelease":true,"url":"`+srv.URL+`/releases.json"}`)
	code, body := ask(mux, "POST", "/api/update/check", "")
	if code != 200 || hits.Load() != 1 || !strings.Contains(body, `"version":"9.9.8"`) || !strings.Contains(body, `"visible":true`) {
		t.Errorf("check: %d, %d requests, %s", code, hits.Load(), body)
	}
	sp := &StatsPanel{loaded: true, busy: true}
	if _, right := sp.lines(); strings.Contains(fmt.Sprint(right), "no update address") {
		t.Errorf("System tab: %v", right)
	}
}
