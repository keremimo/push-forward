//go:build linux

package rustpart

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"maps"
	"math/rand/v2"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"
)

// Every answer comes from the part, or the client can see that there is none.

// read: one answer. "": the connection is closed.
func read(r *bufio.Reader) (code int, text string) {
	a, err := http.ReadResponse(r, nil)
	if err != nil {
		return 0, ""
	}
	b, err := io.ReadAll(a.Body)
	if err != nil {
		return a.StatusCode, "broken: " + err.Error()
	}
	return a.StatusCode, strings.TrimSpace(string(b))
}

// more: 20 requests on a connection that has seen something bad.
func (f *front) more(what string, c net.Conn, r *bufio.Reader) (answered int) {
	f.Helper()
	for i := range 20 {
		if _, err := io.WriteString(c, "GET /ping HTTP/1.1\r\nHost: x\r\n\r\n"); err != nil {
			return i
		}
		switch code, text := read(r); {
		case code == 0:
			return i
		case code != 200 || text != "ok":
			f.Errorf("%s, then request %d: %d %q", what, i, code, text)
			return i
		}
	}
	return 20
}

func TestAfterABrokenRequest(t *testing.T) {
	with(t, func(l *times) { l.stall, l.pause = time.Second, 20*time.Millisecond })
	f := good(t)
	post := func(path string, size int) string {
		return fmt.Sprintf("POST %s HTTP/1.1\r\nHost: x\r\nContent-Length: %d\r\n\r\n", path, size)
	}
	const chunked = "POST %s HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n"
	x := func(n int) string { return strings.Repeat("x", n) }
	kill := func() { _ = syscall.Kill(f.seen("GET", "/x", nil).Pid, syscall.SIGKILL) }
	for _, c := range []struct {
		name, first string
		between     func()
		rest        string
		code        int
		text        string
	}{
		{"refused at once", post("/refuse", 10100) + x(10003), nil, x(97), 403, "read-only mode"},
		{"refused in the middle", post("/some", 10100) + x(10003), nil, x(97), 413, "too big"},
		{"refused in the middle, waits", post("/some", 1100) + x(1001), nil, x(99), 413, "too big"},
		{"refused, chunked", fmt.Sprintf(chunked, "/some") + "7d0\r\n" + x(1500), nil, x(500) + "\r\n0\r\n\r\n", 413, "too big"},
		{"refused, big", post("/some", 1<<20) + x(5000), nil, x(1<<20 - 5000), 413, "too big"},
		{"killed", post("/upload", 10100) + x(10003), kill, x(97), 502, restarted},
		{"killed, big", post("/upload", 1<<20) + x(10003), kill, x(1<<20 - 10003), 502, restarted},
		{"part closes", post("/cut", 10100) + x(10003), nil, x(97), 502, brokeOff},
		{"client waits too long", post("/upload", 10100) + x(10003), func() { time.Sleep(1500 * time.Millisecond) }, x(97), 400, "The request was cut off: "},
		{"wrong chunk", fmt.Sprintf(chunked, "/upload") + "3\r\nabc\r\nzz\r\n", nil, "0\r\n\r\n", 400, "The request was cut off: "},
		{"fine", post("/upload", 10100) + x(10003), nil, x(97), 200, "10100"},
	} {
		f.until("rust")
		w, r := f.raw(c.first)
		time.Sleep(100 * time.Millisecond)
		if c.between != nil {
			c.between()
		}
		time.Sleep(50 * time.Millisecond)
		_, _ = io.WriteString(w, c.rest)
		code, text := read(r)
		if code != c.code || !strings.HasPrefix(text, c.text) {
			t.Errorf("%s: %d %q", c.name, code, text)
		}
		f.until("rust")
		if n := f.more(c.name, w, r); c.name == "fine" && n != 20 {
			t.Errorf("%s: %d more", c.name, n)
		}
	}
	if f.own.Load() != 0 {
		t.Errorf("Go answered %d", f.own.Load())
	}
}

// refused: the answer to a body that is not read, or not all of it, and to the next requests.
func (f *front) refused(path string, code int, text string, times int) {
	f.Helper()
	for _, size := range []int{3, 5000, 50 << 10, 150 << 10, 300 << 10, 1 << 20, 20 << 20} {
		n := times
		if size > 1<<20 {
			n = times/10 + 1
		}
		for _, chunked := range []bool{false, true} {
			c := &http.Client{Transport: &http.Transport{}}
			bad, cut := map[string]int{}, 0
			for range n {
				var body io.Reader = bytes.NewReader(make([]byte, size))
				if chunked {
					body = io.MultiReader(body)
				}
				a, err := c.Post(f.url+path, "", body)
				if err != nil {
					// the client writes to a connection that is closed after the answer. Not a
					// wrong answer, and with Go's own code the same. Small ones: never
					if size > 256<<10 {
						cut++
						continue
					}
					bad[err.Error()]++
					continue
				}
				b, err := io.ReadAll(a.Body)
				a.Body.Close()
				if a.StatusCode != code || strings.TrimSpace(string(b)) != text {
					bad[fmt.Sprintf("%d %q %v", a.StatusCode, b, err)]++
				}
				if a, err = c.Get(f.url + "/ping"); err != nil {
					bad["next: "+err.Error()]++
					continue
				}
				b, _ = io.ReadAll(a.Body)
				a.Body.Close()
				if a.StatusCode != 200 || string(b) != "ok" && string(b) != "ok\n" {
					bad[fmt.Sprintf("next: %d %q", a.StatusCode, b)]++
				}
			}
			if len(bad) > 0 {
				f.Errorf("%s, %d bytes, chunked %v, of %d: %v", path, size, chunked, n, bad)
			}
			if cut > 0 {
				f.Logf("%s, %d bytes, chunked %v: %d of %d clients could not send all and saw no answer", path, size, chunked, cut, n)
			}
			c.CloseIdleConnections()
		}
	}
}

func TestRefusedAsHyperDoes(t *testing.T) {
	f := begin(t, "hyper", nil)
	f.until("rust")
	f.refused("/x", 413, "too big after 0", 40)
	f.refused("/x?read=1", 413, "too big after 1", 40)
}

// Refused at once: nobody asks the client for its body, if it is not a small one.
func TestRefusedBodyIsNotTouched(t *testing.T) {
	f := good(t)
	in := httptest.NewRequest("POST", "/refuse", nil)
	in.ContentLength = smallBody + 1
	in.Body = io.NopCloser(readFunc(func([]byte) (int, error) { t.Error("read"); return 0, io.EOF }))
	w := httptest.NewRecorder()
	f.p.Route("files", nil)(w, in)
	if w.Code != 403 || w.Header().Get("Connection") != "close" {
		t.Errorf("%d %q %v", w.Code, w.Body, w.Header())
	}
}

// A small body goes with its request, on a connection that is used again. One that comes slowly: as a
// big one, so that the part can refuse it.
func TestSmallBodies(t *testing.T) {
	f := good(t)
	for _, size := range []int{1, 5000, smallBody} {
		for range 5 {
			if s := f.seen("POST", "/x", strings.NewReader(strings.Repeat("x", size))); s.Body != int64(size) {
				t.Errorf("%d bytes, not %d", s.Body, size)
			}
		}
	}
	f.p.mu.Lock()
	r := f.p.ready
	f.p.mu.Unlock()
	r.mu.Lock()
	if n := len(r.conns); n != 1 {
		t.Errorf("%d connections", n)
	}
	r.mu.Unlock()
	head := "POST %s HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\n"
	_, a := f.raw(fmt.Sprintf(head, "/refuse") + "abc")
	begin := time.Now()
	if code, text := read(a); code != 403 || time.Since(begin) > 5*time.Second {
		t.Errorf("%d %q after %v", code, text, time.Since(begin))
	}
	w, a := f.raw(fmt.Sprintf(head, "/upload") + "abc")
	for range 3 {
		time.Sleep(atOnce)
		_, _ = io.WriteString(w, "de")
	}
	_, _ = io.WriteString(w, strings.Repeat("x", 991))
	if code, text := read(a); code != 200 || text != "1000" {
		t.Errorf("%d %q", code, text)
	}
	if n := f.more("slow", w, a); n != 20 {
		t.Errorf("%d more", n)
	}
	// cut off by the client
	w, _ = f.raw(fmt.Sprintf(head, "/upload") + "abc")
	w.Close()
	f.want("GET", "/ping", "", 200, "ok")
	// Go's own code gets the whole body too when the part has just ended
	in := httptest.NewRequest("POST", "/x", nil)
	rec := httptest.NewRecorder()
	last := &answer{ResponseWriter: rec, r: in, ctx: in.Context(), run: r, rc: http.NewResponseController(rec), body: &body{used: true}, whole: []byte("abc"),
		own: func(w http.ResponseWriter, r *http.Request) { io.Copy(w, r.Body) }}
	last.fail(errNotSent)
	if rec.Body.String() != "abc" {
		t.Errorf("own got %q", rec.Body)
	}
}

// The same with the Rust program. /ping reads no body.
func TestRealProgramRefuses(t *testing.T) {
	f := realProcess(t)
	f.refused("/ping", 200, "ok", 40)
	for _, wait := range []time.Duration{0, 50 * time.Millisecond} {
		c, r := f.raw("POST /ping HTTP/1.1\r\nHost: x\r\nContent-Length: 10100\r\n\r\n" + strings.Repeat("x", 10003))
		time.Sleep(wait)
		_, _ = io.WriteString(c, strings.Repeat("x", 97))
		if code, text := read(r); code != 200 || text != "ok" {
			t.Errorf("%d %q", code, text)
		}
		f.more("real", c, r)
	}
}

func realProcess(t *testing.T) *front {
	t.Helper()
	if runtime.GOARCH != "amd64" {
		t.Skip("only for amd64")
	}
	cmd := exec.Command("/proc/self/exe")
	cmd.Env = append(os.Environ(), "RUSTPART_REAL="+t.TempDir())
	cmd.Stderr = os.Stderr
	out, _ := cmd.StdoutPipe()
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	addr, _ := bufio.NewReader(out).ReadString('\n')
	f := &front{T: t, addr: strings.TrimSpace(addr)}
	f.url = "http://" + f.addr
	f.want("GET", "/ping", "", 200, "ok")
	return f
}

// The last byte comes late, then the answer takes longer than the limit for the client.
func TestLongWorkAfterASlowBody(t *testing.T) {
	with(t, func(l *times) { l.stall = time.Second })
	f := good(t)
	c, r := f.raw("POST /wait?for=2500ms HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nabcd")
	time.Sleep(300 * time.Millisecond)
	io.WriteString(c, "e")
	if code, text := read(r); code != 200 || text != "done" {
		t.Errorf("%d %q", code, text)
	}
	if n := f.more("long work", c, r); n != 20 {
		t.Errorf("%d more", n)
	}
}

// The server ends the context first, and gives the error of the Read later.
func TestReasonComesLate(t *testing.T) {
	f := good(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	in := httptest.NewRequest("POST", "/upload", nil).WithContext(ctx)
	in.ContentLength = 100
	in.Body = io.NopCloser(readFunc(func([]byte) (int, error) {
		cancel()
		time.Sleep(200 * time.Millisecond)
		return 0, errors.New("i/o timeout")
	}))
	w := httptest.NewRecorder()
	f.p.Route("files", nil)(w, in)
	if w.Code != 400 || !strings.Contains(w.Body.String(), "cut off: i/o timeout") || w.Header().Get("Connection") != "close" {
		t.Errorf("%d %q %v", w.Code, w.Body, w.Header())
	}
}

type readFunc func([]byte) (int, error)

func (f readFunc) Read(p []byte) (int, error) { return f(p) }

// Whatever ends its context, before or while the part works: not an empty 200.
func TestNoAnswerIsNo200(t *testing.T) {
	f := good(t)
	for _, late := range []bool{false, true} {
		for _, body := range []string{"", "abc"} {
			ctx, cancel := context.WithCancel(context.Background())
			if late {
				go func() {
					eventually(t, "waits", func() bool { return f.numbers()[2] == 1 })
					cancel()
				}()
			} else {
				cancel()
			}
			w := httptest.NewRecorder()
			func() {
				defer func() {
					if e := recover(); e != http.ErrAbortHandler {
						t.Errorf("late %v, body %q: %v, answer %d %q", late, body, e, w.Code, w.Body)
					}
				}()
				f.p.Route("files", nil)(w, httptest.NewRequest("POST", "/wait", strings.NewReader(body)).WithContext(ctx))
			}()
			eventually(t, "the part sees it", func() bool { return f.numbers()[2] == 0 })
		}
	}
	if n := f.numbers()[1]; n != 2 {
		t.Errorf("%d came to the part", n)
	}
}

// Go's own code gets a body only as a whole.
func TestOwnOnlyWithAWholeBody(t *testing.T) {
	f := good(t)
	for _, used := range []bool{false, true} {
		w := httptest.NewRecorder()
		in := httptest.NewRequest("POST", "/x", nil)
		a := &answer{ResponseWriter: w, r: in, ctx: in.Context(), run: f.p.ready, rc: http.NewResponseController(w), body: &body{used: used},
			own: func(w http.ResponseWriter, _ *http.Request) { io.WriteString(w, "own") }}
		a.fail(errNotSent)
		if own := w.Body.String() == "own"; own == used {
			t.Errorf("used %v: %d %q", used, w.Code, w.Body)
		}
	}
}

func TestQuietEndOfAnAnswer(t *testing.T) {
	with(t, func(l *times) { l.send = 500 * time.Millisecond })
	if code, text, _ := good(t).ask("GET", "/begins?for=1500ms", nil); code != 200 || text != "begun" {
		t.Errorf("%d %q", code, text)
	}
}

// Slower than a piece in the time for one: it still goes on.
func TestSlowDownload(t *testing.T) {
	with(t, func(l *times) { l.send = time.Second })
	f := begin(t, "good", smallBuffer)
	f.until("rust")
	want := make([]byte, 400<<10)
	_, _ = rand.NewChaCha8([32]byte{}).Read(want)
	file := filepath.Join(t.TempDir(), "x")
	if err := os.WriteFile(file, want, 0o644); err != nil {
		t.Fatal(err)
	}
	d := net.Dialer{Control: func(_, _ string, c syscall.RawConn) error {
		return c.Control(func(fd uintptr) { _ = syscall.SetsockoptInt(int(fd), syscall.SOL_SOCKET, syscall.SO_RCVBUF, 4<<10) })
	}}
	c, err := d.Dial("tcp", f.addr)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(time.Minute))
	io.WriteString(c, "GET /file?path="+file+" HTTP/1.1\r\nHost: x\r\n\r\n")
	a, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	var got []byte
	for err == nil {
		var b []byte
		b, err = io.ReadAll(io.LimitReader(a.Body, 16<<10))
		if got = append(got, b...); len(b) == 0 {
			break
		}
		time.Sleep(150 * time.Millisecond)
	}
	if err != nil || !bytes.Equal(got, want) || time.Since(start) < 2*time.Second {
		t.Errorf("%d bytes after %v, %v", len(got), time.Since(start), err)
	}
}

// all of n bytes for a client that reads size, then waits, again and again (or once).
func (f *front) slowly(path string, n, size int, wait time.Duration, once bool) {
	f.Helper()
	d := net.Dialer{Control: func(_, _ string, c syscall.RawConn) error {
		return c.Control(func(fd uintptr) { _ = syscall.SetsockoptInt(int(fd), syscall.SOL_SOCKET, syscall.SO_RCVBUF, 4<<10) })
	}}
	c, err := d.Dial("tcp", f.addr)
	if err != nil {
		f.Fatal(err)
	}
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(time.Minute))
	io.WriteString(c, "GET "+path+" HTTP/1.1\r\nHost: x\r\n\r\n")
	a, err := http.ReadResponse(bufio.NewReader(c), nil)
	if err != nil {
		f.Fatal(err)
	}
	got := 0
	for i := 0; ; i++ {
		b, err := io.ReadAll(io.LimitReader(a.Body, int64(size)))
		if got += len(b); err != nil {
			f.Errorf("%s: %d bytes of %d, %v", path, got, n, err)
			return
		}
		if len(b) == 0 {
			break
		}
		if i == 0 || !once {
			time.Sleep(wait)
		}
	}
	if got != n {
		f.Errorf("%s: %d bytes, not %d", path, got, n)
	}
}

// The limit for the body of a request is not for an answer.
func TestClientPauses(t *testing.T) {
	with(t, func(l *times) { l.stall, l.send = 200*time.Millisecond, 10*time.Second })
	f := begin(t, "good", smallBuffer)
	f.until("rust")
	const size = 1 << 20
	file := filepath.Join(t.TempDir(), "x")
	if err := os.WriteFile(file, make([]byte, size), 0o644); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{"/file?path=" + file, fmt.Sprint("/much?n=", size)} {
		f.slowly(path, size, 16<<10, 1500*time.Millisecond, true)
		f.slowly(path, size, 256<<10, 500*time.Millisecond, false)
	}
}

// The limit is for a step, also when an answer goes on in big pieces.
func TestLongDownload(t *testing.T) {
	with(t, func(l *times) { l.send = 2 * time.Second })
	f := begin(t, "good", smallBuffer)
	f.until("rust")
	start := time.Now()
	f.slowly("/much?n=12582912", 12<<20, 256<<10, 125*time.Millisecond, false)
	if d := time.Since(start); d < 5*time.Second {
		t.Errorf("only %v", d)
	}
}

func smallBuffer(_ *Config, s *http.Server) {
	s.ConnContext = func(ctx context.Context, c net.Conn) context.Context {
		_ = c.(*net.TCPConn).SetWriteBuffer(8 << 10)
		return ctx
	}
}

// taker sees what the server would send without a copy.
type taker struct {
	*httptest.ResponseRecorder
	pieces []int64
}

func (w *taker) ReadFrom(from io.Reader) (int64, error) {
	if l, ok := from.(*io.LimitedReader); ok {
		if _, ok := l.R.(*os.File); ok {
			w.pieces = append(w.pieces, l.N)
		}
	}
	return io.Copy(w.ResponseRecorder, from)
}

func TestSendfile(t *testing.T) {
	f := good(t)
	file := filepath.Join(t.TempDir(), "x")
	if err := os.WriteFile(file, make([]byte, piece+10), 0o644); err != nil {
		t.Fatal(err)
	}
	w := &taker{ResponseRecorder: httptest.NewRecorder()}
	f.p.Route("files", nil)(w, httptest.NewRequest("GET", "/file?path="+file, nil))
	if w.Body.Len() != piece+10 || !slices.Equal(w.pieces, []int64{piece, 10}) {
		t.Errorf("%d bytes, pieces of the file itself %v", w.Body.Len(), w.pieces)
	}
}

// steps takes an answer and notes the sizes of the writes.
type steps struct {
	*httptest.ResponseRecorder
	big   int // size of the biggest
	early int // of those in the first MB
	n     int
	wait  func()
}

func (w *steps) Write(p []byte) (int, error) {
	if w.n < bigFrom {
		w.early = max(w.early, len(p))
	}
	w.n += len(p)
	w.big = max(w.big, len(p))
	if w.wait != nil {
		w.wait()
	}
	return w.ResponseRecorder.Write(p)
}

func (f *front) take(w http.ResponseWriter, path string) {
	f.p.Route("files", nil)(w, httptest.NewRequest("GET", path, nil))
}

func TestBigAnswerInBigPieces(t *testing.T) {
	f := good(t)
	for _, size := range []int{1000, bigFrom, 20<<20 + 5} {
		w := &steps{ResponseRecorder: httptest.NewRecorder()}
		f.take(w, fmt.Sprint("/much?n=", size))
		if w.Body.Len() != size || w.early > smallPiece || (w.big > smallPiece) != (size > bigFrom) || w.big > bigPiece {
			t.Errorf("%d: %d bytes, biggest piece %d, in the first MB %d", size, w.Body.Len(), w.big, w.early)
		}
		for i := 0; i+8 <= size; i += 128 << 10 {
			if n := binary.BigEndian.Uint64(w.Body.Bytes()[i:]); n != uint64(i>>17) {
				t.Fatalf("%d: wrong bytes at %d: %d", size, i, n)
			}
		}
	}
	if len(bigs) != 0 {
		t.Errorf("%d big pieces stay", len(bigs))
	}
}

func TestFourBigPieces(t *testing.T) {
	f := good(t)
	hold, most := make(chan struct{}), make(chan int, 10)
	var all sync.WaitGroup
	var far sync.WaitGroup
	far.Add(10)
	for range 10 {
		all.Go(func() {
			w := &steps{ResponseRecorder: httptest.NewRecorder()}
			once := sync.OnceFunc(func() { far.Done(); <-hold })
			w.wait = func() {
				if w.n > 5<<20 {
					once()
				}
			}
			f.take(w, "/much?n=10485760")
			if w.Body.Len() != 10<<20 {
				t.Errorf("%d bytes", w.Body.Len())
			}
			most <- w.big
		})
	}
	far.Wait() // all in the middle, also those without a big one
	if len(bigs) != 4 {
		t.Errorf("%d big pieces", len(bigs))
	}
	close(hold)
	all.Wait()
	close(most)
	if len(bigs) != 0 {
		t.Errorf("%d stay", len(bigs))
	}
}

// Broken in the middle by each side.
func TestBigPieceComesBack(t *testing.T) {
	f := good(t)
	pid := f.seen("GET", "/x", nil).Pid
	for _, end := range []string{"client", "part"} {
		a, err := http.Get(f.url + "/much?n=1000000000")
		if err != nil {
			t.Fatal(err)
		}
		io.CopyN(io.Discard, a.Body, 10<<20)
		eventually(t, "a big piece", func() bool { return len(bigs) == 1 })
		if end == "client" {
			a.Body.Close()
		} else {
			_ = syscall.Kill(pid, syscall.SIGKILL)
			if _, err := io.Copy(io.Discard, a.Body); err == nil {
				t.Error("a good end")
			}
			a.Body.Close()
		}
		eventually(t, end+": it is back", func() bool { return len(bigs) == 0 })
	}
}

// A slow source needs no big piece, and all still comes at once.
func TestDripsNeedNoBigPiece(t *testing.T) {
	f := good(t)
	a, err := http.Get(f.url + "/drips")
	if err != nil {
		t.Fatal(err)
	}
	defer a.Body.Close()
	if _, err := io.CopyN(io.Discard, a.Body, 4<<20); err != nil {
		t.Fatal(err)
	}
	b := make([]byte, 20)
	for i := range 10 {
		if _, err := io.ReadFull(a.Body, b); err != nil {
			t.Fatal(err)
		}
		at, _ := strconv.ParseInt(strings.TrimSpace(string(b)), 10, 64)
		if late := time.Since(time.Unix(0, at)); late > time.Second || i > 3 && len(bigs) != 0 {
			t.Errorf("%d after %v, %d big pieces", i, late, len(bigs))
		}
	}
}

// A stream that brings much and then nothing: the client has all of it.
func TestNothingIsHeldBack(t *testing.T) {
	f := good(t)
	c, r := f.raw("GET /drips?none=1 HTTP/1.1\r\nHost: x\r\n\r\n")
	a, err := http.ReadResponse(r, nil)
	if err != nil {
		t.Fatal(err)
	}
	_ = c.SetReadDeadline(time.Now().Add(5 * time.Second))
	if n, err := io.CopyN(io.Discard, a.Body, 4<<20); err != nil {
		t.Errorf("%d bytes, %v", n, err)
	}
}

func TestMemoryAfterBigAnswers(t *testing.T) {
	cmd, f := process(t)
	pid := cmd.Process.Pid
	four := func() {
		var all sync.WaitGroup
		for range 4 {
			all.Go(func() {
				a, err := http.Get(f.url + "/much?n=10485760")
				if err != nil {
					t.Error(err)
					return
				}
				defer a.Body.Close()
				if n, err := io.Copy(io.Discard, a.Body); n != 10<<20 {
					t.Errorf("%d bytes, %v", n, err)
				}
			})
		}
		all.Wait()
	}
	four()
	before := anon(pid)
	for range 40 { // pieces that stay would be over 20 MB
		four()
	}
	after := anon(pid)
	t.Logf("RssAnon %d kB -> %d kB", before, after)
	if after-before > 8<<10 { // seen: 5 MB, for the connections
		t.Error("big pieces stay")
	}
}

// ── limits and /ping ──────────────────────────────────────────────────────

// The other tests change them. These numbers are in the plan.
func TestRealLimits(t *testing.T) {
	want := times{
		ready: 5 * time.Second, pause: time.Second, ends: 5, within: 10 * time.Minute,
		silent: 10 * time.Second, ping: 5 * time.Second, still: 60 * time.Second, stall: 60 * time.Second,
		send: 5 * time.Minute, place: 10 * time.Second,
		idle: 10 * time.Second, comes: time.Second, fetched: 5 * time.Second, over: time.Second, wait: 3 * time.Second,
		held: [3]time.Duration{5 * time.Second, 10 * time.Second, 30 * time.Second}, told: time.Hour,
	}
	if limits != want {
		t.Errorf("%+v", limits)
	}
}

func pings(t *testing.T, name string, change func(*times)) *front {
	t.Helper()
	with(t, func(l *times) {
		l.silent, l.ping, l.pause = 200*time.Millisecond, 2*time.Second, 20*time.Millisecond
		if change != nil {
			change(l)
		}
	})
	f := begin(t, name, nil)
	f.until("rust")
	return f
}

func (f *front) async(method, path string) chan string {
	done := make(chan string, 1)
	go func() { c, a, _ := f.ask(method, path, nil); done <- fmt.Sprint(c, " ", strings.TrimSpace(a)) }()
	return done
}

// logged: one line with it.
func (f *front) logged(want string) {
	f.Helper()
	n := func() int {
		return len(slices.DeleteFunc(f.lines(), func(l string) bool { return !strings.Contains(l, want) }))
	}
	eventually(f.T, "log: "+want, func() bool { return n() > 0 })
	if n() != 1 {
		f.Errorf("log %q", f.lines())
	}
}

func TestHangsLater(t *testing.T) {
	f := pings(t, "good", nil)
	done := f.async("GET", "/wait")
	eventually(t, "3 pings", func() bool { return f.numbers()[4] >= 3 })
	pid := f.seen("GET", "/x", nil).Pid
	_ = syscall.Kill(pid, syscall.SIGSTOP)
	if a := <-done; a != "502 "+restarted {
		t.Error(a)
	}
	f.logged("hangs, /ping: ")
}

func TestHangsInAnAnswer(t *testing.T) {
	f := pings(t, "good", func(l *times) { l.silent, l.still = time.Hour, 200*time.Millisecond })
	if code, text, _ := f.ask("GET", "/begins", nil); code != 200 || !strings.HasPrefix(text, "broken") {
		t.Errorf("%d %q", code, text)
	}
	f.logged("hangs, /ping: ")
	f.until("rust")
	// quiet, but alive: asked again and again
	done := f.async("GET", "/begins?for=3s")
	eventually(t, "3 pings", func() bool { return f.numbers()[4] >= 3 })
	if a := <-done; a != "200 begun" {
		t.Error(a)
	}
	n := f.numbers()[4]
	time.Sleep(500 * time.Millisecond)
	if more := f.numbers()[4]; more != n {
		t.Errorf("%d pings while nobody asks", more-n)
	}
	f.logged("hangs, /ping: ")
}

func TestOnePingAtATime(t *testing.T) {
	f := pings(t, "slow ping", func(l *times) { l.silent, l.ping = 100*time.Millisecond, 10*time.Second })
	var all []chan string
	for range 20 {
		all = append(all, f.async("GET", "/wait?for=1500ms"))
	}
	for _, c := range all {
		if a := <-c; a != "200 done" {
			t.Error(a)
		}
	}
	if n := f.numbers(); n[4] < 2 || n[5] != 1 {
		t.Errorf("%d pings, %d at once", n[4], n[5])
	}
}

func TestBadPing(t *testing.T) {
	f := pings(t, "bad ping", nil)
	f.want("GET", "/wait", "", 502, restarted)
	f.logged("hangs, /ping: 500")
}

// The part has too many files open and cannot take a connection. That is no hang.
func TestPingNotTaken(t *testing.T) {
	f := pings(t, "drops ping", nil)
	pid := f.seen("GET", "/x", nil).Pid
	f.want("GET", "/wait?for=1500ms", "", 200, "done")
	if f.seen("GET", "/x", nil).Pid != pid {
		t.Error("a new part")
	}
}

func TestMostConnections(t *testing.T) {
	f := good(t)
	pid := f.seen("GET", "/x", nil).Pid
	before := openFiles(pid)
	stop, most := make(chan struct{}), make(chan int)
	go func() {
		n := 0
		for {
			n = max(n, openFiles(pid))
			select {
			case <-stop:
				most <- n
				return
			case <-time.After(5 * time.Millisecond):
			}
		}
	}()
	var all sync.WaitGroup
	for range 700 {
		all.Go(func() { f.want("POST", "/wait?for=300ms", "abc", 200, "done") })
	}
	all.Wait()
	close(stop)
	// more than mostConns: the part has not closed yet what we have closed. Without a limit: 700
	if n := <-most - before; n > mostConns+150 || n < 50 {
		t.Errorf("%d connections at once", n)
	}
	if len(f.lines()) != 0 {
		t.Errorf("log %q", f.lines())
	}
}

// A place is in use until the answer is read to its end, not only until it begins.
func TestSlowDownloadsKeepTheirPlace(t *testing.T) {
	with(t, func(l *times) { l.place = time.Second })
	f := good(t)
	var all []chan string
	for range 300 {
		all = append(all, f.async("GET", "/begins?for=8s"))
	}
	got := map[string]int{}
	for _, c := range all {
		got[<-c]++
	}
	want := map[string]int{"200 begun": mostConns, "503 Push Manager is busy. Try again in a moment.": 300 - mostConns}
	if !maps.Equal(got, want) {
		t.Errorf("%v", got)
	}
}

// All connections are in use: 503 after a while, and the part never sees the request.
func TestNoPlace(t *testing.T) {
	with(t, func(l *times) { l.place = 300 * time.Millisecond })
	f := good(t)
	r := f.p.ready
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	c := http.Client{Transport: &http.Transport{DisableKeepAlives: true}}
	var all sync.WaitGroup
	for range mostConns {
		in, _ := http.NewRequestWithContext(ctx, "GET", f.url+"/wait", nil)
		all.Go(func() {
			if a, err := c.Do(in); err == nil {
				a.Body.Close()
			}
		})
	}
	eventually(t, "all in use", func() bool { return len(r.places) == mostConns })
	empty := func() { t.Helper(); eventually(t, "all free", func() bool { return len(r.places) == 0 }) }
	const busy = "Push Manager is busy. Try again in a moment."
	start := time.Now()
	f.want("GET", "/cut", "", 503, busy)
	if d := time.Since(start); d < 300*time.Millisecond || d > 5*time.Second {
		t.Errorf("after %v", d)
	}
	f.want("POST", "/cut", "abc", 503, busy)
	w, in := f.raw("POST /cut HTTP/1.1\r\nHost: x\r\nContent-Length: 10100\r\n\r\n" + strings.Repeat("x", 10003))
	if code, text := read(in); code != 503 || text != busy {
		t.Errorf("%d %q", code, text)
	}
	_, _ = io.WriteString(w, strings.Repeat("x", 97))
	f.more("busy", w, in)
	cancel()
	all.Wait()
	empty()
	if n := f.numbers()[0]; n != 0 {
		t.Errorf("%d came to the part", n)
	}
	// every kind of end gives the place back
	file := filepath.Join(t.TempDir(), "x")
	_ = os.WriteFile(file, make([]byte, 1000), 0o644)
	for _, path := range []string{"/x", "/cut", "/half", "/headers", "/switch", "/nofile?n=x", "/file?path=" + file} {
		f.ask("GET", path, nil)
		f.ask("HEAD", path, nil)
		f.ask("POST", path, strings.NewReader("abc"))
	}
	empty()

	// who waits when the part ends gets Go's answer, also while others still hold their place.
	// Nobody waits for a client that left
	r.p.lim.place = time.Hour
	for range mostConns {
		r.places <- struct{}{}
	}
	gone, leave := context.WithCancel(context.Background())
	for _, c := range []struct {
		ctx  context.Context
		end  func()
		want error
	}{{gone, leave, context.Canceled}, {context.Background(), func() { r.stop("test") }, errNotSent}} {
		done := make(chan error, 1)
		go func() { done <- r.enter(c.ctx) }()
		time.Sleep(50 * time.Millisecond)
		c.end()
		select {
		case err := <-done:
			if err != c.want {
				t.Errorf("%v, not %v", err, c.want)
			}
		case <-time.After(5 * time.Second):
			t.Errorf("still waits, not %v", c.want)
		}
	}
}

// ── nothing stays ─────────────────────────────────────────────────────────

func TestIdleConnectionsEnd(t *testing.T) {
	with(t, func(l *times) { l.idle = 500 * time.Millisecond })
	f := good(t)
	pid := f.seen("GET", "/x", nil).Pid
	files, theirs := openFiles("self"), openFiles(pid)
	eventually(t, "closed", func() bool { return openFiles("self") < files && openFiles(pid) < theirs })
}

func TestStopClosesFiles(t *testing.T) {
	defer debug.SetGCPercent(debug.SetGCPercent(-1)) // it closes lost files too
	with(t, func(l *times) { l.fetched = time.Hour })
	f := good(t)
	file := filepath.Join(t.TempDir(), "x")
	if err := os.WriteFile(file, nil, 0o644); err != nil {
		t.Fatal(err)
	}
	f.ask("GET", "/file?unnamed=1&path="+file, nil)
	open := func() bool { return slices.Contains(links("self"), file) }
	eventually(t, "comes", open)
	_ = syscall.Kill(f.seen("GET", "/x", nil).Pid, syscall.SIGKILL)
	eventually(t, "closed", func() bool { return !open() })
}

// A part that cannot be killed at once (a drive that hangs) keeps its connections
// open. Here a child of it does that.
func TestStopClosesConnections(t *testing.T) {
	f := begin(t, "child", nil)
	f.until("rust")
	pid := f.seen("GET", "/x", nil).Pid
	done := f.async("GET", "/wait")
	eventually(t, "waits", func() bool { return f.numbers()[2] == 1 })
	start := time.Now()
	_ = syscall.Kill(pid, syscall.SIGKILL)
	if a := <-done; a != "502 "+restarted || time.Since(start) > 4*time.Second {
		t.Errorf("%s after %v", a, time.Since(start))
	}
}

func TestWaitForAFileEnds(t *testing.T) {
	with(t, func(l *times) { l.comes = 100 * time.Millisecond })
	f := good(t)
	r := f.p.ready
	waits := func() int { r.mu.Lock(); defer r.mu.Unlock(); return len(r.waiting) }
	if _, err := r.file(context.Background(), 1000); err == nil || waits() != 0 {
		t.Errorf("%v, %d wait", err, waits())
	}
	r.p.lim.comes = time.Hour
	for i, end := range []string{"client", "part"} {
		ctx, cancel := context.WithCancel(context.Background())
		done := make(chan error, 1)
		go func() { _, err := r.file(ctx, uint64(2000+i)); done <- err }()
		eventually(t, "waits", func() bool { return waits() == 1 })
		if end == "client" {
			cancel()
		} else {
			r.stop("test")
		}
		select {
		case err := <-done:
			if err == nil || waits() != 0 {
				t.Errorf("%s: %v, %d wait", end, err, waits())
			}
		case <-time.After(5 * time.Second):
			t.Errorf("%s has gone, it still waits", end)
		}
		cancel()
	}
}

// A timer would wake us when nobody asks.
func TestNoLimitStaysOnTheLink(t *testing.T) {
	with(t, func(l *times) { l.ping = 300 * time.Millisecond })
	f := good(t)
	f.want("GET", "/ping", "", 200, "ok")
	time.Sleep(600 * time.Millisecond)
	c, err := f.p.ready.link.SyscallConn()
	if err != nil {
		t.Fatal(err)
	}
	if err := c.Write(func(uintptr) bool { return true }); err != nil {
		t.Error(err)
	}
}
