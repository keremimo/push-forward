package update

import (
	"context"
	"errors"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// noNet fails the test on any request.
type noNet struct{ t *testing.T }

func (n noNet) RoundTrip(r *http.Request) (*http.Response, error) {
	n.t.Errorf("request to %s", r.URL)
	return nil, errors.New("no net")
}

// A cache as the original project's build leaves it, with a newer release.
const oldCache = `{"last_check":"2026-12-22T10:00:00Z","next_check":"2026-12-22T11:00:00Z","etag":"\"x\"","format":1,
"releases":[{"tag":"v9.9.9","version":"9.9.9","prerelease":false,"url":"https://github.com/x","assets":[]}]}`

func TestNoAddressNoRequestAndNoOffer(t *testing.T) {
	r := newRel(t)
	r.ready("9.9.9")
	file := filepath.Join(t.TempDir(), "state.json")
	if err := os.WriteFile(file, []byte(oldCache), 0o644); err != nil {
		t.Fatal(err)
	}
	c := New(Config{Installed: "0.2.1-alpha", StatePath: file})
	c.client.Transport = noNet{t}
	r.app.cfg.Client = &http.Client{Transport: noNet{t}}
	r.app.cfg.Vet = c.Vet
	if err := r.app.Run(r.release); !errors.Is(err, ErrNoAddress) {
		t.Errorf("Run = %v", err)
	}

	for _, force := range []bool{true, false} {
		if err := c.Check(context.Background(), force); !errors.Is(err, ErrNoAddress) {
			t.Errorf("Check(%v) = %v", force, err)
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	c.Run(ctx, time.Millisecond)
	if ctx.Err() != nil {
		t.Error("Run goes on without an address")
	}
	if v, ok := c.Pending(); ok {
		t.Errorf("the bar offers %s", v)
	}

	api := &API{C: c, S: OpenStore(filepath.Join(t.TempDir(), "settings.json")), A: r.app}
	mux := http.NewServeMux()
	api.Register(mux)
	const text = "This build has no update address"
	w := do(mux, "GET", "/api/update/status", "")
	for _, want := range []string{`"disabled":"` + text + `"`, `"latest":null`, `"available":false`, `"visible":false`, `"next_check":null`} {
		if !strings.Contains(w.Body.String(), want) {
			t.Errorf("status without %s: %s", want, w.Body)
		}
	}
	for path, body := range map[string]string{"check": "", "apply": `{"version":"9.9.9"}`} {
		if w := do(mux, "POST", "/api/update/"+path, body); w.Code != 409 || !strings.Contains(w.Body.String(), text) {
			t.Errorf("%s = %d %s", path, w.Code, w.Body)
		}
	}
	do(mux, "POST", "/api/update/dismiss", `{"version":"9.9.9"}`)
	if b, _ := os.ReadFile(file); string(b) != oldCache {
		t.Errorf("the other build's file changed: %s", b)
	}
}

func TestWithAddressNotDisabled(t *testing.T) {
	f := newFixture(t, "0.1.10-alpha")
	_, h := newAPI(t, f)
	if w := do(h, "GET", "/api/update/status", ""); !strings.Contains(w.Body.String(), `"disabled":""`) {
		t.Fatalf("%s", w.Body)
	}
}
