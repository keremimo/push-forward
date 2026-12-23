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

// Reading files and system data: also not for other web sites (G12).
func TestForeignPageCannotReadFiles(t *testing.T) {
	ask := func(method, path, host string, header map[string]string) (*httptest.ResponseRecorder, bool) {
		ran := false
		h := webHandler(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { ran = true }))
		r := httptest.NewRequest(method, "http://"+host+path, nil)
		for k, v := range header {
			r.Header.Set(k, v)
		}
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, r)
		return rec, ran
	}
	for _, path := range []string{"/api/roots", "/api/list?path=/data&advanced=1", "/api/download?path=/data/x&advanced=1", "/api/stats"} {
		for _, c := range []struct {
			host, origin, site string
			ok                 bool
		}{
			{"push.local:7701", "", "", true}, // curl, hack, own page and its links
			{"push.local:7701", "", "same-origin", true},
			{"push.local:7701", "", "none", true}, // typed, bookmark
			{"push.local:7701", "", "same-site", true},
			{"push.local:7701", "http://push.local:7711", "", true},
			{"push.local:7701", "http://push.local", "", true},
			{"push.local:7701", "http://push.local:7711", "same-site", true},
			{"Push.Local:7701", "http://push.local:7711", "", true},
			{"push.local", "http://push.local:7711", "", true},
			{"192.168.1.5:7701", "http://192.168.1.5:7711", "", true},
			{"[fe80::1]:7701", "http://[fe80::1]:7711", "", true},
			{"[fe80::1]", "http://[fe80::1]:7711", "", true},

			{"push.local:7701", "", "cross-site", false}, // <img>, form, link of a foreign page
			{"push.local:7701", "null", "", false},
			{"push.local:7701", "https://evil.example", "", false},
			{"push.local:7701", "https://evil.example", "same-origin", false},
			{"push.local:7701", "http://evil.local:7701", "", false},
			{"push.local:7701", "http://push.local.evil.example", "", false},
			{"push.local:7701", "http://push.local@evil.example", "", false},
			{"push.local:7701", "http://192.168.1.5:7711", "", false}, // same Push, other name
			{"push.local:7701", "chrome-extension://push.local", "", false},
			{"push.local:7701", "file://", "", false},
			{"push.local:7701", "http://", "", false},
			{"push.local:7701", "%", "", false},
			{"[fe80::1]:7701", "http://[fe80::2]:7711", "", false},
			{"", "http://", "", false},
		} {
			for _, method := range []string{"GET", "HEAD", "OPTIONS"} {
				h := map[string]string{"User-Agent": browserUA}
				if c.origin != "" {
					h["Origin"] = c.origin
				}
				if c.site != "" {
					h["Sec-Fetch-Site"] = c.site
				}
				rec, ran := ask(method, path, c.host, h)
				want, allow := http.StatusForbidden, ""
				if c.ok {
					want, allow = http.StatusOK, c.origin
					if method == "OPTIONS" {
						want = http.StatusNoContent
					}
				}
				got := rec.Header()
				if rec.Code != want || ran != (want == http.StatusOK) || got.Get("Access-Control-Allow-Origin") != allow ||
					got.Get("Vary") != "Origin" || got.Get("Cross-Origin-Resource-Policy") != "same-site" || got.Get("X-Content-Type-Options") != "nosniff" {
					t.Errorf("%s %s %+v: %d ran=%v %v", method, path, c, rec.Code, ran, got)
				}
			}
		}
	}
	// the other ways to write the path end at the same check
	if rec, ran := ask("GET", "/api/%6cist", "push.local:7701", map[string]string{"Origin": "https://evil.example"}); rec.Code != 403 || ran {
		t.Errorf("escaped: %d ran=%v", rec.Code, ran)
	}
	// changing stays closed to the page of a hack
	if rec, ran := ask("POST", "/api/list", "push.local:7701", map[string]string{"Origin": "http://push.local:7711"}); rec.Code != 403 || ran {
		t.Errorf("POST: %d ran=%v", rec.Code, ran)
	}
	// all other routes as before
	if rec, ran := ask("GET", "/api/status", "push.local:7701", map[string]string{"Origin": "https://evil.example"}); rec.Code != 200 || !ran || rec.Header().Get("Access-Control-Allow-Origin") != "*" {
		t.Errorf("status: %d ran=%v %v", rec.Code, ran, rec.Header())
	}
}
