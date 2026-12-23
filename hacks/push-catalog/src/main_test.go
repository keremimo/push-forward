package main

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestPickVerb(t *testing.T) {
	for _, c := range []struct {
		repair, suspend, resume bool
		want                    string
		bad                     bool
	}{
		{want: ""},
		{repair: true, want: "repair"},
		{suspend: true, want: "suspend"},
		{resume: true, want: "resume"},
		{suspend: true, resume: true, bad: true},
		{repair: true, suspend: true, resume: true, bad: true},
	} {
		got, err := pickVerb(c.repair, c.suspend, c.resume)
		if got != c.want || (err != nil) != c.bad {
			t.Errorf("pickVerb(%v, %v, %v) = %q, %v", c.repair, c.suspend, c.resume, got, err)
		}
	}
}

// Real script, local server: catalog and release.json both name program and version.
func TestRequestsNameProgramAndVersion(t *testing.T) {
	old := buildVersion
	buildVersion = "1.2.3-test"
	defer func() { buildVersion = old }()
	t.Setenv("PUSH_HACK_DIR", t.TempDir())
	seen := make(chan string, 10)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		seen <- r.URL.Path + " " + r.UserAgent()
		if r.URL.Path == "/release.json" {
			fmt.Fprint(w, `{"version":"1"}`)
			return
		}
		fmt.Fprintf(w, `{"catalog_version":2,"hacks":[{"id":"a","release_url":"http://%s/release.json"}]}`, r.Host)
	}))
	defer srv.Close()
	if out, err := runScript(srv.URL+"/catalog.json", "catalog"); err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	for _, want := range []string{"/catalog.json push-catalog/1.2.3-test", "/release.json push-catalog/1.2.3-test"} {
		select {
		case got := <-seen:
			if got != want {
				t.Errorf("got %q, want %q", got, want)
			}
		default:
			t.Errorf("no request, want %q", want)
		}
	}
}
