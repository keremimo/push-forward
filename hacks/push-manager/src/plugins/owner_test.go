package plugins

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestOwnerLock(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "plugins") // not there yet
	release, err := OwnerLock(dir)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := OwnerLock(dir); !errors.Is(err, ErrOwned) {
		t.Errorf("second owner: %v", err)
	}
	release()
	again, err := OwnerLock(dir)
	if err != nil {
		t.Fatal(err)
	}
	again()
	if st, err := os.Stat(filepath.Join(dir, "owner.lock")); err != nil || st.Size() != 0 {
		t.Errorf("%v %v", st, err)
	}
	// a link in its place is not followed
	_ = os.Remove(filepath.Join(dir, "owner.lock"))
	_ = os.Symlink("elsewhere", filepath.Join(dir, "owner.lock"))
	if _, err := OwnerLock(dir); err == nil || errors.Is(err, ErrOwned) {
		t.Errorf("link: %v", err)
	}
}

type countTo struct{ n, most int }

func (c *countTo) Write(p []byte) (int, error) {
	if c.n += len(p); c.n > c.most {
		return 0, io.ErrClosedPipe
	}
	return len(p), nil
}

func TestFetch(t *testing.T) {
	plain := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { io.WriteString(w, "file") }))
	defer plain.Close()
	gone := make(chan struct{}, 9)
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Accept-Encoding") != "identity" {
			t.Errorf("%v", r.Header)
		}
		var left int
		if _, err := fmt.Sscanf(r.URL.Path, "/again%d", &left); err == nil {
			if left > 0 {
				http.Redirect(w, r, fmt.Sprintf("/again%d", left-1), http.StatusFound)
				return
			}
		}
		switch r.URL.Path {
		case "/404":
			http.NotFound(w, r)
		case "/plain":
			http.Redirect(w, r, plain.URL, http.StatusFound)
		case "/other":
			io.WriteString(w, "longer")
		case "/cut":
			w.Header().Set("Content-Length", "4")
			io.WriteString(w, "fi")
		case "/short":
			io.WriteString(w, "fi")
			_ = http.NewResponseController(w).Flush() // no length
		case "/endless":
			for r.Context().Err() == nil {
				if _, err := w.Write(make([]byte, 64<<10)); err != nil {
					break
				}
			}
			gone <- struct{}{}
		case "/silent":
			w.WriteHeader(http.StatusOK)
			_ = http.NewResponseController(w).Flush()
			<-r.Context().Done()
			gone <- struct{}{}
		default:
			io.WriteString(w, "file")
		}
	}))
	defer srv.Close()
	old := downloads
	downloads = srv.Client()
	defer func() { downloads = old }()
	for path, want := range map[string]string{
		"/good": "", "/again5": "", "/again6": "too many redirects", "/404": "the server answered 404 Not Found",
		"/plain": "the address is not https", "/other": "the file changed: it has 6 bytes, not 4",
		"/cut": "unexpected EOF", "/short": "the download ended early, at 2 of 4 bytes",
	} {
		var to bytes.Buffer
		err := Get(context.Background(), srv.URL+path, 4, &to)
		if got := fmt.Sprint(err); want != "" && got != want || want == "" && (err != nil || to.String() != "file") {
			t.Errorf("%s: %v, %q", path, err, to.String())
		}
	}
	if err := Get(context.Background(), plain.URL, 4, io.Discard); !errors.Is(err, errNotHTTPS) {
		t.Errorf("http: %v", err)
	}
	soon := func(what string) {
		t.Helper()
		select {
		case <-gone:
		case <-time.After(time.Second):
			t.Errorf("%s: the request goes on", what)
		}
	}
	if err := Get(context.Background(), srv.URL+"/endless", 1<<40, &countTo{most: 1 << 20}); !errors.Is(err, io.ErrClosedPipe) {
		t.Errorf("reader has gone: %v", err)
	}
	soon("reader has gone")
	ctx, cancel := context.WithCancel(context.Background())
	time.AfterFunc(100*time.Millisecond, cancel)
	if err := Get(ctx, srv.URL+"/silent", 4, io.Discard); err == nil || !strings.Contains(err.Error(), "canceled") {
		t.Errorf("cancel: %v", err)
	}
	soon("cancel")
}
