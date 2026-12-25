//go:build linux

package rustpart

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"golang.org/x/sys/unix"

	"push-manager/rustpart/testpart"
)

// The test binary is also the part (testpart), and a Push Manager of its own
// (TestFront...) that can be measured and killed.
var real []byte // the program of `make rust`

func TestMain(m *testing.M) {
	if os.Args[0] == "pm-parts" {
		testpart.Main()
	}
	real = program
	// mapped: on the heap it would be most of the memory that the tests see
	self, err := os.Open("/proc/self/exe")
	if err != nil {
		panic(err)
	}
	st, err := self.Stat()
	if err != nil {
		panic(err)
	}
	program, err = syscall.Mmap(int(self.Fd()), 0, int(st.Size()), syscall.PROT_READ, syscall.MAP_PRIVATE)
	if err != nil {
		panic(err)
	}
	self.Close()
	if dir := os.Getenv("RUSTPART_REAL"); dir != "" {
		program = real
		fmt.Println(realFront(dir))
		select {}
	}
	if name := os.Getenv("RUSTPART_FRONT"); name != "" {
		f := newFront(name, nil, func(string, ...any) {})
		fmt.Println(f.addr)
		select {}
	}
	os.Exit(m.Run())
}

type front struct {
	*testing.T
	p    *Part
	addr string
	url  string
	own  atomic.Int64 // answers of Go's own code

	owned atomic.Int64 // the same, of the slice with one owner

	lines func() []string // log
}

func newFront(name string, change func(*Config, *http.Server), logf func(string, ...any)) *front {
	f := &front{}
	c := Config{
		GoParts: "/nowhere/go-parts",
		Hello: Hello{Version: "1.2.3", Name: name, ConfigDir: "/tmp", Roots: []string{"/data/Music"},
			MaxUploadMB: 512, Files: "/data", Media: "/run/media"},
		Battery: func() (int, string, bool) { return 80, "Plugged in", true },
		Logf:    logf,
	}
	srv := &http.Server{ReadTimeout: 30 * time.Second, WriteTimeout: 5 * time.Minute, IdleTimeout: 2 * time.Minute}
	if change != nil {
		change(&c, srv)
	}
	f.p = Start(c)
	mux := http.NewServeMux()
	mux.HandleFunc("/", f.p.Route("files", func(w http.ResponseWriter, r *http.Request) {
		n, _ := io.Copy(io.Discard, r.Body)
		f.own.Add(1)
		fmt.Fprintf(w, "own %d", n)
	}))
	mux.HandleFunc("/nogo", f.p.Route("files", nil))
	mux.HandleFunc("/one/", http.StripPrefix("/one", f.p.Route("plugins", func(w http.ResponseWriter, r *http.Request) {
		f.owned.Add(1)
		fmt.Fprint(w, "own plugins")
	})).ServeHTTP)
	srv.Handler = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { // as webHandler
		w.Header().Set("Access-Control-Allow-Origin", "*")
		w.Header().Set("X-Content-Type-Options", "nosniff")
		mux.ServeHTTP(w, r)
	})
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		panic(err)
	}
	f.addr = l.Addr().String()
	f.url = "http://" + f.addr
	go srv.Serve(l)
	return f
}

// begin starts a front here. The name says what the part does wrong.
func begin(t *testing.T, name string, change func(*Config, *http.Server)) *front {
	t.Helper()
	var f *front
	var mu sync.Mutex
	var early []string
	f = newFront(name, change, func(format string, a ...any) {
		mu.Lock()
		defer mu.Unlock()
		early = append(early, fmt.Sprintf(format, a...))
	})
	f.T = t
	t.Cleanup(func() {
		mu.Lock()
		defer mu.Unlock()
		if t.Failed() {
			t.Logf("log: %s", strings.Join(early[max(0, len(early)-20):], "\n"))
		}
	})
	f.lines = func() []string { mu.Lock(); defer mu.Unlock(); return slices.Clone(early) }
	return f
}

func good(t *testing.T) *front {
	t.Helper()
	f := begin(t, "good", nil)
	f.until("rust")
	return f
}

// with changes the limits for one test.
func with(t *testing.T, change func(*times)) {
	old := limits
	t.Cleanup(func() { limits = old })
	change(&limits)
}

// now: the part that answers.
func (f *front) now() *run {
	f.p.mu.Lock()
	defer f.p.mu.Unlock()
	return f.p.ready
}

func (f *front) until(state string) {
	f.Helper()
	eventually(f.T, "state "+state, func() bool { return f.p.State()["files"] == state })
}

func eventually(t *testing.T, what string, done func() bool) {
	t.Helper()
	for start := time.Now(); !done(); time.Sleep(5 * time.Millisecond) {
		if time.Since(start) > 15*time.Second {
			t.Fatalf("never: %s", what)
		}
	}
}

func (f *front) ask(method, path string, body io.Reader, header ...string) (int, string, http.Header) {
	f.Helper()
	r, err := http.NewRequest(method, f.url+path, body)
	if err != nil {
		panic(err)
	}
	for i := 0; i < len(header); i += 2 {
		r.Header[header[i]] = append(r.Header[header[i]], header[i+1])
	}
	c := http.Client{Timeout: 3 * time.Minute, Transport: &http.Transport{DisableCompression: true, DisableKeepAlives: true}}
	a, err := c.Do(r)
	if err != nil {
		return 0, err.Error(), nil
	}
	defer a.Body.Close()
	text, err := io.ReadAll(a.Body)
	if err != nil {
		return a.StatusCode, "broken: " + err.Error(), a.Header
	}
	return a.StatusCode, string(text), a.Header
}

func (f *front) want(method, path, body string, code int, text string) {
	f.Helper()
	got, answer, _ := f.ask(method, path, strings.NewReader(body))
	if got != code || strings.TrimSpace(answer) != text {
		f.Errorf("%s %s: %d %.200q, not %d %q", method, path, got, answer, code, text)
	}
}

func (f *front) seen(method, path string, body io.Reader, header ...string) testpart.Seen {
	f.Helper()
	code, text, _ := f.ask(method, path, body, header...)
	var s testpart.Seen
	if err := json.Unmarshal([]byte(text), &s); err != nil {
		f.Fatalf("%s %s: %d %.200q", method, path, code, text)
	}
	return s
}

// numbers of the part: requests to /cut, broken ones, waiting ones, body bytes,
// requests to /ping, most of them at once.
func (f *front) numbers() (n [6]int64) {
	f.Helper()
	_, text, _ := f.ask("GET", "/numbers", nil)
	fmt.Sscan(text, &n[0], &n[1], &n[2], &n[3], &n[4], &n[5])
	return n
}

// raw: one connection, written by hand.
func (f *front) raw(text string) (net.Conn, *bufio.Reader) {
	f.Helper()
	c, err := net.Dial("tcp", f.addr)
	if err != nil {
		f.Fatal(err)
	}
	f.Cleanup(func() { c.Close() })
	_ = c.SetDeadline(time.Now().Add(20 * time.Second))
	io.WriteString(c, text)
	return c, bufio.NewReader(c)
}

const (
	restarted = "Push Manager restarted this part. Try again."
	brokeOff  = "The answer broke off before it began. Push Manager's log says why."
)

func openFiles(pid any) int {
	all, _ := os.ReadDir(fmt.Sprintf("/proc/%v/fd", pid))
	return len(all)
}

// ── start and end ─────────────────────────────────────────────────────────

func TestStart(t *testing.T) {
	t.Setenv("SECRET", "1")
	f := begin(t, "good", nil)
	f.until("rust")
	if got := f.p.State(); !maps.Equal(got, map[string]string{"files": "rust", "live": "rust", "picture": "rust", "plugins": "rust", "presets": "rust", "screen": "rust", "updates": "rust"}) {
		t.Error(got)
	}
	s := f.seen("GET", "/x", nil)
	if len(s.Env) != 1 || !strings.HasPrefix(s.Env[0], "PATH=/") || s.Dir != "/" || s.Comm != "pm-parts\x00" {
		t.Errorf("env %q, dir %q, name %q", s.Env, s.Dir, s.Comm)
	}
	want := `{"version":"1.2.3","name":"good","config_dir":"/tmp","roots":["/data/Music"],"show_hidden":false,"read_only":false,"max_upload_mb":512,"quiet":false,"files":"/data","media":"/run/media","owns":["plugins","presets","screen","updates"],"plugins":null,"recipes":null,"environment":[],"bridge_url":"","again":false,"freed":false,"updates":null,"presets":null,"script":""}`
	if string(s.Hello) != want {
		t.Errorf("hello %s", s.Hello)
	}
	// 0 link, 1, 2, its connections, epoll and event of Go. No memfd, nothing of ours
	soon(t, "the part has what it should not", func() []string {
		return slices.DeleteFunc(links(s.Pid), func(fd string) bool {
			return !strings.Contains(fd, "inet") && (!strings.Contains(fd, "memfd") || runtime.GOARCH == "amd64") // an emulator for amd64 keeps it
		})
	})
	soon(t, "we still have", func() []string { // also from a part of another test that begins again just now
		return slices.DeleteFunc(links("self"), func(fd string) bool { return !strings.Contains(fd, "memfd") })
	})
}

// soon: what is wrong now can be right in a moment. It has 2 s.
func soon(t *testing.T, what string, wrong func() []string) {
	t.Helper()
	for start := time.Now(); ; time.Sleep(5 * time.Millisecond) {
		all := wrong()
		if len(all) == 0 {
			return
		}
		if time.Since(start) > 2*time.Second {
			t.Errorf("%s: %q", what, all)
			return
		}
	}
}

func links(pid any) (all []string) {
	dir := fmt.Sprintf("/proc/%v/fd", pid)
	fds, _ := os.ReadDir(dir)
	for _, fd := range fds {
		to, _ := os.Readlink(filepath.Join(dir, fd.Name()))
		all = append(all, to)
	}
	return all
}

func TestAnswersBeforeReady(t *testing.T) {
	f := begin(t, "late", nil)
	if s := f.p.State()["files"]; s != "starting" {
		t.Error(s)
	}
	f.want("POST", "/x", "abc", 200, "own 3")
	start := time.Now()
	if code, _, _ := f.ask("GET", "/nogo", nil); code != 200 || time.Since(start) < 300*time.Millisecond {
		t.Errorf("no Go code: %d after %v", code, time.Since(start))
	}
	f.until("rust")
}

// Nothing gets better by another start.
func TestOneStartOnly(t *testing.T) {
	for _, c := range []struct{ name, state, log string }{
		{"empty", "go", "no slice is finished in Rust"},
		{"other", "failed", `it has the slices ["files"], not files, live, picture, plugins, presets, screen, updates`},
	} {
		t.Run(c.name, func(t *testing.T) {
			with(t, func(l *times) { l.pause = time.Millisecond })
			f := begin(t, c.name, nil)
			f.until(c.state)
			time.Sleep(100 * time.Millisecond)
			if log := f.lines(); len(log) != 1 || !strings.Contains(log[0], c.log) {
				t.Errorf("log %q", log)
			}
			f.want("GET", "/x", "", 200, "own 0")
			f.noParts()
		})
	}
}

// noParts: every child of this process has ended and is reaped, but those of
// other fronts. So it looks at the last one started.
func (f *front) noParts() {
	f.Helper()
	eventually(f.T, "no zombie", func() bool { return zombies() == 0 })
}

func zombies() (n int) {
	all, _ := filepath.Glob("/proc/[0-9]*/stat")
	for _, p := range all {
		b, _ := os.ReadFile(p)
		_, rest, _ := strings.Cut(string(b), ") ")
		if s := strings.Fields(rest); len(s) > 1 && s[0] == "Z" && s[1] == strconv.Itoa(os.Getpid()) {
			n++
		}
	}
	return n
}

func TestFiveEnds(t *testing.T) {
	for name, why := range map[string]string{
		"ends at once": "ended (exit status 4)",
		"ends soon":    "ended (exit status 0)",
		// 3 counts only before "ready"
		"ends soon with 3": "ended (exit status 3)",
		"never ready":      "not ready after",
		"closes":           "ended (signal: killed)",
		"takes nothing":    "hangs, /ping",
	} {
		t.Run(name, func(t *testing.T) {
			with(t, func(l *times) {
				l.pause, l.ready, l.silent, l.ping = 20*time.Millisecond, time.Second, 50*time.Millisecond, 200*time.Millisecond
				if name == "never ready" {
					l.ready = 100 * time.Millisecond
				}
			})
			f := begin(t, name, nil)
			for start := time.Now(); f.p.State()["files"] != "failed"; { // all requests get an answer
				if time.Since(start) > 30*time.Second {
					t.Fatalf("%s: never failed", f.p.State()["files"])
				}
				code, text, _ := f.ask("POST", "/upload", strings.NewReader("abc"))
				if text = strings.TrimSpace(text); (code != 200 || text != "own 3") && (code != 502 || text != restarted) {
					t.Fatalf("%d %q", code, text)
				}
			}
			time.Sleep(100 * time.Millisecond)
			// a /ping can meet the end of a part. That is its own line, not an end
			log := slices.DeleteFunc(f.lines(), func(l string) bool { return strings.Contains(l, "/ping: connection closed") })
			if len(log) != 5 || !strings.Contains(log[4], "end 5 in 10m") {
				t.Errorf("log %q", log)
			}
			for _, l := range log {
				if !strings.Contains(l, why) {
					t.Errorf("%q, not %q", l, why)
				}
			}
			f.want("GET", "/x", "", 200, "own 0")
			if code, _, h := f.ask("GET", "/nogo", nil); code != 503 || h.Get("Retry-After") != "1" {
				t.Errorf("no Go code: %d %v", code, h)
			}
			f.noParts()
		})
	}
}

// The part before still runs: a thread of it hangs on a drive. That is no fault of the new one.
func TestWaitsForTheOneBefore(t *testing.T) {
	with(t, func(l *times) {
		l.pause, l.told = time.Millisecond, 400*time.Millisecond
		l.held = [3]time.Duration{20 * time.Millisecond, 40 * time.Millisecond, 60 * time.Millisecond}
	})
	old := memfdCreate
	t.Cleanup(func() { memfdCreate = old })
	var starts atomic.Int64
	memfdCreate = func(name string, flags int) (int, error) { starts.Add(1); return old(name, flags) }
	dir := t.TempDir()
	free := hold(t, dir)
	f := begin(t, "waits for the lock", func(c *Config, _ *http.Server) { c.Hello.ConfigDir = dir })
	eventually(t, "3 lines", func() bool { return len(f.lines()) >= 3 })
	n := starts.Load()
	begin := time.Now()
	eventually(t, "a 4th line", func() bool { return len(f.lines()) >= 4 })
	if d, more := time.Since(begin), starts.Load()-n; d < 350*time.Millisecond || more < 2 {
		t.Errorf("after %v and %d starts", d, more)
	}
	if s := f.p.State()["files"]; s != "starting" {
		t.Error(s)
	}
	f.want("GET", "/x", "", 200, "own 0")
	// no Go code: it can last for days, so nobody waits 3 s for it
	begin = time.Now()
	if code, _, h := f.ask("GET", "/nogo", nil); code != 503 || h.Get("Retry-After") != "1" || time.Since(begin) > time.Second {
		t.Errorf("no Go code: %d %v after %v", code, h, time.Since(begin))
	}
	free()
	f.until("rust")
	for i, l := range f.lines() {
		want := fmt.Sprintf("parts: the part before this one still runs (exit status 3). Next start in %v", limits.held[min(i, 2)])
		if l != want {
			t.Errorf("line %d: %q, not %q", i, l, want)
		}
	}
	// after another end the pauses begin anew, and for a normal start it waits again
	lines := len(f.lines())
	free = hold(t, dir, f.seen("GET", "/x", nil).Pid)
	eventually(t, "held again", func() bool { return len(f.lines()) >= lines+3 })
	if l := f.lines()[lines+1]; !strings.HasSuffix(l, "Next start in 20ms") {
		t.Errorf("%q", l)
	}
	free()
	f.until("rust")
	f.p.lim.pause = 300 * time.Millisecond
	r := f.now()
	_ = syscall.Kill(f.seen("GET", "/x", nil).Pid, syscall.SIGKILL)
	eventually(t, "the end", func() bool { return f.now() != r })
	if code, _, _ := f.ask("GET", "/nogo", nil); code != 200 {
		t.Errorf("a normal start: %d", code)
	}
	f.noParts()
}

// "ready" and the end are both there when we look, and any of them can win. Each end counts.
func TestReadyAndTheEndAtOnce(t *testing.T) {
	with(t, func(l *times) { l.pause, l.doze, l.ends = time.Millisecond, 100*time.Millisecond, 12 })
	f := begin(t, "ends soon with 3", nil)
	f.until("failed")
	for _, l := range f.lines() {
		if strings.Contains(l, "before this one") {
			t.Errorf("%q", l)
		}
	}
}

// Held no more: another end or a good start, and requests wait for the next start again.
func TestHeldNoMore(t *testing.T) {
	with(t, func(l *times) {
		l.pause, l.held = 10*time.Second, [3]time.Duration{20 * time.Millisecond, 20 * time.Millisecond, 20 * time.Millisecond}
	})
	old := memfdCreate
	t.Cleanup(func() { memfdCreate = old })
	var broken atomic.Bool
	memfdCreate = func(name string, flags int) (int, error) {
		if broken.Load() {
			return -1, syscall.EMFILE
		}
		return old(name, flags)
	}
	dir := t.TempDir()
	free := hold(t, dir)
	defer free()
	f := begin(t, "waits for the lock", func(c *Config, _ *http.Server) { c.Hello.ConfigDir = dir })
	held := func() bool { f.p.mu.Lock(); defer f.p.mu.Unlock(); return f.p.held }
	eventually(t, "held", held)
	broken.Store(true)
	eventually(t, "another end", func() bool { return !held() })

	p := &Part{lim: limits, state: starting, changed: make(chan struct{})}
	p.hold(true)
	p.mu.Lock()
	p.change("rust", &run{p: p})
	p.mu.Unlock()
	if p.held {
		t.Error("it answers, and is still held")
	}
}

// Ours, and it cannot be killed: a thread of it hangs on a drive.
func TestDoesNotGo(t *testing.T) {
	with(t, func(l *times) { l.over = 100 * time.Millisecond })
	p := &Part{lim: limits, c: Config{Logf: t.Logf}, state: starting, changed: make(chan struct{})}
	r := &run{p: p, end: make(chan struct{})}
	ended, back := make(chan struct{}), make(chan struct{})
	go func() { p.untilGone(r, ended); close(back) }()
	waits := make(chan struct{})
	go func() { p.running(context.Background(), true); close(waits) }()
	time.Sleep(200 * time.Millisecond)
	select {
	case <-waits:
		t.Error("it runs, and nobody waits for it")
	default:
	}
	close(r.end)
	begin := time.Now()
	<-waits
	if d := time.Since(begin); d < 50*time.Millisecond || d > time.Second {
		t.Errorf("waits %v", d)
	}
	close(ended)
	<-back
	if p.held {
		t.Error("gone, and still held")
	}
}

// hold takes the lock of a folder. kill: the one that has it now.
func hold(t *testing.T, dir string, kill ...int) (free func()) {
	t.Helper()
	d, err := os.Open(dir)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { d.Close() })
	for _, pid := range kill {
		_ = syscall.Kill(pid, syscall.SIGKILL)
	}
	if err := unix.Flock(int(d.Fd()), unix.LOCK_EX); err != nil {
		t.Fatal(err)
	}
	return func() { d.Close() }
}

// The real times and the real program: the lock is held for a minute.
func TestRealProgramWaits(t *testing.T) {
	if runtime.GOARCH != "amd64" || testing.Short() {
		t.Skip("only for amd64, 90 s")
	}
	old := program
	program = real
	t.Cleanup(func() { program = old })
	dir := t.TempDir()
	if err := os.Mkdir(dir+"/files-tmp", 0o700); err != nil {
		t.Fatal(err)
	}
	free := hold(t, dir+"/files-tmp")
	f := begin(t, "good", func(c *Config, _ *http.Server) { c.Hello.ConfigDir = dir })
	start := time.Now()
	for f.p.State()["files"] != "rust" {
		if s := f.p.State()["files"]; s != "starting" || time.Since(start) > 2*time.Minute {
			t.Fatalf("%s after %v", s, time.Since(start))
		}
		if free != nil && time.Since(start) > time.Minute {
			free()
			free = nil
		}
		time.Sleep(50 * time.Millisecond)
	}
	if free != nil {
		t.Error("ready, and the lock is held")
	}
	t.Logf("ready after %v, log %q", time.Since(start), f.lines())
}

func TestOldEndsDoNotCount(t *testing.T) {
	with(t, func(l *times) { l.pause, l.within = 30*time.Millisecond, 100*time.Millisecond })
	dir := t.TempDir()
	f := begin(t, "ends at once", func(c *Config, _ *http.Server) { c.Hello.ConfigDir = dir })
	eventually(t, "8 ends", func() bool { return len(f.lines()) >= 8 })
	if s := f.p.State()["files"]; s != "starting" {
		t.Error(s)
	}
	f.giveUp(dir)
}

// giveUp ends the starts of a front that would go on for all other tests.
func (f *front) giveUp(dir string) {
	if err := os.WriteFile(dir+"/stop", nil, 0o644); err != nil {
		f.Fatal(err)
	}
	f.until("failed")
}

func TestMemfd(t *testing.T) {
	old := memfdCreate
	t.Cleanup(func() { memfdCreate = old })
	memfdCreate = func(string, int) (int, error) { return -1, unix.EPERM }
	f := begin(t, "good", nil)
	f.until("failed")
	if log := f.lines(); len(log) != 1 || !strings.Contains(log[0], "memfd: operation not permitted") {
		t.Errorf("log %q", log)
	}
	f.want("GET", "/x", "", 200, "own 0")

	with(t, func(l *times) { l.pause = time.Millisecond })
	n := 0
	memfdCreate = func(name string, flags int) (int, error) {
		n++
		switch {
		case n == 1:
			return -1, unix.EMFILE // passes
		case flags&unix.MFD_EXEC != 0:
			return -1, unix.EINVAL // old kernel
		}
		return old(name, flags)
	}
	begin(t, "good", nil).until("rust")
}

func TestBadSettings(t *testing.T) {
	for _, root := range []string{"music", "/data/\xff"} {
		f := begin(t, "good", func(c *Config, _ *http.Server) { c.Hello.Roots = []string{"/ok", root} })
		if s := f.p.State()["files"]; s != "failed" || len(f.lines()) != 1 {
			t.Errorf("%q: %s %q", root, s, f.lines())
		}
		f.want("GET", "/x", "", 200, "own 0")
	}
}

func TestNoiseOnTheLink(t *testing.T) {
	before := openFiles("self")
	f := begin(t, "noise", nil)
	f.until("rust")
	if n := len(f.lines()); n != 19 {
		t.Errorf("%d lines: %q", n, f.lines())
	}
	// link, listener and little else
	soon(t, "more than 4 are new", func() []string {
		if all := links("self"); len(all) > before+4 {
			return all
		}
		return nil
	})
}

func TestGoParts(t *testing.T) {
	file := filepath.Join(t.TempDir(), "go-parts")
	for _, c := range []struct{ text, files, picture, plugins, screen, log string }{
		{"files\n", "go", "rust", "rust", "rust", ""},
		{"plugins\n", "rust", "rust", "go", "rust", ""},
		{"screen\n", "rust", "rust", "rust", "go", ""},
		{"# why\r\n  picture # slow\r\n\r\n", "rust", "go", "rust", "rust", ""},
		{"files\nlive\npicture\nplugins\npresets\nscreen\nupdates", "go", "go", "go", "go", "names all"},
		{"all", "go", "go", "go", "go", "names all"},
		{"nonsense\n", "rust", "rust", "rust", "rust", `"nonsense" is not known`},
		{"Files\r\n", "go", "rust", "rust", "rust", ""},
		{"\ufeffALL\r\n", "go", "go", "go", "go", "names all"},
		{"pipe", "rust", "rust", "rust", "rust", "no plain file"},
		{"", "rust", "rust", "rust", "rust", ""},
		{"dir", "rust", "rust", "rust", "rust", "not read"},
	} {
		os.RemoveAll(file)
		if c.text == "dir" { // also for root not readable
			_ = os.Mkdir(file, 0o755)
		} else if c.text == "pipe" {
			if err := syscall.Mkfifo(file, 0o644); err != nil {
				t.Fatal(err)
			}
		} else if err := os.WriteFile(file, []byte(c.text), 0o644); err != nil {
			t.Fatal(err)
		}
		f := begin(t, "good", func(c *Config, _ *http.Server) { c.GoParts = file })
		others := "rust"
		if strings.Contains(strings.ToLower(c.text), "all") || strings.Contains(c.text, "updates") {
			others = "go"
		}
		want := map[string]string{"files": c.files, "picture": c.picture, "plugins": c.plugins, "screen": c.screen, "live": others, "presets": others, "updates": others}
		eventually(t, fmt.Sprintf("%q: %v", c.text, want), func() bool { return maps.Equal(f.p.State(), want) })
		if log := strings.Join(f.lines(), "\n"); (log == "") != (c.log == "") || !strings.Contains(log, c.log) {
			t.Errorf("%q: log %q", c.text, log)
		}
		code, text, _ := f.ask("GET", "/x", nil)
		if own := text == "own 0"; code != 200 || own != (c.files == "go") {
			t.Errorf("%q: %d %q", c.text, code, text)
		}
	}
}

func TestNilPart(t *testing.T) {
	var p *Part
	p.Quiet(true)
	if p.State()["files"] != "go" || p.Route("files", http.NotFound) == nil || p.Route("files", nil) == nil {
		t.Error("nil")
	}
}

func TestQuiet(t *testing.T) {
	f := begin(t, "good", func(c *Config, _ *http.Server) { c.Hello.Quiet = true })
	f.until("rust")
	s := f.seen("GET", "/x", nil)
	if !s.Quiet {
		t.Error("not quiet")
	}
	f.p.Quiet(false)
	eventually(t, "loud", func() bool { return !f.seen("GET", "/x", nil).Quiet })
	_ = syscall.Kill(s.Pid, syscall.SIGKILL)
	eventually(t, "new part", func() bool { c, a, _ := f.ask("GET", "/x", nil); return c == 200 && !strings.HasPrefix(a, "own") })
	if s := f.seen("GET", "/x", nil); s.Quiet || !bytes.Contains(s.Hello, []byte(`"quiet":false`)) {
		t.Errorf("new part is quiet: %s", s.Hello)
	}
}

func TestKill(t *testing.T) {
	with(t, func(l *times) { l.pause = 300 * time.Millisecond })
	f := good(t)
	const line = "parts: ended (signal: killed). Next start in 300ms"
	kills := 0
	kill := func() {
		_ = syscall.Kill(f.seen("GET", "/x", nil).Pid, syscall.SIGKILL)
		kills++
		eventually(t, "end is seen", func() bool {
			return len(slices.DeleteFunc(f.lines(), func(l string) bool { return l != line })) == kills
		})
	}
	kill() // idle
	eventually(t, "Go answers", func() bool { _, a, _ := f.ask("GET", "/x", nil); return a == "own 0" })
	if s := f.p.State()["files"]; s != "starting" {
		t.Error(s)
	}
	f.until("rust")

	// upload
	from, to := io.Pipe()
	done := make(chan string, 1)
	go func() { c, a, _ := f.ask("POST", "/upload", from); done <- fmt.Sprint(c, " ", a) }()
	to.Write(make([]byte, 100<<10))
	eventually(t, "body arrives", func() bool { return f.numbers()[3] == 100<<10 })
	kill()
	if a := <-done; a != "502 "+restarted+"\n" {
		t.Errorf("upload: %s", a)
	}
	to.Close()
	f.until("rust")

	// an answer that has begun must look broken
	a, err := http.Get(f.url + "/much?n=1000000000")
	if err != nil {
		t.Fatal(err)
	}
	io.CopyN(io.Discard, a.Body, 1<<20)
	kill()
	if n, err := io.Copy(io.Discard, a.Body); err == nil {
		t.Errorf("download: %d bytes, then a good end", n)
	}
	a.Body.Close()
	f.until("rust")

	// a copy that runs
	go func() { c, a, _ := f.ask("POST", "/wait", nil); done <- fmt.Sprint(c, " ", a) }()
	eventually(t, "waits", func() bool { return f.numbers()[2] == 1 })
	kill()
	if a := <-done; a != "502 "+restarted+"\n" {
		t.Errorf("copy: %s", a)
	}
	f.until("rust")
	f.noParts()
	// one more: the broken download
	if log := f.lines(); len(log) != 5 || len(slices.DeleteFunc(log, func(l string) bool { return l == line })) != 1 {
		t.Errorf("log %q", log)
	}
}

// It closes the connection first and ends later: the text is always that of a part that ended.
func TestEndsAfterItsConnections(t *testing.T) {
	with(t, func(l *times) { l.pause, l.ends = time.Millisecond, 1<<30 })
	short := 1
	if testing.Short() {
		short = 10
	}
	var all sync.WaitGroup
	for later, rounds := range map[string]int{"50ms": 100, "190ms": 100, "700ms": 20} { // 0.8 s: END_WAIT in web.rs
		f := good(t)
		all.Go(func() {
			for i := range rounds / short {
				old := f.now()
				f.want("GET", "/dies?for="+later, "", 502, restarted)
				eventually(t, "new part", func() bool { r := f.now(); return r != nil && r != old })
				if t.Failed() {
					t.Logf("%s, round %d", later, i)
					return
				}
			}
		})
	}
	all.Wait()
}

func TestHangs(t *testing.T) {
	with(t, func(l *times) {
		l.silent, l.ping, l.pause = 200*time.Millisecond, 300*time.Millisecond, 50*time.Millisecond
	})
	f := good(t)
	pid := f.seen("GET", "/x", nil).Pid
	start := time.Now()
	f.want("GET", "/sleeps", "", 502, restarted)
	if d := time.Since(start); d < 500*time.Millisecond || d > 2*time.Second {
		t.Errorf("after %v", d)
	}
	f.until("rust")
	if f.seen("GET", "/x", nil).Pid == pid {
		t.Error("the same part")
	}
	// long, but alive
	f.want("GET", "/wait?for=1500ms", "", 200, "done")
	if n := len(f.lines()); n != 1 {
		t.Errorf("log %q", f.lines())
	}
	// very many while it hangs: the link gets full
	pid = f.seen("GET", "/x", nil).Pid
	_ = syscall.Kill(pid, syscall.SIGSTOP)
	var all sync.WaitGroup
	for range 600 {
		all.Go(func() {
			if code, text, _ := f.ask("GET", "/x", nil); code != 502 && code != 200 {
				t.Errorf("%d %q", code, text)
			}
		})
	}
	all.Wait()
	f.until("rust")
	f.noParts()
}

// ── one request ───────────────────────────────────────────────────────────

func TestPrivateHeaders(t *testing.T) {
	f := good(t)
	outside := []string{"push-part-battery", "1;x", "Push-Part-File", "3", "PUSH-PART-NEW", "x", "Connection", "X-Mine", "X-Mine", "1", "X-Kept", "1",
		"X-Forwarded-For", "1.2.3.4"}
	s := f.seen("GET", "/x", nil, outside...)
	for name := range s.Header {
		if isPrivate(name) || name == "X-Mine" || strings.HasPrefix(name, "X-Forw") {
			t.Errorf("the part got %s", name)
		}
	}
	if s.Header.Get("X-Kept") != "1" || s.Host != f.addr {
		t.Errorf("%v, host %s", s.Header, s.Host)
	}
	if s := f.seen("GET", "/api/stats", nil, outside...); !slices.Equal(s.Header["Push-Part-Battery"], []string{"80;Plugged in"}) {
		t.Errorf("battery %v", s.Header)
	}
	code, _, h := f.ask("GET", "/headers", nil)
	if code != http.StatusTeapot || h.Get("X-Own") != "yes" || h.Get("X-Hop") != "" || h.Get("Push-Part-Secret") != "" ||
		h.Get("Access-Control-Allow-Origin") != "*" || len(h["X-Content-Type-Options"]) != 1 {
		t.Errorf("%d %v", code, h)
	}
	// as a trailer
	_, r := f.raw("POST /x HTTP/1.1\r\nHost: x\r\nConnection: close\r\nTransfer-Encoding: chunked\r\nTrailer: Push-Part-File\r\n\r\n1\r\na\r\n0\r\nPush-Part-File: 1\r\n\r\n")
	if a, _ := io.ReadAll(r); !bytes.Contains(a, []byte(`"Body":1`)) || bytes.Contains(a, []byte("Push-Part")) {
		t.Errorf("trailer: %s", a)
	}
}

func TestRequestArrivesAsItIs(t *testing.T) {
	f := good(t)
	for _, method := range []string{"GET", "HEAD", "POST", "DELETE", "PUT", "PATCH", "PURGE"} {
		if method == "HEAD" {
			continue
		}
		s := f.seen(method, "/a%2Fb/c?path=%2Fx+y&path=2&bad=%zz&;=", nil)
		if s.Method != method || s.URI != "/a%2Fb/c?path=%2Fx+y&path=2&bad=%zz&;=" || s.Body != 0 {
			t.Errorf("%s: %s %s", method, s.Method, s.URI)
		}
		if method == "GET" && (len(s.Encoding) != 0 || s.Header["Accept-Encoding"] != nil || s.Header.Get("Content-Length") != "") {
			t.Errorf("GET: %v %v", s.Encoding, s.Header)
		}
	}
	// characters that curl sends as they are. Go takes them, hyper does not
	_, r := f.raw("GET /x?path=/a\"b<c>d#e\xc3\xa4f HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
	if a, _ := io.ReadAll(r); !bytes.Contains(a, []byte(`path=/a%22b%3Cc%3Ed%23e%C3%A4f"`)) {
		t.Errorf("%s", a)
	}
	// h2c from curl --http2, and a bad one
	for _, up := range []string{"h2c", "\x80"} {
		s := f.seen("GET", "/x", nil, "Connection", "Upgrade, HTTP2-Settings", "Upgrade", up, "Http2-Settings", "AA")
		if s.Header.Get("Upgrade") != "" || s.Header.Get("Connection") != "" {
			t.Errorf("%q: %v", up, s.Header)
		}
	}
	// HEAD: length of a body that does not come
	code, text, h := f.ask("HEAD", "/refuse", nil)
	if code != 403 || text != "" || h.Get("Content-Length") != "15" {
		t.Errorf("HEAD: %d %q %v", code, text, h)
	}
	_, r = f.raw("CONNECT /x HTTP/1.1\r\nHost: x\r\n\r\n")
	if line, _ := r.ReadString('\n'); !strings.HasPrefix(line, "HTTP/1.1 ") {
		t.Errorf("CONNECT: %q", line)
	}
}

// A request must never be sent twice, also when an old connection breaks.
func TestNeverTwice(t *testing.T) {
	f := good(t)
	came := int64(0)
	for _, method := range []string{"GET", "HEAD", "OPTIONS", "TRACE", "DELETE", "POST"} {
		for _, text := range []string{"", "small"} {
			var body io.Reader
			if text != "" {
				if method == "TRACE" {
					continue // a client of Go cannot send one
				}
				body = strings.NewReader(text)
			}
			f.want("GET", "/ping", "", 200, "ok") // leaves a connection
			code, _, _ := f.ask(method, "/cut", body, "Idempotency-Key", "1", "X-Idempotency-Key", "1")
			if n := f.numbers()[0]; code != 502 || n != came+1 {
				t.Errorf("%s %q: %d, came %d times", method, text, code, n-came)
			}
			came = f.numbers()[0]
		}
	}
	const count = "/dev/shm/testpart-crash"
	if err := os.WriteFile(count, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	defer os.Remove(count)
	f.want("GET", "/ping", "", 200, "ok")
	f.want("GET", "/crash", "", 502, restarted)
	f.until("rust")
	if b, _ := os.ReadFile(count); string(b) != "x" {
		t.Errorf("crash: %q", b)
	}
}

func TestExpectContinue(t *testing.T) {
	f := good(t)
	// refused: the client must not be told to send
	_, r := f.raw("POST /refuse HTTP/1.1\r\nHost: x\r\nContent-Length: 100000000\r\nExpect: 100-continue\r\n\r\n")
	if line, _ := r.ReadString('\n'); line != "HTTP/1.1 403 Forbidden\r\n" {
		t.Errorf("refused: %q", line)
	}
	c, r := f.raw("POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nConnection: close\r\nExpect: 100-continue\r\n\r\n")
	if line, _ := r.ReadString('\n'); line != "HTTP/1.1 100 Continue\r\n" {
		t.Fatalf("wanted: %q", line)
	}
	_, _ = r.ReadString('\n')
	io.WriteString(c, "hello")
	a, err := http.ReadResponse(r, nil)
	if err != nil {
		t.Fatal(err)
	}
	if text, _ := io.ReadAll(a.Body); a.StatusCode != 200 || string(text) != "5" || a.Header.Get("Access-Control-Allow-Origin") != "*" {
		t.Errorf("%d %q %v", a.StatusCode, text, a.Header)
	}
}

func TestBodyNotRead(t *testing.T) {
	f := good(t)
	// client stops in the middle: it still gets its answer at once
	start := time.Now()
	_, r := f.raw("POST /refuse HTTP/1.1\r\nHost: x\r\nContent-Length: 100000000\r\n\r\n" + strings.Repeat("x", 10000))
	if line, _ := r.ReadString('\n'); line != "HTTP/1.1 403 Forbidden\r\n" || time.Since(start) > time.Second {
		t.Errorf("%q after %v", line, time.Since(start))
	}
	// small: the connection ends soon, it does not wait 30 s for the rest
	with(t, func(l *times) { l.stall = 2 * time.Second })
	f = good(t)
	start = time.Now()
	_, r = f.raw("POST /refuse HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nabc")
	if a, err := io.ReadAll(r); err != nil || !bytes.HasPrefix(a, []byte("HTTP/1.1 403")) || time.Since(start) > 10*time.Second {
		t.Errorf("%q, %v after %v", a, err, time.Since(start))
	}
}

// The server's limits count from the start of the request. Not here.
func TestNoLimitForTheWhole(t *testing.T) {
	short := func(_ *Config, s *http.Server) {
		s.ReadTimeout, s.WriteTimeout = 300*time.Millisecond, 300*time.Millisecond
	}
	f := begin(t, "good", short)
	f.until("rust")
	f.want("GET", "/wait?for=1s", "", 200, "done")
	f.want("POST", "/wait?for=1s", "body", 200, "done")

	from, to := io.Pipe()
	go func() {
		for range 10 {
			time.Sleep(100 * time.Millisecond)
			to.Write([]byte("x"))
		}
		to.Close()
	}()
	if code, text, _ := f.ask("POST", "/upload", from); code != 200 || text != "10" {
		t.Errorf("slow upload: %d %q", code, text)
	}

	big := filepath.Join(t.TempDir(), "big")
	if err := errors.Join(os.WriteFile(big, nil, 0o644), os.Truncate(big, 30<<20)); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{"/much?n=31457280", "/file?path=" + big} {
		a, err := http.Get(f.url + path)
		if err != nil {
			t.Fatal(err)
		}
		n := int64(0)
		for err == nil {
			var m int64
			m, err = io.CopyN(io.Discard, a.Body, 3<<20)
			n += m
			time.Sleep(100 * time.Millisecond)
		}
		if n != 30<<20 || err != io.EOF {
			t.Errorf("%s: %d bytes, %v", path, n, err)
		}
		a.Body.Close()
	}
}

func TestClientStops(t *testing.T) {
	with(t, func(l *times) { l.stall, l.send = 400*time.Millisecond, 400*time.Millisecond })
	f := good(t)
	start := time.Now()
	_, r := f.raw("POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\nabc")
	a, err := http.ReadResponse(r, nil)
	if err != nil {
		t.Fatal(err)
	}
	if text, _ := io.ReadAll(a.Body); a.StatusCode != 400 || !bytes.Contains(text, []byte("cut off")) || time.Since(start) < 300*time.Millisecond {
		t.Errorf("%d %q after %v", a.StatusCode, text, time.Since(start))
	}
	big := filepath.Join(t.TempDir(), "big")
	if err := errors.Join(os.WriteFile(big, nil, 0o644), os.Truncate(big, 1<<30)); err != nil {
		t.Fatal(err)
	}
	f.raw("GET /much?n=1000000000 HTTP/1.1\r\nHost: x\r\n\r\n") // never reads
	f.raw("GET /file?path=" + big + " HTTP/1.1\r\nHost: x\r\n\r\n")
	eventually(t, "both seen", func() bool { return f.numbers()[1] == 2 })
	eventually(t, "file closed", func() bool { return !slices.Contains(links("self"), big) })
	if len(f.lines()) != 0 {
		t.Errorf("log %q", f.lines())
	}
}

func TestClientGone(t *testing.T) {
	f := good(t)
	ctx, cancel := context.WithCancel(context.Background())
	r, _ := http.NewRequestWithContext(ctx, "GET", f.url+"/wait", nil)
	go http.DefaultClient.Do(r)
	eventually(t, "waits", func() bool { return f.numbers()[2] == 1 })
	cancel()
	eventually(t, "the part sees it", func() bool { n := f.numbers(); return n[1] == 1 && n[2] == 0 })
	w, _ := f.raw("POST /wait HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\n\r\nabc")
	eventually(t, "waits", func() bool { return f.numbers()[2] == 1 })
	w.Close()
	eventually(t, "the part sees it", func() bool { n := f.numbers(); return n[1] == 2 && n[2] == 0 })
	c, _ := f.raw("POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 1000000\r\n\r\n" + strings.Repeat("x", 5000))
	eventually(t, "body arrives", func() bool { return f.numbers()[3] == 5000 })
	c.Close()
	eventually(t, "the part sees it", func() bool { return f.numbers()[1] == 3 })
	if len(f.lines()) != 0 {
		t.Errorf("log %q", f.lines())
	}
}

func TestBrokenAnswer(t *testing.T) {
	if code, text, _ := good(t).ask("GET", "/half", nil); code != 200 || !strings.HasPrefix(text, "broken") {
		t.Errorf("%d %.50q", code, text)
	}
}

func TestEvents(t *testing.T) {
	f := good(t)
	a, err := http.Get(f.url + "/events")
	if err != nil {
		t.Fatal(err)
	}
	defer a.Body.Close()
	lines, n := bufio.NewScanner(a.Body), 0
	for lines.Scan() {
		var i int
		var at int64
		if got, _ := fmt.Sscanf(lines.Text(), "data: %d %d", &i, &at); got == 2 {
			n++
			if late := time.Since(time.Unix(0, at)); late > 100*time.Millisecond {
				t.Errorf("event %d after %v", i, late)
			}
		}
	}
	if n != 5 {
		t.Errorf("%d events", n)
	}
}

func TestManyAtOnce(t *testing.T) {
	f := good(t)
	var all sync.WaitGroup
	for i := range 200 {
		all.Go(func() {
			if s := f.seen("POST", fmt.Sprint("/x", i), strings.NewReader("abc")); s.URI != fmt.Sprint("/x", i) || s.Body != 3 {
				t.Errorf("%d: %s", i, s.URI)
			}
		})
	}
	all.Wait()
	if f.own.Load() != 0 || len(f.lines()) != 0 {
		t.Errorf("Go answered %d, log %q", f.own.Load(), f.lines())
	}
}

// ── files that the part hands over ────────────────────────────────────────

func TestFiles(t *testing.T) {
	with(t, func(l *times) { l.fetched, l.comes = 300*time.Millisecond, 300*time.Millisecond })
	f := good(t)
	file := filepath.Join(t.TempDir(), "x")
	text := strings.Repeat("0123456789", 100000)
	at := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	if err := errors.Join(os.WriteFile(file, []byte(text), 0o644), os.Chtimes(file, at, at)); err != nil {
		t.Fatal(err)
	}
	path := "/file?name=a%22b.wav&path=" + file
	code, got, h := f.ask("GET", path, nil)
	if code != 200 || got != text || h.Get("Content-Type") != "audio/x-wav" && h.Get("Content-Type") != "audio/wav" ||
		h.Get("Content-Disposition") != `attachment; filename="a"b.wav"` || h.Get("Last-Modified") != "Fri, 02 Jan 2026 03:04:05 GMT" ||
		h.Get("Content-Length") != "1000000" || h.Get("Push-Part-File") != "" || h.Get("Access-Control-Allow-Origin") != "*" {
		t.Errorf("%d, %d bytes, %v", code, len(got), h)
	}
	// everything as with Go's own code
	plain := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		f, _ := os.Open(file)
		defer f.Close()
		http.ServeContent(w, r, "a.wav", at, f)
	})
	for _, method := range []string{"GET", "HEAD", "POST"} {
		for _, c := range [][]string{{}, {"Range", "bytes=999995-"}, {"Range", "bytes=0-1,5-6"}, {"Range", "bytes=-3"}, {"Range", "bytes=2000000-"},
			{"Range", "x"}, {"If-Modified-Since", "Fri, 02 Jan 2026 03:04:05 GMT"}, {"If-Unmodified-Since", "Fri, 02 Jan 2025 03:04:05 GMT"}} {
			r := httptest.NewRequest(method, "/", nil)
			if len(c) > 0 {
				r.Header.Set(c[0], c[1])
			}
			w := httptest.NewRecorder()
			plain(w, r)
			code, got, h := f.ask(method, path, nil, c...)
			same := got == w.Body.String() || method == "HEAD" && got == ""
			if strings.HasPrefix(h.Get("Content-Type"), "multipart/") { // random text between the parts
				same = len(got) == w.Body.Len() || method == "HEAD"
			}
			if code != w.Code || !same || h.Get("Content-Range") != w.Header().Get("Content-Range") ||
				w.Header().Get("Content-Length") != "" && h.Get("Content-Length") != w.Header().Get("Content-Length") {
				t.Errorf("%s %q: %d %.60q %v, Go alone: %d %.60q %v", method, c, code, got, h, w.Code, w.Body, w.Header())
			}
		}
	}
	_ = os.WriteFile(file, nil, 0o644)
	if code, got, h := f.ask("GET", path, nil); code != 200 || got != "" || h.Get("Content-Length") != "0" {
		t.Errorf("empty: %d %q %v", code, got, h)
	}
	// nobody names it
	f.ask("GET", "/file?unnamed=1&path="+file, nil)
	eventually(t, "comes", func() bool { return slices.Contains(links("self"), file) })
	eventually(t, "closed", func() bool { return !slices.Contains(links("self"), file) })
	for _, n := range []string{"77", "x", "-1"} {
		if code, _, _ := f.ask("GET", "/nofile?n="+n, nil); code != 502 {
			t.Errorf("file %s: %d", n, code)
		}
	}
	// clients that leave at some moment
	for i := range 200 {
		ctx, cancel := context.WithTimeout(context.Background(), time.Duration(i)*10*time.Microsecond)
		r, _ := http.NewRequestWithContext(ctx, "GET", f.url+path, nil)
		if a, err := http.DefaultClient.Do(r); err == nil {
			a.Body.Close()
		}
		cancel()
	}
	eventually(t, "all closed", func() bool { return !slices.Contains(links("self"), file) })
}

// ── leaks ─────────────────────────────────────────────────────────────────

func TestManyStarts(t *testing.T) {
	with(t, func(l *times) { l.pause, l.ends = 0, 1<<30 })
	eventually(t, "old timers", func() bool { return zombies() == 0 })
	files, routines := openFiles("self"), runtime.NumGoroutine()
	dir := t.TempDir()
	f := begin(t, "ends soon", func(c *Config, _ *http.Server) { c.Hello.ConfigDir = dir })
	for start := time.Now(); len(f.lines()) < 1000; time.Sleep(time.Millisecond) {
		if time.Since(start) > 8*time.Minute {
			t.Fatalf("%d starts", len(f.lines()))
		}
		f.ask("GET", "/x", nil)
	}
	f.giveUp(dir)
	// 2: the listener of this front and its goroutine
	eventually(t, "nothing left", func() bool {
		return openFiles("self") <= files+2 && runtime.NumGoroutine() <= routines+2 && zombies() == 0
	})
	t.Logf("files %d -> %d, goroutines %d -> %d", files, openFiles("self"), routines, runtime.NumGoroutine())
}

func TestManyRequests(t *testing.T) {
	f := good(t)
	pid := f.seen("GET", "/x", nil).Pid
	c := http.Client{Transport: &http.Transport{MaxIdleConnsPerHost: 20}}
	ask := func(n int) {
		var all sync.WaitGroup
		for range 20 {
			all.Go(func() {
				for range n / 20 {
					a, err := c.Post(f.url+"/x", "text/plain", strings.NewReader("abc"))
					if err != nil {
						t.Error(err)
						return
					}
					io.Copy(io.Discard, a.Body)
					a.Body.Close()
				}
			})
		}
		all.Wait()
	}
	ask(200)
	files, theirs, routines := openFiles("self"), openFiles(pid), runtime.NumGoroutine()
	ask(10000)
	t.Logf("files %d -> %d, of the part %d -> %d, goroutines %d -> %d", files, openFiles("self"), theirs, openFiles(pid), routines, runtime.NumGoroutine())
	c.CloseIdleConnections()
	eventually(t, "idle connections closed", func() bool {
		return openFiles("self") <= files-20 && openFiles(pid) <= theirs && runtime.NumGoroutine() < routines
	})
	if f.own.Load() != 0 {
		t.Errorf("Go answered %d", f.own.Load())
	}
}

// ── Push Manager as a process of its own ──────────────────────────────────

func process(t *testing.T) (*exec.Cmd, *front) {
	t.Helper()
	cmd := exec.Command("/proc/self/exe")
	cmd.Env = append(os.Environ(), "RUSTPART_FRONT=good")
	out, _ := cmd.StdoutPipe()
	cmd.Stderr = os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	addr, _ := bufio.NewReader(out).ReadString('\n')
	f := &front{T: t, addr: strings.TrimSpace(addr)}
	f.url = "http://" + f.addr
	eventually(t, "part", func() bool { c, a, _ := f.ask("GET", "/x", nil); return c == 200 && !strings.HasPrefix(a, "own") })
	return cmd, f
}

func TestFrontEnds(t *testing.T) {
	for _, s := range []syscall.Signal{syscall.SIGKILL, syscall.SIGTERM, syscall.SIGINT} {
		cmd, f := process(t)
		pid := f.seen("GET", "/x", nil).Pid
		go f.ask("GET", "/wait", nil)
		eventually(t, "waits", func() bool { return f.numbers()[2] == 1 })
		_ = cmd.Process.Signal(s)
		_ = cmd.Wait()
		start := time.Now()
		gone := func() bool { // reaped or a zombie of the container's init
			b, err := os.ReadFile(fmt.Sprintf("/proc/%d/stat", pid))
			return err != nil || strings.Contains(string(b), ") Z ")
		}
		eventually(t, "part gone", gone)
		if d := time.Since(start); d > time.Second {
			t.Errorf("%v: part gone after %v", s, d)
		}
	}
}

// realFront: with the program of `make rust`. Its slices must be the known ones.
func realFront(dir string) string {
	p := &Part{lim: limits, memfd: memfdCreate, state: starting, changed: make(chan struct{}), c: Config{
		Hello: Hello{Name: "Push Manager", ConfigDir: dir, Files: "/data", Media: "/run/media"},
		Logf:  func(format string, a ...any) { fmt.Fprintf(os.Stderr, format+"\n", a...) },
	}}
	go p.keep()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		panic(err)
	}
	go http.Serve(l, p.Route("", nil))
	return l.Addr().String()
}

func TestRealProgram(t *testing.T) {
	if runtime.GOARCH != "amd64" {
		t.Skip("only for amd64")
	}
	dir := t.TempDir()
	cmd := exec.Command("/proc/self/exe")
	cmd.Env = append(os.Environ(), "RUSTPART_REAL="+dir)
	out, _ := cmd.StdoutPipe()
	log := &bytes.Buffer{}
	cmd.Stderr = log
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer cmd.Process.Kill()
	addr, _ := bufio.NewReader(out).ReadString('\n')
	f := &front{T: t, addr: strings.TrimSpace(addr)}
	f.url = "http://" + f.addr
	f.want("GET", "/ping", "", 200, "ok")
	f.want("POST", "/ping", "a body that it does not read", 200, "ok")
	f.want("GET", "/x", "", 404, "404 page not found")
	_, r := f.raw("GET /ping?path=/a\"b<c>d#e\xc3\xa4&bad=%zz HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
	if a, _ := io.ReadAll(r); !bytes.HasPrefix(a, []byte("HTTP/1.1 200 OK")) {
		t.Errorf("%s", a)
	}
	_, r = f.raw("POST /ping HTTP/1.1\r\nHost: x\r\nContent-Length: 100000000\r\nExpect: 100-continue\r\n\r\n")
	if line, _ := r.ReadString('\n'); line != "HTTP/1.1 200 OK\r\n" {
		t.Errorf("expect: %q", line)
	}
	b, err := os.ReadFile(fmt.Sprintf("/proc/%d/task/%[1]d/children", cmd.Process.Pid))
	for i := 0; err == nil && len(b) == 0 && i < 1; i++ { // the thread that started it
		all, _ := filepath.Glob(fmt.Sprintf("/proc/%d/task/*/children", cmd.Process.Pid))
		for _, p := range all {
			more, _ := os.ReadFile(p)
			b = append(b, more...)
		}
	}
	pid := strings.TrimSpace(string(b))
	name, _ := os.ReadFile("/proc/" + pid + "/comm")
	if pid == "" || string(name) != "pm-parts\n" {
		t.Fatalf("children %q, name %q (%v)", b, name, err)
	}
	_ = cmd.Process.Kill()
	_ = cmd.Wait()
	start := time.Now()
	eventually(t, "part gone", func() bool {
		b, err := os.ReadFile("/proc/" + pid + "/stat")
		return err != nil || strings.Contains(string(b), ") Z ")
	})
	if d := time.Since(start); d > time.Second {
		t.Errorf("part gone after %v", d)
	}
	t.Logf("gone after %v, log %q", time.Since(start), log)

	old := program
	program = real
	t.Cleanup(func() { program = old })
	g := begin(t, "good", func(c *Config, _ *http.Server) { c.Hello.ConfigDir = dir })
	eventually(t, "refused or used", func() bool { return g.p.State()["files"] != "starting" })
	t.Logf("%v %q", g.p.State(), g.lines())
	if n := len(g.lines()); n > 1 || g.p.State()["files"] == "failed" {
		t.Error("not a normal start")
	}
}

func status(pid int, field string) (n int) {
	all, _ := filepath.Glob(fmt.Sprintf("/proc/%d/task/*/status", pid))
	for _, p := range all {
		b, _ := os.ReadFile(p)
		_, rest, ok := strings.Cut(string(b), "\n"+field+":")
		if ok {
			v, _ := strconv.Atoi(strings.Fields(rest)[0])
			n += v
		}
	}
	return n
}

func anon(pid int) int {
	b, _ := os.ReadFile(fmt.Sprintf("/proc/%d/status", pid))
	_, rest, _ := strings.Cut(string(b), "RssAnon:")
	n, _ := strconv.Atoi(strings.Fields(rest)[0])
	return n
}

func TestFrontMemory(t *testing.T) {
	cmd, f := process(t)
	pid := cmd.Process.Pid
	f.want("POST", "/upload", strings.Repeat("x", 1<<20), 200, "1048576")
	before, most := anon(pid), 0
	stop, done := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(done)
		for {
			most = max(most, anon(pid))
			select {
			case <-stop:
				return
			case <-time.After(10 * time.Millisecond):
			}
		}
	}()
	const size = 300 << 20
	code, text, _ := f.ask("POST", "/upload", io.LimitReader(zeros{}, size))
	if code != 200 || text != strconv.Itoa(size) {
		t.Errorf("%d %q", code, text)
	}
	close(stop)
	<-done
	t.Logf("RssAnon %d kB -> %d kB at most", before, most)
	if most-before > 4<<10 { // seen: 1.5 MB
		t.Errorf("grew by %d kB", most-before)
	}
}

type zeros struct{}

func (zeros) Read(p []byte) (int, error) { clear(p); return len(p), nil }

func TestFrontIdle(t *testing.T) {
	cmd, _ := process(t)
	pid := cmd.Process.Pid
	time.Sleep(13 * time.Second) // idle connections go after 10
	files, before := links(pid), status(pid, "voluntary_ctxt_switches")
	time.Sleep(20 * time.Second)
	n := status(pid, "voluntary_ctxt_switches") - before
	t.Logf("woken up %d times in 20 s, %d before, open %q", n, before, files)
	if socks := slices.DeleteFunc(files, func(l string) bool { return !strings.HasPrefix(l, "socket:") }); len(socks) != 2 {
		t.Errorf("open: %q, not only listener and link", socks)
	}
	if n > 5 {
		t.Errorf("woken up %d times in 20 s", n)
	}
}

// With the server's real limits: it cuts at 30 s.
func TestVerySlowUpload(t *testing.T) {
	if testing.Short() {
		t.Skip("90 s")
	}
	f := good(t)
	c, r := f.raw("POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\n")
	_ = c.SetDeadline(time.Now().Add(2 * time.Minute))
	for i := range 5 {
		if i > 0 {
			time.Sleep(20 * time.Second)
		}
		io.WriteString(c, "x")
	}
	time.Sleep(10 * time.Second)
	if line, _ := r.ReadString('\n'); line != "HTTP/1.1 200 OK\r\n" {
		t.Errorf("%q", line)
	}
}
