package rustpart

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"net/http/httptrace"
	"net/http/httputil"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

// Between us and the part only: nobody outside can send or see them.
const (
	private       = "Push-Part-"
	fileHeader    = private + "File"
	batteryHeader = private + "Battery"
)

func (r *run) setProxy() {
	r.transport = &http.Transport{
		DialContext:         r.dial,
		DisableCompression:  true,
		MaxIdleConnsPerHost: 4,
		IdleConnTimeout:     10 * time.Second,
		// no body before the part wants it, so a client that asks first is not told to send
		// a big upload that is refused. The part never forgets: hyper answers when it reads
		ExpectContinueTimeout: 24 * time.Hour,
	}
	r.proxy = &httputil.ReverseProxy{
		Transport:      r,
		Rewrite:        r.rewrite,
		ModifyResponse: findFile,
		ErrorHandler:   func(w http.ResponseWriter, _ *http.Request, err error) { w.(*answer).fail(err) },
		BufferPool:     buffers{},
		ErrorLog:       log.New(lines(r.p.c.Logf), "parts: ", 0),
	}
}

func (r *run) RoundTrip(out *http.Request) (*http.Response, error) {
	defer r.watch()()
	b, _ := out.Body.(*body)
	if b == nil {
		return r.transport.RoundTrip(out)
	}
	// Transport gives an error only when nobody reads the body any more. So a client that
	// waits would hold up the news that the part has ended
	var used atomic.Pointer[conn]
	out = out.WithContext(httptrace.WithClientTrace(out.Context(), &httptrace.ClientTrace{
		GotConn: func(i httptrace.GotConnInfo) {
			if c, ok := i.Conn.(*conn); ok {
				used.Store(c)
				c.sends(b)
			}
		},
	}))
	res, err := r.transport.RoundTrip(out)
	if c := used.Load(); c != nil {
		c.sends(nil)
	}
	if !errors.Is(err, errNotSent) { // else own reads it
		b.halt() // answered before the end of the body: refused
	}
	return res, err
}

func (r *run) rewrite(q *httputil.ProxyRequest) {
	out := q.Out
	out.URL.Scheme, out.URL.Host = "http", "part"
	out.URL.RawQuery = plainQuery(q.In.URL.RawQuery) // else bad escapes are thrown out
	out.Trailer = nil
	for name := range out.Header {
		if isPrivate(name) {
			delete(out.Header, name)
		}
	}
	// Transport sends some requests again when a connection breaks, and here also a GET deletes.
	// Not with these: a body that is not empty for sure, no key
	switch out.Method {
	case http.MethodGet, http.MethodHead, http.MethodOptions, http.MethodTrace:
		if out.Body == nil {
			out.Body = nothing{}
		}
	}
	out.Header.Del("Idempotency-Key")
	out.Header.Del("X-Idempotency-Key")
	if out.URL.Path == "/api/stats" && r.p.c.Battery != nil {
		if percent, status, ok := r.p.c.Battery(); ok {
			out.Header.Set(batteryHeader, fmt.Sprintf("%d;%s", percent, status))
		}
	}
}

// nothing: an empty body.
type nothing struct{}

func (nothing) Read([]byte) (int, error) { return 0, io.EOF }
func (nothing) Close() error             { return nil }

func isPrivate(name string) bool {
	return len(name) >= len(private) && strings.EqualFold(name[:len(private)], private)
}

// plainQuery: Go takes some characters that the part refuses or cuts at.
func plainQuery(q string) string {
	bad := func(c byte) bool { return c <= ' ' || c >= 0x7f || c == '"' || c == '#' || c == '<' || c == '>' }
	n := 0
	for i := range len(q) {
		if bad(q[i]) {
			n++
		}
	}
	if n == 0 {
		return q
	}
	b := make([]byte, 0, len(q)+2*n)
	for i := range len(q) {
		if bad(q[i]) {
			b = fmt.Appendf(b, "%%%02X", q[i])
		} else {
			b = append(b, q[i])
		}
	}
	return string(b)
}

// answer stands between ReverseProxy and the client: time limits, and headers
// that take the place of ours in front, as with a handler here.
type answer struct {
	http.ResponseWriter
	r      *http.Request
	run    *run
	own    http.HandlerFunc
	body   *body // nil: none
	header http.Header
	rc     *http.ResponseController
	moved  time.Time
}

func (r *run) serve(w http.ResponseWriter, in *http.Request, own http.HandlerFunc) {
	a := &answer{ResponseWriter: w, r: in, run: r, own: own, header: http.Header{}, rc: http.NewResponseController(w)}
	pass := in.WithContext(in.Context())
	if in.ContentLength != 0 && in.Body != nil {
		a.body = &body{from: in.Body, rc: a.rc, stall: r.p.lim.stall, over: make(chan struct{})}
		defer a.body.release()
		// halt makes the server think that the client has gone
		ctx, cancel := context.WithCancel(context.WithoutCancel(in.Context()))
		defer cancel()
		defer context.AfterFunc(in.Context(), func() {
			if _, stopped, _ := a.body.look(); !stopped {
				cancel()
			}
		})()
		pass = in.WithContext(ctx)
		pass.Body = a.body
	}
	if in.Header.Get("Upgrade") != "" { // nobody here knows one. curl --http2 asks
		pass.Header = in.Header.Clone()
		pass.Header.Del("Upgrade")
	}
	r.proxy.ServeHTTP(a, pass)
}

func (a *answer) Header() http.Header         { return a.header }
func (a *answer) Unwrap() http.ResponseWriter { return a.ResponseWriter }

func (a *answer) WriteHeader(code int) {
	if code < 200 {
		return // 100: the server sends it when we read the body
	}
	a.move()
	a.copyHeader()
	a.ResponseWriter.WriteHeader(code)
}

func (a *answer) copyHeader() {
	to := a.ResponseWriter.Header()
	for name, v := range a.header {
		if !isPrivate(name) {
			to[name] = v
		}
	}
}

func (a *answer) Write(p []byte) (int, error) {
	a.move()
	return a.ResponseWriter.Write(p)
}

// move: the server's limit counts from the start of the request.
func (a *answer) move() {
	if now := time.Now(); now.Sub(a.moved) > a.run.p.lim.stall/20 {
		a.moved = now
		_ = a.rc.SetWriteDeadline(now.Add(a.run.p.lim.stall))
	}
}

// fail: ReverseProxy has no answer for the client. Nothing is sent yet.
func (a *answer) fail(err error) {
	var file *fileAnswer
	used, stopped, cut := a.body.look()
	switch {
	case errors.As(err, &file):
		a.sendFile(file)
		return
	case errors.Is(err, errNotSent) && a.own != nil && !used:
		a.own(a.ResponseWriter, a.r)
		return
	case cut != nil:
		a.move()
		http.Error(a.ResponseWriter, fmt.Sprintf("The request was cut off: %v", cut), http.StatusBadRequest)
		return
	case !stopped && a.r.Context().Err() != nil:
		return // client is gone
	}
	soon := time.NewTimer(200 * time.Millisecond)
	defer soon.Stop()
	select {
	case <-a.run.end: // its end comes to the log
	case <-soon.C:
		a.run.p.c.Logf("parts: %s %s: %v", a.r.Method, a.r.URL.Path, err)
	}
	a.move()
	http.Error(a.ResponseWriter, "Push Manager restarted this part. Try again.", http.StatusBadGateway)
}

// fileAnswer: the part has opened and checked a file, we send it (sendfile).
type fileAnswer struct {
	n      uint64
	header http.Header
}

func (*fileAnswer) Error() string { return "answer is a file" }

func findFile(res *http.Response) error {
	v := res.Header.Get(fileHeader)
	if v == "" {
		return nil
	}
	n, err := strconv.ParseUint(v, 10, 64)
	if err != nil {
		return fmt.Errorf("%s: %.40q", fileHeader, v)
	}
	return &fileAnswer{n, res.Header}
}

func (a *answer) sendFile(from *fileAnswer) {
	f, err := a.run.file(a.r.Context(), from.n)
	if err != nil {
		a.fail(err)
		return
	}
	defer f.Close()
	st, err := f.Stat()
	if err != nil {
		a.fail(err)
		return
	}
	a.header = from.header
	a.header.Del("Content-Length") // of the empty answer
	a.header.Del("Date")
	a.copyHeader()
	http.ServeContent(slow{a}, a.r, fileName(a.header), st.ModTime(), f)
}

// fileName: ServeContent takes the type from its end. Names are not escaped in
// this header, so no parser for it.
func fileName(h http.Header) string {
	_, name, _ := strings.Cut(h.Get("Content-Disposition"), `filename="`)
	return strings.TrimSuffix(name, `"`)
}

// slow sends in pieces, so that a big file has no limit but each piece has.
type slow struct{ a *answer }

const piece = 256 << 10

func (s slow) Header() http.Header         { return s.a.ResponseWriter.Header() }
func (s slow) WriteHeader(code int)        { s.a.move(); s.a.ResponseWriter.WriteHeader(code) }
func (s slow) Write(p []byte) (int, error) { return s.a.Write(p) }

func (s slow) ReadFrom(from io.Reader) (n int64, err error) {
	left := int64(-1)
	lr, limited := from.(*io.LimitedReader)
	if limited { // sendfile needs the file itself below one limit
		from, left = lr.R, lr.N
	}
	for left != 0 {
		part := &io.LimitedReader{R: from, N: piece}
		if left > 0 {
			part.N = min(left, piece)
		}
		want := part.N
		s.a.move()
		done, err := io.Copy(s.a.ResponseWriter, part)
		n += done
		if limited {
			left -= done
			lr.N = left
		}
		if err != nil || done < want {
			return n, err
		}
	}
	return n, nil
}

// body: a client may send as long as it needs, but not stop.
type body struct {
	from  io.ReadCloser
	rc    *http.ResponseController
	stall time.Duration

	mu      sync.Mutex
	moved   time.Time
	used    bool
	eof     bool
	err     error         // of the client
	reading chan struct{} // closed when the Read that runs now is back
	halted  bool
	stopped bool          // a Read, by us. The server thinks that the client has gone
	over    chan struct{} // closed: Read may give an error
	halting sync.Mutex
}

var errHalted = errors.New("the rest of the body is not needed")

func (b *body) Read(p []byte) (int, error) {
	b.mu.Lock()
	if b.halted {
		b.mu.Unlock()
		<-b.over
		return 0, errHalted
	}
	b.used = true
	back := make(chan struct{})
	b.reading = back
	if now := time.Now(); now.Sub(b.moved) > b.stall/20 {
		b.moved = now
		_ = b.rc.SetReadDeadline(now.Add(b.stall))
	}
	b.mu.Unlock()
	n, err := b.from.Read(p)
	b.mu.Lock()
	b.reading = nil
	close(back)
	if b.halted {
		b.mu.Unlock()
		<-b.over
		return 0, errHalted
	}
	defer b.mu.Unlock()
	switch {
	case err == io.EOF: // no limit from here: the server takes it away
		b.eof = true
	case err != nil:
		b.err = err
	}
	return n, err
}

// Close: the server closes the real one, after our answer.
func (b *body) Close() error { return nil }

// halt: read nothing more from the client. Without it our answer would wait for
// a Read that waits for the client. The one who reads here does not hear of it
// before release: Transport would break the answer off.
func (b *body) halt() {
	if b == nil {
		return
	}
	b.halting.Lock() // the second one waits too: our answer needs the end of it
	defer b.halting.Unlock()
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.halted {
		return
	}
	b.halted = true
	if b.eof || b.err != nil {
		return
	}
	if back := b.reading; back != nil {
		b.stopped = true
		_ = b.rc.SetReadDeadline(time.Now())
		b.mu.Unlock()
		<-back
		b.mu.Lock()
	}
	_ = b.rc.SetReadDeadline(time.Now().Add(b.stall / 12)) // for the server: it reads a small rest
}

func (b *body) release() {
	b.mu.Lock()
	defer b.mu.Unlock()
	select {
	case <-b.over:
	default:
		close(b.over)
	}
}

// look: did anybody read, did we stop a Read, did the client fail.
func (b *body) look() (used, stopped bool, err error) {
	if b == nil {
		return false, false, nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.used, b.stopped, b.err
}

var pool = sync.Pool{New: func() any { return new([32 << 10]byte) }}

type buffers struct{}

func (buffers) Get() []byte  { return pool.Get().(*[32 << 10]byte)[:] }
func (buffers) Put(b []byte) { pool.Put((*[32 << 10]byte)(b)) }

// lines: an io.Writer for a log function.
type lines func(string, ...any)

func (l lines) Write(p []byte) (int, error) {
	l("%s", strings.TrimSpace(string(p)))
	return len(p), nil
}
