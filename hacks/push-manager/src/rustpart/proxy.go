package rustpart

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"net/http/httptrace"
	"net/http/httputil"
	"os"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

// Between us and the part only: nobody outside can send or see them.
const (
	private       = "Push-Part-"
	fileHeader    = private + "File"
	batteryHeader = private + "Battery"
)

// mostConns: requests at the part at once, the rest waits. It may have 1,024 files open, and an upload has some.
const mostConns = 256

// smallBody: up to here a body goes with its request, on a connection that is used again. A new one, and
// the question for the body, cost as much as the upload of a small file. It must be here within atOnce:
// else it goes as a big one, and the part can refuse it without waiting for the client.
const (
	smallBody = 64 << 10
	atOnce    = 100 * time.Millisecond
)

func (r *run) setProxy() {
	r.transport = &http.Transport{
		DialContext:         r.dial,
		DisableCompression:  true,
		MaxIdleConnsPerHost: 4,
		IdleConnTimeout:     r.p.lim.idle,
		WriteBufferSize:     32 << 10, // most small bodies go with their header
		// no body before the part wants it, see RoundTrip. It never forgets: hyper answers
		// when it reads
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
	if err := r.enter(out.Context()); err != nil {
		if b, ok := out.Body.(*body); ok && errors.Is(err, errBusy) {
			b.halt()
		}
		return nil, err
	}
	res, err := r.begin(out)
	if err != nil {
		<-r.places
		return nil, err
	}
	res.Body = &watched{ReadCloser: res.Body, r: r}
	if res.StatusCode == http.StatusSwitchingProtocols { // nobody asked, and ReverseProxy would not close it
		res.Body.Close()
		return nil, errors.New("the part answers 101")
	}
	out.Context().Value(answerKey{}).(*answer).from = res.Body
	return res, nil
}

var errBusy = errors.New("all connections to the part are in use")

// enter waits for a place at the part. Not in Transport: it has no limit for that.
func (r *run) enter(ctx context.Context) error {
	select {
	case r.places <- struct{}{}:
		return nil
	default:
	}
	late := time.NewTimer(r.p.lim.place)
	defer late.Stop()
	select {
	case r.places <- struct{}{}:
		return nil
	case <-late.C:
		return errBusy
	case <-r.end:
		return errNotSent
	case <-ctx.Done():
		return ctx.Err()
	}
}

// watched: the body of an answer. The part can hang in the middle of it too.
// Its end gives the place back.
type watched struct {
	io.ReadCloser
	r    *run
	once sync.Once
}

func (w *watched) Close() error {
	defer w.once.Do(func() { <-w.r.places })
	return w.ReadCloser.Close()
}

func (w *watched) Read(p []byte) (int, error) {
	defer w.r.watch(w.r.p.lim.still)()
	return w.ReadCloser.Read(p)
}

func (r *run) begin(out *http.Request) (*http.Response, error) {
	b, _ := out.Body.(*body)
	if b != nil && out.ContentLength > 0 && out.ContentLength <= smallBody {
		e := newEarly(b, out.ContentLength)
		if whole := e.whole(); whole != nil {
			out.Context().Value(answerKey{}).(*answer).whole = whole
			again := func() (io.ReadCloser, error) { return io.NopCloser(bytes.NewReader(whole)), nil }
			out.Body, _ = again()
			// If the part has just closed this connection, it goes again on another one. Not with
			// these: Transport sends them again also when the part has seen them, see rewrite
			if !sentAgain(out.Method) {
				out.GetBody = again
			}
			out.Header.Del("Expect") // of the client: it has sent all
			b = nil
		} else {
			out.Body = e
		}
	}
	defer r.watch(r.p.lim.silent)()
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
	// The part asks for the body when it reads it. So nothing is on its way when it refuses at
	// once, and the client's connection stays whole. Not used again: hyper closes a connection
	// with a rest, and the next request could be on it already
	out.Header.Set("Expect", "100-continue")
	out.Close = true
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
	if out.Body == nil && sentAgain(out.Method) {
		out.Body = nothing{}
	}
	out.Header.Del("Idempotency-Key")
	out.Header.Del("X-Idempotency-Key")
	if out.URL.Path == "/api/stats" && r.p.c.Battery != nil {
		if percent, status, ok := r.p.c.Battery(); ok {
			out.Header.Set(batteryHeader, fmt.Sprintf("%d;%s", percent, status))
		}
	}
}

// sentAgain: Transport may send these twice when it can have the body again, or there is none.
func sentAgain(method string) bool {
	switch method {
	case "", http.MethodGet, http.MethodHead, http.MethodOptions, http.MethodTrace:
		return true
	}
	return false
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
	ctx    context.Context // ends when the client is gone. Not that of r: see body
	run    *run
	own    http.HandlerFunc
	body   *body  // nil: none
	whole  []byte // a small body, read already
	header http.Header
	rc     *http.ResponseController
	from   io.Reader // body of the part's answer
	sent   int64
}

// answerKey: where RoundTrip finds the answer of its request.
type answerKey struct{}

func (r *run) serve(w http.ResponseWriter, in *http.Request, own http.HandlerFunc) {
	if in.Context().Err() != nil {
		panic(http.ErrAbortHandler) // see fail
	}
	a := &answer{ResponseWriter: w, r: in, ctx: in.Context(), run: r, own: own, header: http.Header{}, rc: http.NewResponseController(w)}
	// for what the server still has to write
	defer a.move()
	pass := in.WithContext(context.WithValue(in.Context(), answerKey{}, a))
	if in.ContentLength != 0 && in.Body != nil {
		a.body = &body{from: in.Body, rc: a.rc, stall: r.p.lim.stall, over: make(chan struct{})}
		defer a.body.release()
		// After any error of a Read, also the one that halt makes, the server thinks that the
		// client has gone: this context ends, and that of each later request on the connection.
		// So the connection must end too, see last
		ctx, cancel := context.WithCancel(context.WithoutCancel(pass.Context()))
		defer cancel()
		defer context.AfterFunc(in.Context(), func() {
			if a.body.gone() {
				cancel()
			}
		})()
		a.ctx = ctx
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
	a.copyHeader()
	a.ResponseWriter.WriteHeader(code)
}

// last: a connection with a rest of a body takes no other request.
func (a *answer) last() {
	if a.body != nil && !a.body.ended() {
		a.ResponseWriter.Header().Set("Connection", "close")
	}
}

func (a *answer) copyHeader() {
	to := a.ResponseWriter.Header()
	for name, v := range a.header {
		if !isPrivate(name) {
			to[name] = v
		}
	}
	a.last()
}

func (a *answer) Write(p []byte) (int, error) {
	a.move()
	n, err := a.ResponseWriter.Write(p)
	if a.sent += int64(n); err == nil && a.sent > bigFrom && len(p) == smallPiece {
		err = a.fast()
	}
	return n, err
}

// Pieces in which an answer goes through us. Big ones cost less processor time, but 256 of them
// at once would be 128 MB. So only a few, and only for answers that have shown that they are big.
const (
	smallPiece = 32 << 10
	bigPiece   = 512 << 10
	bigFrom    = 1 << 20
)

// bigs: one in it for each big piece in use.
var bigs = make(chan struct{}, 4)

// fast passes on what comes, in big pieces, as long as it comes fast. The first
// error of from comes again at the next Read: ReverseProxy sees it.
func (a *answer) fast() error {
	select {
	case bigs <- struct{}{}:
		defer func() { <-bigs }()
	default:
		return nil
	}
	// not from Go's memory: that would keep it for minutes
	p, err := syscall.Mmap(-1, 0, bigPiece, syscall.PROT_READ|syscall.PROT_WRITE, syscall.MAP_ANON|syscall.MAP_PRIVATE)
	if err != nil {
		return nil
	}
	defer syscall.Munmap(p)
	for {
		n, end := a.from.Read(p)
		if n > 0 {
			a.move()
			if _, err := a.ResponseWriter.Write(p[:n]); err != nil {
				return err
			}
		}
		if end != nil {
			return nil
		}
		// no flush before: the server keeps back only what is below 4 KB. ReverseProxy flushes
		// after us, if it is a stream
		if n < smallPiece {
			return nil
		}
	}
}

// move: the server's limit counts from the start of the request. Here each step has its own.
func (a *answer) move() {
	_ = a.rc.SetWriteDeadline(time.Now().Add(a.run.p.lim.send))
}

// fail: ReverseProxy has no answer for the client. Nothing is sent yet. To return
// without an answer is wrong: the server makes a 200 of it.
func (a *answer) fail(err error) {
	var file *fileAnswer
	used, cut := a.body.look()
	switch {
	case errors.As(err, &file):
		a.sendFile(file)
		return
	case errors.Is(err, errNotSent) && a.own != nil && (!used || a.whole != nil):
		in := a.r
		if a.whole != nil {
			in = in.WithContext(in.Context())
			in.Body = io.NopCloser(bytes.NewReader(a.whole))
		}
		a.own(a.ResponseWriter, in)
		return
	case cut != nil:
		a.last()
		http.Error(a.ResponseWriter, fmt.Sprintf("The request was cut off: %v", cut), http.StatusBadRequest)
		return
	case errors.Is(err, errBusy):
		a.last()
		http.Error(a.ResponseWriter, "Push Manager is busy. Try again in a moment.", http.StatusServiceUnavailable)
		return
	case a.ctx.Err() != nil: // client is gone. If not: it must see that this is no answer
		panic(http.ErrAbortHandler)
	}
	// a part that ends closes its connections first, up to 0.8 s before (END_WAIT in web.rs)
	late := time.NewTimer(a.run.p.lim.over)
	defer late.Stop()
	select {
	case <-a.run.end:
	case <-late.C:
	case <-a.ctx.Done():
		panic(http.ErrAbortHandler)
	}
	if errors.Is(err, errNotSent) && !used && a.run.over() {
		a.last()
		away(a.ResponseWriter)
		return
	}
	text := "Push Manager restarted this part. Try again."
	if !a.run.over() { // else its end comes to the log
		a.run.p.c.Logf("parts: %s %s: %v", a.r.Method, a.r.URL.Path, err)
		// it lives: a ZIP that breaks off before its first byte, for one
		text = "The answer broke off before it began. Push Manager's log says why."
	}
	a.last()
	http.Error(a.ResponseWriter, text, http.StatusBadGateway)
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
	f, err := a.run.file(a.ctx, from.n)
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

// slow sends in pieces, so that the limit is for a piece and not for the file.
// A piece may take longer, as long as some of it goes out.
type slow struct{ a *answer }

const piece = 256 << 10

func (s slow) Header() http.Header         { return s.a.ResponseWriter.Header() }
func (s slow) WriteHeader(code int)        { s.a.ResponseWriter.WriteHeader(code) }
func (s slow) Write(p []byte) (int, error) { return s.a.Write(p) }

func (s slow) ReadFrom(from io.Reader) (n int64, err error) {
	left := int64(-1)
	lr, limited := from.(*io.LimitedReader)
	if limited { // sendfile needs the file itself below one limit
		from, left = lr.R, lr.N
	}
	s.a.move()
	if err := s.a.rc.Flush(); err != nil && !errors.Is(err, errors.ErrUnsupported) {
		return 0, err // here: the server's ReadFrom goes on without the header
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
		if errors.Is(err, os.ErrDeadlineExceeded) && done > 0 {
			continue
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
	if b.eof { // Transport asks again. A limit now would hit the server's own Read
		b.mu.Unlock()
		return 0, io.EOF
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

// look: did anybody read, did the client fail.
func (b *body) look() (used bool, err error) {
	if b == nil {
		return false, nil
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.used, b.err
}

// early reads a small body before somebody asks for it.
type early struct {
	mu   sync.Mutex
	more sync.Cond
	p    []byte
	n    int // read
	sent int
	err  error
	end  chan struct{} // closed: err is there
}

func newEarly(b *body, size int64) *early {
	e := &early{p: make([]byte, size+1), end: make(chan struct{})} // one more, to see the end
	e.more.L = &e.mu
	go func() {
		defer close(e.end)
		for e.err == nil {
			n, err := b.Read(e.p[e.n:])
			e.mu.Lock()
			e.n, e.err = e.n+n, err
			e.more.Broadcast()
			e.mu.Unlock()
		}
	}()
	return e
}

// whole: nil if it is not here soon, or broken. Then Read gives what comes, and the error.
func (e *early) whole() []byte {
	late := time.NewTimer(atOnce)
	defer late.Stop()
	select {
	case <-e.end:
		if e.err == io.EOF && e.n == len(e.p)-1 {
			return e.p[:e.n]
		}
	case <-late.C:
	}
	return nil
}

func (e *early) Read(p []byte) (int, error) {
	e.mu.Lock()
	defer e.mu.Unlock()
	for e.sent == e.n && e.err == nil {
		e.more.Wait()
	}
	n := copy(p, e.p[e.sent:e.n])
	if e.sent += n; n > 0 {
		return n, nil
	}
	return 0, e.err
}

func (e *early) Close() error { return nil }

func (b *body) ended() bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.eof
}

// gone: the server says that the client has gone. Not if halt did it. A Read that
// failed comes back first: it has the reason.
func (b *body) gone() bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	if back := b.reading; back != nil {
		b.mu.Unlock()
		<-back
		b.mu.Lock()
	}
	return !b.stopped
}

var pool = sync.Pool{New: func() any { return new([smallPiece]byte) }}

type buffers struct{}

func (buffers) Get() []byte  { return pool.Get().(*[smallPiece]byte)[:] }
func (buffers) Put(b []byte) { pool.Put((*[smallPiece]byte)(b)) }

// lines: an io.Writer for a log function.
type lines func(string, ...any)

func (l lines) Write(p []byte) (int, error) {
	l("%s", strings.TrimSpace(string(p)))
	return len(p), nil
}
