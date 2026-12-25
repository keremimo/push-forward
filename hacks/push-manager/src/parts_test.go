package main

import (
	"encoding/json"
	"maps"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestPartRoutes(t *testing.T) {
	state := parts.State()
	seen := map[string]bool{}
	for _, r := range partRoutes {
		if state[r.slice] == "" || r.own == nil || seen[r.path] {
			t.Errorf("%s %s", r.slice, r.path)
		}
		seen[r.path] = true
	}
	w := httptest.NewRecorder()
	handleStatus(w, httptest.NewRequest(http.MethodGet, "/api/status", nil))
	var a struct{ Parts map[string]string }
	if err := json.Unmarshal(w.Body.Bytes(), &a); err != nil || !maps.Equal(a.Parts, map[string]string{"files": "go", "live": "go", "picture": "go", "plugins": "go", "presets": "go", "screen": "go", "updates": "go"}) {
		t.Errorf("status: %s", w.Body)
	}
}
