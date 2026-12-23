package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

var actions = []string{"install", "remove", "disable", "enable"}

// send asks the real routes, as the page at http://<host> would.
func send(method, host, path string, header map[string]string) (code int, body string) {
	r := httptest.NewRequest(method, "http://"+host+path, nil)
	for k, v := range header {
		r.Header.Set(k, v)
	}
	rec := httptest.NewRecorder()
	webHandler("").ServeHTTP(rec, r)
	return rec.Code, rec.Body.String()
}

func TestOtherSiteCannotAct(t *testing.T) {
	ran := fakeStore(t, "")
	for _, verb := range actions {
		for name, h := range map[string]map[string]string{
			"foreign":           {"Origin": "https://evil.example"},
			"foreign, header":   {"Origin": "https://evil.example", "Sec-Fetch-Site": "cross-site"},
			"only the header":   {"Sec-Fetch-Site": "cross-site"},
			"sandboxed":         {"Origin": "null"},
			"Push Manager page": {"Origin": "http://push.local:7701"},
			"hack's page":       {"Origin": "http://push.local:7711", "Sec-Fetch-Site": "same-site"},
		} {
			for _, method := range []string{"POST", "PUT", "DELETE"} {
				code, body := send(method, "push.local:7702", "/api/"+verb+"?id=x", h)
				if code != http.StatusForbidden || strings.TrimSpace(body) != "This request comes from another web site." {
					t.Errorf("%s %s, %s: %d %q", method, verb, name, code, body)
				}
			}
		}
	}
	if got := ran(); got != "" {
		t.Errorf("script ran for another site: %q", got)
	}
}

func TestOwnPageAndProgramsAct(t *testing.T) {
	ran := fakeStore(t, "")
	for _, verb := range actions {
		for name, c := range map[string]struct {
			host   string
			header map[string]string
		}{
			"by name":              {"push.local:7702", map[string]string{"Origin": "http://push.local:7702"}},
			"by address":           {"192.168.1.20:7702", map[string]string{"Origin": "http://192.168.1.20:7702"}},
			"by IPv6 address":      {"[fe80::1]:7702", map[string]string{"Origin": "http://[fe80::1]:7702"}},
			"same-origin":          {"localhost:7702", map[string]string{"Origin": "http://localhost:7702", "Sec-Fetch-Site": "same-origin"}},
			"Push Manager or curl": {"127.0.0.1:7702", nil},
		} {
			if code, body := send("POST", c.host, "/api/"+verb+"?id=x", c.header); code != http.StatusOK {
				t.Errorf("%s, %s: %d %q", verb, name, code, body)
			}
		}
	}
	if got := strings.Count(ran(), "\n"); got != 5*len(actions) {
		t.Errorf("script ran %d times, want %d", got, 5*len(actions))
	}
}

// <img src="http://push.local:7702/api/remove?id=x"> sends no Origin.
func TestGetStartsNothing(t *testing.T) {
	ran := fakeStore(t, "")
	for _, verb := range actions {
		for _, method := range []string{"GET", "HEAD", "OPTIONS"} {
			if code, _ := send(method, "push.local:7702", "/api/"+verb+"?id=x", nil); code != http.StatusMethodNotAllowed {
				t.Errorf("%s %s: %d, want 405", method, verb, code)
			}
		}
	}
	if got := ran(); got != "" {
		t.Errorf("script ran for a GET: %q", got)
	}
}

func TestReadingStaysOpen(t *testing.T) {
	fakeStore(t, "")
	for _, p := range []string{"/", "/api/catalog", "/api/installed", "/api/progress"} {
		if code, _ := send("GET", "push.local:7702", p, map[string]string{"Origin": "http://push.local:7711"}); code != http.StatusOK {
			t.Errorf("GET %s: %d", p, code)
		}
	}
}
