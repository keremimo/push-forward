package main

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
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

// Its restart would stop the daemon that answers, and not start it again.
func TestEnableOfItselfChangesNothing(t *testing.T) {
	dir := t.TempDir()
	mark := filepath.Join(dir, "ran")
	t.Setenv("PUSH_HACK_DIR", dir)
	t.Setenv("PUSH_HACK_INITD_DIR", dir)
	t.Setenv("PUSH_HACK_RC_DIR", dir)
	if err := os.WriteFile(filepath.Join(dir, "push-hack-push-catalog"), []byte("#!/bin/sh\ntouch '"+mark+"'\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	code, body := send("POST", "push.local:7702", "/api/enable?id=push-catalog", nil)
	want := `{"ok":false,"output":"error: 'push-catalog' is running already\n"}`
	if code != http.StatusOK || strings.TrimSpace(body) != want {
		t.Errorf("%d %s, want %s", code, body, want)
	}
	if _, err := os.Stat(mark); err == nil {
		t.Error("its service was called")
	}
}
