package rustpart

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"
)

// The part asks our routes, also those that it answers itself.
func TestPartAsks(t *testing.T) {
	mux := http.NewServeMux()
	f := begin(t, "good", func(c *Config, _ *http.Server) { c.Inside = mux })
	mux.HandleFunc("POST /ours", func(w http.ResponseWriter, r *http.Request) {
		text, _ := io.ReadAll(r.Body)
		w.WriteHeader(409)
		fmt.Fprintf(w, "%s %s", r.URL.RawQuery, text)
	})
	mux.HandleFunc("/x", f.p.Route("files", nil))
	gone := make(chan struct{})
	mux.HandleFunc("/waits", func(_ http.ResponseWriter, r *http.Request) { <-r.Context().Done(); close(gone) })
	f.until("rust")
	ask := func(line, body string) string {
		_, text, _ := f.ask("POST", "/ask", strings.NewReader(
			fmt.Sprintf("%s HTTP/1.0\r\nHost: x\r\nContent-Length: %d\r\n\r\n%s", line, len(body), body)))
		return text
	}
	if got := ask("POST /ours?a=1", "abc"); !strings.HasPrefix(got, "HTTP/1.0 409 Conflict\r\n") ||
		!strings.Contains(got, "Content-Length: 7\r\n") || !strings.HasSuffix(got, "\r\n\r\na=1 abc") {
		t.Errorf("%q", got)
	}
	if got := ask("GET /x", ""); !strings.HasPrefix(got, "HTTP/1.0 200 OK\r\n") || !strings.Contains(got, `"Hello":`) && !strings.Contains(got, `"hello":`) {
		t.Errorf("back to the part: %.300q", got)
	}
	if got := ask("nonsense", ""); got != "" {
		t.Errorf("%q", got)
	}
	go ask("GET /waits", "")
	time.Sleep(100 * time.Millisecond)
	f.now().stop("test")
	select {
	case <-gone:
	case <-time.After(3 * time.Second):
		t.Error("the route does not hear that the part is gone")
	}
}

// Live gets its screen as soon as the part ends, and again when the process is gone. The next one knows.
func TestFree(t *testing.T) {
	with(t, func(l *times) { l.pause = 10 * time.Millisecond })
	var times atomic.Int64
	f := begin(t, "good", func(c *Config, _ *http.Server) {
		c.Free = func() bool { return times.Add(1) == 1 }
	})
	hello := func() (h Hello) {
		if err := json.Unmarshal(f.seen("GET", "/x", nil).Hello, &h); err != nil {
			t.Error(err)
		}
		return h
	}
	f.until("rust")
	if h := hello(); h.Again || h.Freed || times.Load() != 0 {
		t.Errorf("first: %+v, %d", h, times.Load())
	}
	for i, freed := range []bool{true, false} {
		_ = syscall.Kill(f.seen("GET", "/x", nil).Pid, syscall.SIGKILL)
		want := int64(2 * (i + 1))
		eventually(t, "freed", func() bool { return times.Load() == want })
		f.until("rust")
		if h := hello(); !h.Again || h.Freed != freed {
			t.Errorf("start %d: %+v", i+2, h)
		}
	}
}

// Each slice has its own owner.
func TestScreenInGo(t *testing.T) {
	file := filepath.Join(t.TempDir(), "go-parts")
	if err := os.WriteFile(file, []byte("screen"), 0o644); err != nil {
		t.Fatal(err)
	}
	var mu sync.Mutex
	var took []string
	var free atomic.Int64
	f := begin(t, "good", func(c *Config, _ *http.Server) {
		c.GoParts = file
		c.TakeOver = func(slice string) { mu.Lock(); defer mu.Unlock(); took = append(took, slice) }
		c.Free = func() bool { free.Add(1); return true }
	})
	is := func(want string) func() bool {
		return func() bool { mu.Lock(); defer mu.Unlock(); return fmt.Sprint(took) == want }
	}
	eventually(t, "screen in Go", is("[screen]"))
	eventually(t, "owner", func() bool { return f.p.Mine("screen") })
	f.until("rust")
	if f.p.Mine("plugins") {
		t.Error("plugins too")
	}
	f.p.giveUp(failed, "test")
	eventually(t, "plugins in Go", is("[screen plugins]"))
	f.p.mu.Lock()
	r := f.p.talks
	f.p.mu.Unlock()
	r.stop("test")
	time.Sleep(50 * time.Millisecond)
	if free.Load() != 0 {
		t.Error("took the screen from Go itself")
	}
}
