package rustpart

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httputil"
	"os"
	"os/exec"
	"strconv"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

const mostMessage = 64 << 10

var errCut = errors.New("too long, or too many descriptors")

// run is one start of the part, up to its end.
type run struct {
	p         *Part
	cmd       *exec.Cmd
	link      *net.UnixConn
	transport *http.Transport
	proxy     *httputil.ReverseProxy
	places    chan struct{} // one in it for each request at the part
	names     chan []string // from "ready"
	end       chan struct{} // closed by stop
	once      sync.Once
	why       string            // set by stop
	work      chan func()       // from listen, one after the other: what can take long. turns is only for them
	turns     map[uint64]string // that the part has, by number: what for

	sending sync.Mutex

	mu      sync.Mutex
	pinging bool
	conns   map[*conn]struct{}
	files   map[uint64]*handed
	waiting map[uint64]chan *os.File
}

// handed: a file from the part that no answer has named yet.
type handed struct {
	*os.File
	old *time.Timer
}

func newRun(p *Part, cmd *exec.Cmd, link *net.UnixConn) *run {
	r := &run{
		p: p, cmd: cmd, link: link,
		places: make(chan struct{}, mostConns),
		names:  make(chan []string, 1),
		end:    make(chan struct{}),
		work:   make(chan func(), 100),
		turns:  map[uint64]string{},
		conns:  map[*conn]struct{}{}, files: map[uint64]*handed{}, waiting: map[uint64]chan *os.File{},
	}
	r.setProxy()
	return r
}

// stop: nobody gets this part any more, and all that waits for it ends. The
// first reason counts. The process can need a moment more.
func (r *run) stop(why string) {
	r.once.Do(func() {
		r.why = why
		close(r.end)
		r.p.mu.Lock()
		if r.p.ready == r {
			r.p.change(starting, nil)
		}
		r.p.mu.Unlock()
		_ = r.cmd.Process.Kill()
		r.link.Close()
		r.transport.CloseIdleConnections()
		r.mu.Lock()
		defer r.mu.Unlock()
		for c := range r.conns {
			c.Conn.Close()
		}
		for n, f := range r.files {
			f.old.Stop()
			f.Close()
			delete(r.files, n)
		}
	})
}

func (r *run) over() bool {
	select {
	case <-r.end:
		return true
	default:
		return false
	}
}

// lost: stop, because the link does not work. Most often the part has ended.
func (r *run) lost(err error) {
	if closed(err) {
		r.stop("ended")
	}
	r.stop(fmt.Sprintf("control link: %v", err))
}

// closed: by the other side.
func closed(err error) bool {
	return errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) ||
		errors.Is(err, syscall.ECONNRESET) || errors.Is(err, syscall.EPIPE)
}

// send waits when the link is full. With an error the part hangs or is gone.
func (r *run) send(message any, with *os.File) error {
	text, err := json.Marshal(message)
	if err == nil && len(text) > mostMessage {
		err = errors.New("message too long")
	}
	if err != nil {
		return err
	}
	r.sending.Lock()
	defer r.sending.Unlock()
	if r.over() {
		return net.ErrClosed
	}
	_ = r.link.SetWriteDeadline(time.Now().Add(r.p.lim.ping))
	err = sendWith(r.link, text, with)
	_ = r.link.SetWriteDeadline(time.Time{}) // no timer stays
	return err
}

// listen reads messages until the end. Always: the part waits when the link is full.
func (r *run) listen() {
	space := make([]byte, mostMessage)
	for {
		n, with, err := receive(r.link, space)
		switch {
		case err == nil:
			err = r.take(space[:n], with)
		case !errors.Is(err, errCut):
			closeAll(with)
			r.lost(err)
			return
		}
		if err != nil {
			closeAll(with)
			r.p.c.Logf("parts: message ignored: %v", err)
		}
	}
}

func closeAll(files []*os.File) {
	for _, f := range files {
		f.Close()
	}
}

// take: with an error the caller closes the files.
func (r *run) take(text []byte, with []*os.File) error {
	var m map[string]json.RawMessage
	if err := json.Unmarshal(text, &m); err != nil || len(m) != 1 {
		return errors.New("not a JSON object with one key")
	}
	for key, value := range m {
		switch {
		case key == "ready" && len(with) == 0:
			var names []string
			if err := json.Unmarshal(value, &names); err != nil {
				return errors.New("ready: no list of names")
			}
			select {
			case r.names <- names:
			default:
				return errors.New("ready a second time")
			}
		case key == "file" && len(with) == 1:
			var n uint64
			if err := json.Unmarshal(value, &n); err != nil || n == 0 {
				return errors.New("file: no number")
			}
			return r.keepFile(n, with[0])
		case key == "turn" && len(with) == 0:
			var t struct {
				N  uint64 `json:"n"`
				Do string `json:"do"`
			}
			if err := json.Unmarshal(value, &t); err != nil || t.N == 0 {
				return errors.New("turn: no number")
			}
			r.later(func() { r.giveTurn(t.N, t.Do) })
		case key == "turn_over" && len(with) == 0:
			var t struct {
				N uint64 `json:"n"`
			}
			if err := json.Unmarshal(value, &t); err != nil || t.N == 0 {
				return errors.New("turn_over: no number")
			}
			r.later(func() {
				do, ok := r.turns[t.N]
				if !ok {
					r.p.c.Logf("parts: message ignored: turn_over %d, it does not have this turn", t.N)
					return
				}
				delete(r.turns, t.N)
				r.p.turnOver(do, false)
			})
		case key == "newest" && len(with) == 0:
			var names []string
			if err := json.Unmarshal(value, &names); err != nil {
				return errors.New("newest: no list of names")
			}
			if r.p.c.Newest != nil {
				r.later(func() { r.p.c.Newest(names) })
			}
		case key == "update" && len(with) == 0:
			var u Update
			if err := json.Unmarshal(value, &u); err != nil {
				return errors.New("update: bad fields")
			}
			if r.p.c.Update != nil {
				r.p.c.Update(u) // does not wait
			}
		case key == "show" && len(with) == 0:
			var s struct {
				Lines   []Line `json:"lines"`
				Seconds int    `json:"seconds"`
			}
			if err := json.Unmarshal(value, &s); err != nil || (len(s.Lines) == 0) != (s.Seconds < 1) {
				return errors.New("show: lines without seconds, or seconds without lines")
			}
			if r.p.c.Show != nil {
				r.p.c.Show(s.Lines, time.Duration(s.Seconds)*time.Second) // does not wait
			}
		case key == "fetch" && len(with) == 1:
			var f struct {
				N    uint64 `json:"n"`
				URL  string `json:"url"`
				Size int64  `json:"size"`
			}
			if err := json.Unmarshal(value, &f); err != nil || f.N == 0 || f.Size < 0 {
				return errors.New("fetch: no number or no size")
			}
			go r.fetch(f.N, f.URL, f.Size, with[0])
		case key == "ask" && len(with) == 1:
			go r.answer(with[0])
		default:
			return fmt.Errorf("%.40q with %d descriptors is not known", key, len(with))
		}
	}
	return nil
}

// later: the link must be read on.
func (r *run) later(do func()) {
	select {
	case r.work <- do:
	default:
		r.stop("asks for too much at once")
	}
}

// giveTurn asks our side if the part may begin. Without an answer in 5 s the part gives a late yes back.
func (r *run) giveTurn(n uint64, do string) {
	if r.over() {
		return
	}
	refused := "Push Manager is busy. Try again in a moment."
	if r.p.c.Turn != nil {
		refused = r.p.c.Turn(do)
	}
	if refused == "" {
		r.turns[n] = do
	}
	r.tell("turn", struct {
		N       uint64 `json:"n"`
		Refused string `json:"refused"`
	}{n, refused})
}

func (r *run) tell(key string, value any) {
	if err := r.send(map[string]any{key: value}, nil); err != nil && !r.over() {
		r.lost(err)
	}
}

var errStopped = errors.New("stopped")

// fetch downloads for the part, into its socket. It never writes to it: anything we read, also the
// end, means that it needs no more.
func (r *run) fetch(n uint64, url string, size int64, socket *os.File) {
	conn, err := net.FileConn(socket)
	socket.Close()
	if to, ok := conn.(*net.UnixConn); ok {
		ctx, cancel := context.WithCancelCause(context.Background())
		go func() {
			_, _ = to.Read(make([]byte, 1))
			cancel(errStopped)
		}()
		go func() {
			select {
			case <-r.end:
				cancel(errStopped)
				to.Close() // else a write to a part that hangs stays
			case <-ctx.Done():
			}
		}()
		err = errors.New("Push Manager cannot download")
		if r.p.c.Fetch != nil {
			err = r.p.c.Fetch(ctx, url, size, to)
		}
		if err != nil && ctx.Err() != nil {
			err = context.Cause(ctx)
		}
		// before the word: the part trusts it, and waits for the end first. Close alone closes only
		// when the Read above has come back
		_ = to.CloseWrite()
		to.Close()
		cancel(nil)
	} else if err == nil {
		conn.Close()
		err = errors.New("not a unix socket")
	}
	why := ""
	if err != nil {
		why = fmt.Sprintf("%.1000s", err)
	}
	r.tell("fetched", struct {
		N     uint64 `json:"n"`
		Error string `json:"error"`
	}{n, why})
}

// answer: the part asks one of our routes, over its socket. One request and one answer, then it closes.
// Our routes are all routes: what the part has, it gets back.
func (r *run) answer(socket *os.File) {
	conn, err := net.FileConn(socket)
	socket.Close()
	if err != nil {
		r.p.c.Logf("parts: ask: %v", err)
		return
	}
	defer conn.Close()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	defer context.AfterFunc(ctx, func() { conn.Close() })()
	go func() {
		select {
		case <-r.end:
			cancel()
		case <-ctx.Done():
		}
	}()
	_ = conn.SetReadDeadline(time.Now().Add(r.p.lim.ping))
	in, err := http.ReadRequest(bufio.NewReader(conn))
	var body []byte
	if err == nil {
		body, err = io.ReadAll(io.LimitReader(in.Body, mostMessage))
	}
	if err != nil || r.p.c.Inside == nil {
		r.p.c.Logf("parts: ask: no request, or nobody for it: %v", err)
		return
	}
	in.Body, in.ContentLength = io.NopCloser(bytes.NewReader(body)), int64(len(body))
	w, err := answerTo(r.p.c.Inside, in.WithContext(ctx))
	if err != nil {
		return // it sees the end
	}
	head := w.header.Clone()
	head.Del("Transfer-Encoding")
	head.Set("Content-Length", strconv.Itoa(w.Len()))
	code := max(w.status, http.StatusOK)
	_ = conn.SetWriteDeadline(time.Now().Add(r.p.lim.still))
	to := bufio.NewWriter(conn)
	fmt.Fprintf(to, "HTTP/1.0 %d %s\r\n", code, http.StatusText(code))
	_ = head.Write(to)
	_, _ = to.WriteString("\r\n")
	_, _ = w.WriteTo(to)
	_ = to.Flush() // the part is gone: nobody needs it
}

func (r *run) keepFile(n uint64, f *os.File) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	switch {
	case r.over():
		return net.ErrClosed
	case r.files[n] != nil:
		return fmt.Errorf("file %d a second time", n)
	case r.waiting[n] != nil:
		r.waiting[n] <- f // room for one
		delete(r.waiting, n)
		return nil
	}
	h := &handed{File: f}
	h.old = time.AfterFunc(r.p.lim.fetched, func() {
		r.mu.Lock()
		defer r.mu.Unlock()
		if r.files[n] == h {
			delete(r.files, n)
			f.Close()
		}
	})
	r.files[n] = h
	return nil
}

// file gives the file of an answer. It can come a moment after the answer: two sockets.
func (r *run) file(ctx context.Context, n uint64) (*os.File, error) {
	r.mu.Lock()
	if h := r.files[n]; h != nil {
		h.old.Stop()
		delete(r.files, n)
		r.mu.Unlock()
		return h.File, nil
	}
	if r.waiting[n] != nil {
		r.mu.Unlock()
		return nil, fmt.Errorf("two answers with file %d", n)
	}
	comes := make(chan *os.File, 1)
	r.waiting[n] = comes
	r.mu.Unlock()
	late := time.NewTimer(r.p.lim.comes)
	defer late.Stop()
	select {
	case f := <-comes:
		return f, nil
	case <-late.C:
	case <-r.end:
	case <-ctx.Done():
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.waiting, n)
	select {
	case f := <-comes: // just now
		return f, nil
	default:
		return nil, fmt.Errorf("file %d did not come", n)
	}
}

// conn is an HTTP connection to the part. stop closes it.
type conn struct {
	net.Conn
	r     *run
	body  atomic.Pointer[body] // goes over it now
	ended chan struct{}        // closed: no more to read
	once  sync.Once
}

// sends: b nil when its answer is here.
func (c *conn) sends(b *body) { c.body.Store(b) }

// Read: Transport always reads, so it sees at once that the part has gone.
func (c *conn) Read(p []byte) (int, error) {
	n, err := c.Conn.Read(p)
	if err != nil {
		if b := c.body.Load(); b != nil {
			b.halt()
			b.release()
		}
		c.once.Do(func() { close(c.ended) })
	}
	return n, err
}

// Write keeps an error back until all is read. The part can refuse a body, answer and close while
// we still write. Transport would take our error, not the answer.
func (c *conn) Write(p []byte) (int, error) {
	n, err := c.Conn.Write(p)
	if err != nil {
		<-c.ended
	}
	return n, err
}

func (c *conn) Close() error {
	c.once.Do(func() { close(c.ended) })
	c.r.mu.Lock()
	delete(c.r.conns, c)
	c.r.mu.Unlock()
	return c.Conn.Close()
}

// errNotSent: the part has seen nothing of the request.
var errNotSent = errors.New("no connection to the part")

func (r *run) dial(context.Context, string, string) (net.Conn, error) {
	c, err := r.connect()
	if err != nil {
		return nil, err
	}
	return c, nil
}

func (r *run) connect() (*conn, error) {
	ours, theirs, err := pair()
	if err != nil { // too much open here, the part can be fine
		return nil, fmt.Errorf("%w: %w", errNotSent, err)
	}
	defer theirs.Close()
	c := &conn{Conn: ours, r: r, ended: make(chan struct{})}
	r.mu.Lock()
	r.conns[c] = struct{}{}
	r.mu.Unlock()
	if err := r.send(map[string]bool{"conn": true}, theirs); err != nil {
		c.Close()
		r.lost(err)
		return nil, fmt.Errorf("%w: %w", errNotSent, err)
	}
	return c, nil
}

// watch looks after the part while somebody waits for it: /ping after each d.
// Only then: nothing runs while nobody asks. What it returns ends it.
func (r *run) watch(d time.Duration) (came func()) {
	var mu sync.Mutex
	var t *time.Timer
	done := false
	mu.Lock()
	defer mu.Unlock()
	t = time.AfterFunc(d, func() {
		r.ping()
		mu.Lock()
		defer mu.Unlock()
		if !done && !r.over() {
			t.Reset(d)
		}
	})
	return func() {
		mu.Lock()
		defer mu.Unlock()
		done = true
		t.Stop()
	}
}

// ping stops a part that hangs: no answer in time, or a wrong one. One at a time.
func (r *run) ping() {
	r.mu.Lock()
	busy := r.pinging
	r.pinging = true
	r.mu.Unlock()
	if busy {
		return
	}
	defer func() {
		r.mu.Lock()
		r.pinging = false
		r.mu.Unlock()
	}()
	c, err := r.connect()
	if err != nil {
		return // dial has stopped it, or we have too much open
	}
	defer c.Close()
	link := c.Conn // conn.Write would wait for a Read
	_ = link.SetDeadline(time.Now().Add(r.p.lim.ping))
	_, err = io.WriteString(link, "GET /ping HTTP/1.1\r\nHost: part\r\nConnection: close\r\n\r\n")
	if err == nil {
		var a *http.Response
		if a, err = http.ReadResponse(bufio.NewReader(link), nil); err == nil && a.StatusCode != http.StatusOK {
			err = errors.New(a.Status)
		}
	}
	switch {
	case err == nil:
	case closed(err): // has too much open: it lives. If it has ended, the link says so
		r.p.c.Logf("parts: /ping: connection closed: %v", err)
	default:
		r.stop(fmt.Sprintf("hangs, /ping: %v", err))
	}
}
