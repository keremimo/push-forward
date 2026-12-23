// Covers the two things that actually break silently: the cursor/scroll
// window math, and the catalog JSON tags (the wire contract with the
// push-catalog daemon).
package main

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestCatalogCursorScrollWindow(t *testing.T) {
	p := &CatalogPanel{installed: map[string]bool{}}
	p.hacks = make([]catalogHack, 20)

	for i := 0; i < 8; i++ {
		p.moveCursor(1)
	}
	if p.cursor != 8 {
		t.Fatalf("cursor=%d want 8", p.cursor)
	}
	if want := 8 - catalogVisibleRows + 1; p.scroll != want {
		t.Fatalf("scroll=%d want %d (cursor must stay in the visible window)", p.scroll, want)
	}

	for i := 0; i < 50; i++ {
		p.moveCursor(-1)
	}
	if p.cursor != 0 || p.scroll != 0 {
		t.Fatalf("top clamp failed: cursor=%d scroll=%d", p.cursor, p.scroll)
	}

	for i := 0; i < 50; i++ {
		p.moveCursor(1)
	}
	if p.cursor != 19 {
		t.Fatalf("bottom clamp: cursor=%d want 19", p.cursor)
	}
	if want := 19 - catalogVisibleRows + 1; p.scroll != want {
		t.Fatalf("bottom scroll=%d want %d", p.scroll, want)
	}
}

func TestCatalogCatalogParse(t *testing.T) {
	const j = `[{"id":"kv","name":"KV","version":"0.1.0","installed_version":"0.0.9","update_available":true,"description":"d","author":"a","requires":["push-manager"]}]`
	var got []catalogHack
	if err := json.Unmarshal([]byte(j), &got); err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[0].ID != "kv" || got[0].Version != "0.1.0" || len(got[0].Requires) != 1 {
		t.Fatalf("json tags out of sync with daemon: %+v", got)
	}
	if got[0].InstalledVersion != "0.0.9" || !got[0].UpdateAvailable {
		t.Fatalf("update-check fields out of sync with daemon: %+v", got[0])
	}
}

// A refusal tells why; a failed run has no such text.
func TestCatalogActSaysWhy(t *testing.T) {
	was := catalogAPIBase
	defer func() { catalogAPIBase = was }()
	busy := "Something else is running in Push Catalog."
	for _, c := range []struct {
		code       int
		body, want string
	}{
		{409, busy + "\n", busy},
		{400, "caf\u00e9:\nno", "caf?: no"},
		{502, strings.Repeat("long ", 60), strings.TrimSpace(strings.Repeat("long ", 60))[:117] + "..."},
		{500, "", "install FAILED: x"},
		{200, `{"ok":false,"output":"log"}`, "install FAILED: x"},
		{200, `{"ok":true}`, "install ok: x"},
	} {
		srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Method != "POST" { // refresh after it
				w.Write([]byte("[]"))
				return
			}
			w.WriteHeader(c.code)
			w.Write([]byte(c.body))
		}))
		catalogAPIBase = srv.URL
		p := &CatalogPanel{}
		p.act("install", "x")
		done := func() bool { p.mu.Lock(); defer p.mu.Unlock(); return !p.busy && !p.lastRefresh.IsZero() }
		for i := 0; i < 500 && !done(); i++ {
			time.Sleep(5 * time.Millisecond)
		}
		srv.Close()
		if p.status != c.want {
			t.Errorf("%d %q: %q, want %q", c.code, c.body, p.status, c.want)
		}
	}
}
