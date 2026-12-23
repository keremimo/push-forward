package update

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func newAPI(t *testing.T, f *fixture) (*API, http.Handler) {
	t.Helper()
	store := OpenStore(filepath.Join(f.dir, "settings.json"))
	f.c.cfg.AutoCheck = store.AutoCheck
	f.c.cfg.IncludePrerelease = store.IncludePrerelease
	a := &API{C: f.c, S: store}
	mux := http.NewServeMux()
	a.Register(mux)
	return a, mux
}

func do(h http.Handler, method, path, body string) *httptest.ResponseRecorder {
	w := httptest.NewRecorder()
	h.ServeHTTP(w, httptest.NewRequest(method, path, strings.NewReader(body)))
	return w
}

func TestAPICheckThenStatus(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	_, h := newAPI(t, f)
	if w := do(h, "GET", "/api/update/status", ""); !strings.Contains(w.Body.String(), `"available":false`) {
		t.Fatalf("before check: %s", w.Body)
	}
	w := do(h, "POST", "/api/update/check", "")
	if w.Code != 200 || !strings.Contains(w.Body.String(), `"visible":true`) || !strings.Contains(w.Body.String(), `"version":"0.1.11-alpha"`) {
		t.Fatalf("after check: %d %s", w.Code, w.Body)
	}
	if w := do(h, "POST", "/api/update/check", ""); w.Code != 429 {
		t.Fatalf("second check = %d, want 429", w.Code)
	}
}

func TestAPIFailedCheckIsStatusNotError(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	f.code = 500
	_, h := newAPI(t, f)
	w := do(h, "POST", "/api/update/check", "")
	if w.Code != 200 || !strings.Contains(w.Body.String(), `"last_error":"github answered 500`) {
		t.Fatalf("%d %s", w.Code, w.Body)
	}
}

func TestAPIDismissAndSettings(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	_, h := newAPI(t, f)
	do(h, "POST", "/api/update/check", "")
	if w := do(h, "POST", "/api/update/dismiss", `{"version":"0.1.11-alpha"}`); !strings.Contains(w.Body.String(), `"visible":false`) {
		t.Fatalf("dismiss: %s", w.Body)
	}
	if w := do(h, "POST", "/api/update/dismiss", `{}`); w.Code != 400 {
		t.Fatalf("empty dismiss = %d", w.Code)
	}
	w := do(h, "POST", "/api/update/settings", `{"include_prerelease":false}`)
	if !strings.Contains(w.Body.String(), `"include_prerelease":false`) || !strings.Contains(w.Body.String(), `"auto_check":true`) {
		t.Fatalf("settings: %s", w.Body)
	}
	// The change must survive a reload.
	if OpenStore(filepath.Join(f.dir, "settings.json")).Get().IncludePrerelease {
		t.Fatal("setting not saved")
	}
}

func TestAPIAutoCheckOffHidesNextCheck(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	_, h := newAPI(t, f)
	do(h, "POST", "/api/update/check", "")
	do(h, "POST", "/api/update/settings", `{"auto_check":false}`)
	if w := do(h, "GET", "/api/update/status", ""); !strings.Contains(w.Body.String(), `"next_check":null`) {
		t.Fatalf("%s", w.Body)
	}
}

func TestAPIMethodsAndBadBodies(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	_, h := newAPI(t, f)
	for _, c := range [][3]string{
		{"POST", "/api/update/status", "405"},
		{"GET", "/api/update/check", "405"},
		{"GET", "/api/update/dismiss", "405"},
		{"DELETE", "/api/update/settings", "405"},
		{"POST", "/api/update/settings", "400"},
	} {
		if w := do(h, c[0], c[1], "not json"); itoa(int64(w.Code)) != c[2] {
			t.Errorf("%s %s = %d, want %s", c[0], c[1], w.Code, c[2])
		}
	}
}

func TestStoreDefaultsAndReload(t *testing.T) {
	p := filepath.Join(t.TempDir(), "s.json")
	if s := OpenStore(p).Get(); !s.AutoCheck || !s.IncludePrerelease {
		t.Fatalf("defaults = %+v", s)
	}
	OpenStore(p).Set(false, true)
	if s := OpenStore(p).Get(); s.AutoCheck || !s.IncludePrerelease {
		t.Fatalf("reload = %+v", s)
	}
	// "url" of older builds: another address could come in with it
	os.WriteFile(p, []byte(`{"auto_check":true,"include_prerelease":true,"url":"http://bench"}`), 0o644)
	OpenStore(p).Set(true, false)
	if b, _ := os.ReadFile(p); strings.Contains(string(b), "bench") {
		t.Fatalf("url stays: %s", b)
	}
}

func TestAPIInstallOnlyTheNewestRelease(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	r := newRel(t)
	r.ready("0.1.11-alpha")
	var assets []string
	for _, a := range r.release.Assets {
		assets = append(assets, `{"name":"`+a.Name+`","browser_download_url":"`+a.URL+`","size":1}`)
	}
	f.body = `[{"tag_name":"v0.1.11-alpha","prerelease":true,"draft":false,"html_url":"https://x","assets":[` + strings.Join(assets, ",") + `]}]`
	f.c.cfg.AllowedPrefixes, f.c.cfg.Targets = []string{r.srv.URL + "/"}, r.targets
	store := OpenStore(filepath.Join(f.dir, "settings.json"))
	f.c.cfg.IncludePrerelease = store.IncludePrerelease
	api := &API{C: f.c, S: store, A: r.app, Dir: r.dir}
	mux := http.NewServeMux()
	api.Register(mux)
	do(mux, "POST", "/api/update/check", "")

	if w := do(mux, "POST", "/api/update/apply", `{"version":"0.1.9"}`); w.Code != 409 {
		t.Fatalf("old version = %d", w.Code)
	}
	if w := do(mux, "POST", "/api/update/apply", `{}`); w.Code != 400 {
		t.Fatalf("empty = %d", w.Code)
	}
	if w := do(mux, "GET", "/api/update/apply", ""); w.Code != 405 {
		t.Fatalf("GET = %d", w.Code)
	}
	if w := do(mux, "POST", "/api/update/apply", `{"version":"0.1.11-alpha"}`); w.Code != 202 || !strings.Contains(w.Body.String(), `"apply":{"phase"`) {
		t.Fatalf("apply = %d %s", w.Code, w.Body)
	}
	for i := 0; i < 200 && r.startedN() == 0 && r.app.State().Phase != "failed"; i++ { // let it finish before the temp dirs go
		time.Sleep(10 * time.Millisecond)
	}
	if r.startedN() != 1 {
		t.Fatalf("helper not started: %+v", r.app.State())
	}
}

func TestAPIResultAndAck(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	store := OpenStore(filepath.Join(f.dir, "settings.json"))
	os.WriteFile(filepath.Join(f.dir, resultFile), []byte(`{"ok":false,"version":"0.1.11-alpha","error":"boom"}`), 0o644)
	api := &API{C: f.c, S: store, Dir: f.dir}
	mux := http.NewServeMux()
	api.Register(mux)
	if w := do(mux, "GET", "/api/update/status", ""); !strings.Contains(w.Body.String(), `"error":"boom"`) {
		t.Fatalf("%s", w.Body)
	}
	if w := do(mux, "POST", "/api/update/ack", ""); !strings.Contains(w.Body.String(), `"result":null`) {
		t.Fatalf("%s", w.Body)
	}
}

// Another job runs: 409 with its sentence, and nothing starts. The guard holds
// its own lock over the start.
func TestAPIInstallGuard(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	a, h := newAPI(t, f)
	// The update runs on after the answer. Hold it while we look, and wait for its
	// end: it writes in f.dir, which goes away with the test.
	hold, ended := make(chan struct{}), make(chan struct{})
	a.A = NewApplier(ApplyConfig{Dir: f.dir, Installed: "0.1.10-alpha",
		Vet:  func(context.Context, Release) (Manifest, error) { <-hold; return Manifest{}, ErrNotSigned },
		Logf: func(string, ...any) { close(ended) }}) // called when Run is over
	t.Cleanup(func() {
		close(hold)
		if a.A.State().Phase != "" {
			<-ended
		}
	})
	do(h, "POST", "/api/update/check", "")
	busy, inside := errors.New("A plugin job is running."), false
	a.Guard = func(start func() error) error {
		if busy != nil {
			return busy
		}
		inside = true
		err := start()
		inside = a.A.Busy()
		return err
	}
	if w := do(h, "POST", "/api/update/apply", `{"version":"0.1.11-alpha"}`); w.Code != 409 || w.Body.String() != "A plugin job is running.\n" || a.A.Busy() {
		t.Fatalf("%d %s", w.Code, w.Body)
	}
	busy = nil
	if w := do(h, "POST", "/api/update/apply", `{"version":"0.1.11-alpha"}`); w.Code != 202 || !inside {
		t.Fatalf("%d %s", w.Code, w.Body)
	}
}
