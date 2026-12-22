package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

const browserUA = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36"

// Whole chain of main(), every route a dummy that counts.
func sendWeb(method, path string, header map[string]string) (code int, ran bool, body string) {
	h := webHandler(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { ran = true }))
	r := httptest.NewRequest(method, "http://push.local:7701"+path, nil)
	for k, v := range header {
		r.Header.Set(k, v)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, r)
	return rec.Code, ran, rec.Body.String()
}

func TestCrossSiteChangeRefused(t *testing.T) {
	changes := [][2]string{{"POST", "/api/vst3"}, {"POST", "/api/upload?path=/data"}, {"DELETE", "/api/delete?path=/data/x"},
		{"POST", "/api/rename"}, {"PUT", "/api/live/plugin-folders"}, {"POST", "/api/plugins/restart"},
		{"POST", "/api/update/apply"}, {"POST", "/api/route/of/tomorrow"}}
	for _, c := range changes {
		for name, h := range map[string]map[string]string{
			"foreign":         {"Origin": "https://evil.example"},
			"foreign, header": {"Origin": "https://evil.example", "Sec-Fetch-Site": "cross-site"},
			"sandboxed":       {"Origin": "null"},
			"other port":      {"Origin": "http://push.local:7702"},
			"hack's page":     {"Origin": "http://push.local:7711", "Sec-Fetch-Site": "same-site"},
		} {
			code, ran, body := sendWeb(c[0], c[1], h)
			if code != http.StatusForbidden || ran || !strings.Contains(body, "another web site") {
				t.Errorf("%v %s: %d ran=%v %s", c, name, code, ran, body)
			}
		}
		for name, h := range map[string]map[string]string{
			"own page":         {"Origin": "http://push.local:7701", "User-Agent": browserUA},
			"own page, header": {"Origin": "http://push.local:7701", "Sec-Fetch-Site": "same-origin"},
			"hack, curl":       {},
			"app":              {"X-Push-Hack-App": "stacks", "User-Agent": "Go-http-client/1.1"},
		} {
			if code, ran, _ := sendWeb(c[0], c[1], h); code != http.StatusOK || !ran {
				t.Errorf("%v %s: %d ran=%v", c, name, code, ran)
			}
		}
	}
}

// <img src=".../api/unmount?..."> on any page: a GET with no Origin, and no
// Sec-Fetch-Site either, for push.local is not https.
func TestBrowserGetThatActsRefused(t *testing.T) {
	for _, p := range []string{"/api/delete?path=/data/x", "/api/unmount?path=/run/media/a", "/api/live/play", "/api/live/stop", "/api/surface/session?app=stacks"} {
		for _, m := range []string{"GET", "HEAD"} {
			if code, ran, _ := sendWeb(m, p, map[string]string{"User-Agent": browserUA}); code != http.StatusForbidden || ran {
				t.Errorf("%s %s from a browser: %d ran=%v", m, p, code, ran)
			}
			if code, ran, _ := sendWeb(m, p, map[string]string{"User-Agent": "Go-http-client/1.1"}); code != http.StatusOK || !ran {
				t.Errorf("%s %s from a hack: %d ran=%v", m, p, code, ran)
			}
		}
	}
	for _, p := range []string{"/", "/api/status", "/api/vst3", "/api/surface"} { // reading stays open
		if code, ran, _ := sendWeb("GET", p, map[string]string{"User-Agent": browserUA, "Origin": "http://push.local:7711"}); code != http.StatusOK || !ran {
			t.Errorf("GET %s: %d ran=%v", p, code, ran)
		}
	}
}
