package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestInsideRoutes(t *testing.T) {
	public := http.NewServeMux()
	public.HandleFunc("/api/x", func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(418) })
	h := insideRoutes(public)
	ask := func(method, path, body string) (int, string) {
		w := httptest.NewRecorder()
		h.ServeHTTP(w, httptest.NewRequest(method, path, strings.NewReader(body)))
		return w.Code, strings.TrimSpace(w.Body.String())
	}
	if code, _ := ask("GET", "/api/x", ""); code != 418 {
		t.Error("public route:", code)
	}
	if code, text := ask("GET", "/inside/update", ""); code != 200 || !strings.HasPrefix(text, "{") {
		t.Error(code, text)
	}
	if code, _ := ask("POST", "/inside/update/install", "x"); code != 400 {
		t.Error("bad JSON:", code)
	}
	old := updateAPI
	updateAPI = nil
	defer func() { updateAPI = old }()
	if code, text := ask("POST", "/inside/update/install", `{"version":"1.0.0"}`); code != 503 || text != "Install is not available" {
		t.Error(code, text)
	}
}
