//go:build linux

package rustpart

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"
)

const awayText = "Push Manager is starting this part again. Try again in a moment."

func (f *front) isAway() {
	f.Helper()
	code, text, h := f.ask("GET", "/one/x", nil)
	if code != 503 || strings.TrimSpace(text) != awayText || h.Get("Retry-After") != "1" {
		f.Errorf("%d %q %v", code, text, h)
	}
}

// ── one owner ─────────────────────────────────────────────────────────────

func TestOneOwner(t *testing.T) {
	with(t, func(l *times) { l.wait, l.pause, l.ready = 300*time.Millisecond, 600*time.Millisecond, 2*time.Second })
	f := begin(t, "never ready", nil)
	start := time.Now()
	f.isAway()
	if d := time.Since(start); d < 250*time.Millisecond || d > 2*time.Second {
		t.Errorf("waited %v", d)
	}
	f.want("GET", "/x", "", 200, "own 0") // the others are not held up
	if n := f.owned.Load(); n != 0 {
		t.Errorf("Go's code ran %d times", n)
	}

	f = good(t)
	pid := f.seen("GET", "/one/x", nil).Pid
	_ = syscall.Kill(pid, syscall.SIGKILL)
	eventually(t, "the end", func() bool { return f.now() == nil })
	f.isAway()
	f.until("rust")
	if s := f.seen("GET", "/one/x", nil); s.Pid == pid || s.URI != "/x" {
		t.Errorf("%+v", s)
	}
	if n := f.owned.Load(); n != 0 {
		t.Errorf("Go's code ran %d times", n)
	}
}

// Nothing was sent: the client may ask again, whatever it wanted.
func TestOneOwnerEndsBeforeTheRequest(t *testing.T) {
	with(t, func(l *times) { l.pause = time.Hour })
	f := good(t)
	r := f.now()
	for range mostConns {
		r.places <- struct{}{}
	}
	got := f.async("POST", "/one/x")
	time.Sleep(200 * time.Millisecond)
	r.stop("test")
	if a := <-got; a != "503 "+awayText {
		t.Errorf("%q", a)
	}
	if n := f.owned.Load(); n != 0 {
		t.Errorf("Go's code ran %d times", n)
	}
}

// Go becomes the owner once, when no process of the part is left, and answers when it has the lock.
func TestTakeOverOnce(t *testing.T) {
	for _, name := range []string{"ends soon", "ends at once", "other", "empty", "bad path"} {
		t.Run(name, func(t *testing.T) {
			with(t, func(l *times) { l.pause = 20 * time.Millisecond })
			var times atomic.Int64
			lock := make(chan struct{})
			var seen map[string]uint64
			var ours sync.Map // files of our programs
			var starts atomic.Int64
			old := memfdCreate
			memfdCreate = func(name string, flags int) (int, error) {
				fd, err := old(name, flags)
				var st syscall.Stat_t
				_ = syscall.Fstat(fd, &st)
				ours.Store(st.Ino, true)
				starts.Add(1)
				return fd, err
			}
			f := begin(t, name, func(c *Config, _ *http.Server) {
				if name == "bad path" {
					c.Hello.Files = "x"
				}
				c.TakeOver = func(slice string) {
					if slice != "plugins" {
						return
					}
					times.Add(1)
					seen = children()
					<-lock
				}
			})
			memfdCreate = old
			eventually(t, "take over", func() bool { return times.Load() > 0 })
			if s := f.p.State()["plugins"]; s != "failed" && name != "empty" || s != "go" && name == "empty" {
				t.Error(s)
			}
			f.isAway()
			f.want("GET", "/x", "", 200, "own 0")
			close(lock)
			eventually(t, "Go owns", func() bool { _, a, _ := f.ask("GET", "/one/x", nil); return a == "own plugins" })
			time.Sleep(50 * time.Millisecond)
			if times.Load() != 1 {
				t.Errorf("%d times", times.Load())
			}
			if _, any := ours.Load(uint64(0)); any || name != "bad path" && starts.Load() == 0 {
				t.Fatal("the files of our programs are not known")
			}
			for pid, file := range seen {
				if _, is := ours.Load(file); is || file == 0 {
					t.Errorf("%s was still there", pid)
				}
			}
		})
	}
}

// children of this process, also ended ones that nobody has reaped, and the file of their program.
// 0: ended. Each start has a file of its own: parts of the tests before can still be there.
func children() map[string]uint64 {
	all := map[string]uint64{}
	tasks, _ := filepath.Glob("/proc/self/task/*/children")
	for _, t := range tasks {
		b, _ := os.ReadFile(t)
		for _, pid := range strings.Fields(string(b)) {
			var st syscall.Stat_t
			_ = syscall.Stat("/proc/"+pid+"/exe", &st)
			all[pid] = st.Ino
		}
	}
	return all
}

func TestGoPartsNamesPlugins(t *testing.T) {
	for _, text := range []string{"plugins", "all"} {
		file := filepath.Join(t.TempDir(), "go-parts")
		if err := os.WriteFile(file, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
		var times atomic.Int64
		f := begin(t, "good", func(c *Config, _ *http.Server) {
			c.GoParts = file
			c.TakeOver = func(slice string) {
				if slice == "plugins" {
					times.Add(1)
				}
			}
		})
		f.want("GET", "/one/x", "", 200, "own plugins") // from the start
		eventually(t, "take over", func() bool { return times.Load() == 1 })
		if text == "all" {
			continue
		}
		f.until("rust")
		var hello struct{ Owns []string }
		if err := json.Unmarshal(f.seen("GET", "/x", nil).Hello, &hello); err != nil || !slices.Equal(hello.Owns, []string{"presets", "screen", "updates"}) {
			t.Errorf("%v %#v", err, hello.Owns)
		}
		f.p.giveUp(failed, "test")
		time.Sleep(50 * time.Millisecond)
		if times.Load() != 1 {
			t.Error("took over twice")
		}
	}
}

// ── turns ─────────────────────────────────────────────────────────────────

func (f *front) say(text string) {
	f.Helper()
	f.want("POST", "/say", text, 200, "")
}

func (f *front) heard(want ...string) {
	f.Helper()
	var got string
	for start := time.Now(); time.Since(start) < 5*time.Second; time.Sleep(5 * time.Millisecond) {
		if _, got, _ = f.ask("GET", "/heard", nil); got == strings.Join(want, "\n") {
			return
		}
	}
	f.Errorf("heard %s\nnot %s", got, strings.Join(want, "\n"))
}

func TestTurnMessages(t *testing.T) {
	var did diary
	refuse := ""
	f := begin(t, "good", func(c *Config, _ *http.Server) {
		c.Turn = func(do string) string { did.add(do); return refuse }
		c.TurnOver = func(_ string, died bool) { did.add(fmt.Sprint("over ", died)) }
		c.Newest = func(names []string) { did.add(fmt.Sprint(names)) }
	})
	f.until("rust")
	f.say(`{"turn":{"n":1,"do":"job"}}`)
	f.heard(`{"turn":{"n":1,"refused":""}}`)
	f.say(`{"turn_over":{"n":2}}`) // not this one
	f.say(`{"turn_over":{"n":1}}`)
	f.say(`{"turn_over":{"n":1}}`) // not twice
	f.say(`{"newest":["Vital","B"]}`)
	for _, bad := range []string{`{"turn":{"do":"job"}}`, `{"turn":7}`, `{"turn_over":{}}`, `{"newest":"x"}`} {
		f.say(bad)
	}
	did.want(t, "job", "over false", "[Vital B]")
	refuse = "no"
	f.say(`{"turn":{"n":2,"do":"restart"}}`)
	f.heard(`{"turn":{"n":1,"refused":""}}`, `{"turn":{"n":2,"refused":"no"}}`)
	f.say(`{"turn_over":{"n":2}}`) // it never had it
	did.want(t, "job", "over false", "[Vital B]", "restart")
}

func TestUpdateNews(t *testing.T) {
	var got atomic.Pointer[Update]
	f := begin(t, "good", func(c *Config, _ *http.Server) { c.Update = func(u Update) { got.Store(&u) } })
	f.until("rust")
	f.say(`{"update":7}`)
	f.say(`{"update":{"off":true,"offer":"1","installer":"2","refused":"3","phase":"4","version":"5","error":"6"}}`)
	eventually(t, "the news", func() bool { return got.Load() != nil })
	if want := (Update{true, "1", "2", "3", "4", "5", "6"}); *got.Load() != want {
		t.Errorf("%+v", *got.Load())
	}
}

type diary struct{ lines atomic.Pointer[[]string] }

func (l *diary) add(s string) {
	for {
		old := l.lines.Load()
		var all []string
		if old != nil {
			all = slices.Clone(*old)
		}
		if all = append(all, s); l.lines.CompareAndSwap(old, &all) {
			return
		}
	}
}

func (l *diary) want(t *testing.T, want ...string) {
	t.Helper()
	var got []string
	for range 200 {
		if p := l.lines.Load(); p != nil {
			got = *p
		}
		if len(got) >= len(want) {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	time.Sleep(50 * time.Millisecond) // one too many?
	if p := l.lines.Load(); p != nil {
		got = *p
	}
	if !slices.Equal(got, want) {
		t.Errorf("%q, not %q", got, want)
	}
}

// A part that dies gives its turn back when its process is gone. Also a turn that Go just gives.
func TestDeadPartFreesItsTurn(t *testing.T) {
	with(t, func(l *times) { l.pause = 20 * time.Millisecond })
	var did diary
	gate := make(chan struct{})
	var pid atomic.Int64 // only ours: parts of the tests before can still be there
	f := begin(t, "good", func(c *Config, _ *http.Server) {
		c.Turn = func(do string) string {
			did.add(do)
			if do == "restart" {
				<-gate
			}
			return ""
		}
		c.TurnOver = func(_ string, died bool) { did.add(fmt.Sprint("over ", died, " ", syscall.Kill(int(pid.Load()), 0))) }
	})
	gone := "over true " + syscall.ESRCH.Error() // also reaped
	kill := func() {
		pid.Store(int64(f.now().cmd.Process.Pid))
		_ = syscall.Kill(int(pid.Load()), syscall.SIGKILL)
	}
	f.until("rust")
	f.say(`{"turn":{"n":1,"do":"job"}}`)
	f.heard(`{"turn":{"n":1,"refused":""}}`)
	r := f.now()
	kill()
	did.want(t, "job", gone)
	eventually(t, "the next", func() bool { n := f.now(); return n != nil && n != r })

	f.say(`{"turn":{"n":1,"do":"restart"}}`)
	did.want(t, "job", gone, "restart")
	kill()
	time.Sleep(100 * time.Millisecond)
	close(gate)
	did.want(t, "job", gone, "restart", gone)
	f.until("rust")
	kill() // it had none
	time.Sleep(100 * time.Millisecond)
	did.want(t, "job", gone, "restart", gone)
}

// It asks for its turn before it says its list, and the list is wrong.
func TestUselessPartFreesItsTurn(t *testing.T) {
	var did diary
	begin(t, "wrong after a turn", func(c *Config, _ *http.Server) {
		c.Turn = func(do string) string { did.add(do); return "" }
		c.TurnOver = func(_ string, died bool) { did.add(fmt.Sprint("over ", died)) }
	})
	did.want(t, "recover", "over true")
}

// The lock of the testpart must hold, or its tests say nothing.
func TestTestpartKeepsItsLock(t *testing.T) {
	dir := t.TempDir()
	f := begin(t, "waits for the lock", func(c *Config, _ *http.Server) { c.Hello.ConfigDir = dir })
	f.until("rust")
	f.want("GET", "/gc", "", 200, "")
	d, err := os.Open(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	if err := syscall.Flock(int(d.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != syscall.EWOULDBLOCK {
		t.Errorf("free: %v", err)
	}
}

// Go reads the link while a turn takes long.
func TestSlowTurnHoldsNobodyUp(t *testing.T) {
	gate := make(chan struct{})
	f := begin(t, "good", func(c *Config, _ *http.Server) {
		c.Turn = func(string) string { <-gate; return "" }
	})
	f.until("rust")
	f.say(`{"turn":{"n":1,"do":"restart"}}`)
	file := filepath.Join(t.TempDir(), "a")
	_ = os.WriteFile(file, []byte("abc"), 0o644)
	start := time.Now()
	f.want("GET", "/file?name=a&path="+url.QueryEscape(file), "", 200, "abc") // comes over the link
	if d := time.Since(start); d > 500*time.Millisecond {
		t.Errorf("%v", d)
	}
	close(gate)
	f.heard(`{"turn":{"n":1,"refused":""}}`)
}

// ── downloads ─────────────────────────────────────────────────────────────

func TestFetchOverTheLink(t *testing.T) {
	with(t, func(l *times) { l.pause = 20 * time.Millisecond })
	ended := make(chan error, 9)
	f := begin(t, "good", func(c *Config, _ *http.Server) {
		c.Fetch = func(ctx context.Context, url string, size int64, to io.Writer) error {
			if size != 300000 {
				return fmt.Errorf("size %d", size)
			}
			n, err := io.WriteString(to, strings.Repeat("x", 100000))
			switch url {
			case "https://a/good":
				_, err = io.WriteString(to, strings.Repeat("x", int(size)-n))
			case "https://a/cut":
				err = errors.New("the download ended early, at 100000 of 300000 bytes")
			case "https://a/stalls":
				<-ctx.Done()
				err = ctx.Err()
				ended <- context.Cause(ctx)
			}
			return err
		}
	})
	f.until("rust")
	open := openFiles("self")
	f.want("GET", "/fetch?n=1&size=300000&url=https://a/good", "", 200, "300000")
	said := []string{`{"fetched":{"n":1,"error":""}}`}
	f.heard(said...)
	f.want("GET", "/fetch?n=2&size=300000&url=https://a/cut", "", 200, "100000")
	said = append(said, `{"fetched":{"n":2,"error":"the download ended early, at 100000 of 300000 bytes"}}`)
	f.heard(said...)
	// it stops while no byte comes
	start := time.Now()
	f.want("GET", "/fetch?n=3&size=300000&stop=1000&url=https://a/stalls", "", 200, "1000")
	if err := <-ended; err == nil || err.Error() != "stopped" || time.Since(start) > time.Second {
		t.Errorf("%v after %v", err, time.Since(start))
	}
	said = append(said, `{"fetched":{"n":3,"error":"stopped"}}`)
	f.heard(said...)
	f.say(`{"fetch":{"n":4,"url":"https://a/good","size":300000}}`) // no descriptor
	soon(t, "open", func() []string {
		if n := openFiles("self"); n > open+2 {
			return links("self")
		}
		return nil
	})
	// the part dies
	go f.ask("GET", "/fetch?n=5&size=300000&url=https://a/stalls", nil)
	time.Sleep(200 * time.Millisecond)
	start = time.Now()
	_ = syscall.Kill(f.now().cmd.Process.Pid, syscall.SIGKILL)
	if err := <-ended; err == nil || time.Since(start) > time.Second {
		t.Errorf("%v after %v", err, time.Since(start))
	}
}

// The part trusts our word: "" comes after the last byte is in the socket, and with each word the
// socket is closed already.
func TestWordAfterTheBytes(t *testing.T) {
	f := begin(t, "good", func(c *Config, _ *http.Server) {
		c.Fetch = func(_ context.Context, url string, size int64, to io.Writer) error {
			if _, err := io.WriteString(to, strings.Repeat("x", int(size))); err != nil {
				return err
			}
			if url == "https://a/bad" {
				return errors.New("the server answered 404 Not Found")
			}
			return nil
		}
	})
	f.until("rust")
	n := 0
	word := func(url string, size int, want string) {
		t.Helper()
		n++
		f.want("GET", fmt.Sprintf("/word?n=%d&size=%d&url=https://a/%s", n, size, url), "", 200, want)
	}
	word("good", 4<<20, "false true 4194304") // more than the socket holds
	for range 10 {
		word("good", 5, "true true 5")
		word("bad", 2, "true true 2")
		word("bad", 0, "true true 0")
	}
}

// ── Ask, hello ────────────────────────────────────────────────────────────

func TestAsk(t *testing.T) {
	own := func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		w.WriteHeader(http.StatusTeapot)
		fmt.Fprintf(w, "own %s %s %s", r.Method, r.URL, b)
	}
	ask := func(p *Part, path string) (int, string, error) {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		code, b, err := p.Ask(ctx, "plugins", own, "POST", path, []byte("abc"))
		return code, string(b), err
	}
	if code, a, err := ask(nil, "/x?y=1"); code != 418 || a != "own POST /x?y=1 abc" || err != nil {
		t.Errorf("Go: %d %q %v", code, a, err)
	}
	f := good(t)
	code, a, err := ask(f.p, "/x?y=1")
	var s struct {
		Method, URI string
		Body        int64
	}
	if e := json.Unmarshal([]byte(a), &s); e != nil || code != 200 || err != nil || s.Method != "POST" || s.URI != "/x?y=1" || s.Body != 3 {
		t.Errorf("Rust: %d %q %v", code, a, err)
	}
	if code, a, err = ask(f.p, "/crash"); code != 502 || strings.TrimSpace(a) != restarted || err != nil {
		t.Errorf("dies: %d %q %v", code, a, err)
	}
	f.until("rust")
	if _, a, err = ask(f.p, "/half"); err == nil {
		t.Errorf("breaks off: %d bytes, no error", len(a))
	}
	with(t, func(l *times) { l.wait = 200 * time.Millisecond })
	f = begin(t, "never ready", nil)
	if code, a, err = ask(f.p, "/x"); code != 503 || strings.TrimSpace(a) != awayText || err != nil {
		t.Errorf("away: %d %q %v", code, a, err)
	}
	// the caller has its own limit
	f = good(t)
	ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
	defer cancel()
	start := time.Now()
	if _, _, err := f.p.Ask(ctx, "plugins", own, "GET", "/wait", nil); err == nil || time.Since(start) > 2*time.Second {
		t.Errorf("%v after %v", err, time.Since(start))
	}
}

func TestHelloSize(t *testing.T) {
	t.Setenv("PATH", "/bin")
	for _, c := range []struct {
		name string
		env  []string
		want []string
	}{
		{"small", []string{"A=b", "PATH=/bin", "BAD=\xff"}, []string{"A=b", "PATH=/bin"}},
		{"40 KiB", []string{"PATH=/bin", "B=" + strings.Repeat("x", 40<<10)}, []string{"PATH=/bin"}},
		{"escapes", []string{"PATH=/bin", "B=" + strings.Repeat("\x01", 12<<10)}, []string{"PATH=/bin"}},
	} {
		f := begin(t, "good", func(h *Config, _ *http.Server) { h.Hello.Environment = c.env })
		f.until("rust")
		raw := f.seen("GET", "/x", nil).Hello
		var hello struct{ Environment []string }
		if err := json.Unmarshal(raw, &hello); err != nil || !slices.Equal(hello.Environment, c.want) || len(raw) >= mostMessage {
			t.Errorf("%s: %v %.200q, %d bytes", c.name, err, hello.Environment, len(raw))
		}
		if n := len(f.lines()); (n == 1) != (c.name != "small") {
			t.Errorf("%s: %q", c.name, f.lines())
		}
	}
}
