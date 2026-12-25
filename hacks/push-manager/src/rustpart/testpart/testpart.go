//go:build linux

// Package testpart plays the Rust part in tests: same messages, same start. The
// test binary becomes it when its name is pm-parts. What it does wrong comes in
// the name of hello.
package testpart

import (
	"bufio"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"golang.org/x/sys/unix"
)

// Seen is the answer of /seen: the request as it came here.
type Seen struct {
	Method, URI, Host string
	Header            http.Header
	Body              int64
	Encoding          []string
	Pid               int
	Env               []string
	Dir, Comm         string
	Hello             json.RawMessage
	Quiet             bool
}

type part struct {
	link   *net.UnixConn
	conns  chan net.Conn
	hello  json.RawMessage
	quiet  atomic.Bool
	files  atomic.Uint64
	count  atomic.Int64 // requests to /count
	gone   atomic.Int64 // clients that left /wait, bodies that were cut
	inWait atomic.Int64
	got    atomic.Int64 // body bytes
	pings  atomic.Int64
	inPing atomic.Int64
	most   atomic.Int64 // of /ping at once
	name   string

	mu    sync.Mutex
	heard []string // messages but conn and quiet

	words chan bool // for /word: at "fetched", was the socket closed?
	watch atomic.Int64
}

func (p *part) Accept() (net.Conn, error) {
	c, ok := <-p.conns
	if !ok {
		return nil, io.EOF
	}
	return c, nil
}
func (p *part) Close() error   { return nil }
func (p *part) Addr() net.Addr { return &net.UnixAddr{} }

var lock *os.File // kept: else the garbage collector closes it

// Main never comes back.
func Main() {
	c, err := net.FileConn(os.Stdin)
	if err != nil {
		fmt.Fprintln(os.Stderr, "testpart:", err)
		os.Exit(1)
	}
	p := &part{link: c.(*net.UnixConn), conns: make(chan net.Conn, 1000), words: make(chan bool, 9)}
	key, value, _ := p.receive()
	var hello struct {
		Name  string
		Quiet bool
		Dir   string `json:"config_dir"`
	}
	if key != "hello" || json.Unmarshal(value, &hello) != nil {
		os.Exit(1)
	}
	p.hello, p.name = value, hello.Name
	p.quiet.Store(hello.Quiet)
	ready := `{"ready":["updates","files","live","picture","presets","screen","plugins"]}`
	if _, err := os.Stat(hello.Dir + "/stop"); err == nil { // Go gives up
		hello.Name = "other"
	}
	switch hello.Name {
	case "ends at once":
		os.Exit(4)
	case "wrong after a turn": // it has the turn, then Go cannot use it
		p.send(`{"turn":{"n":1,"do":"recover"}}`, nil)
		if key, _, _ := p.receive(); key != "turn" {
			os.Exit(1)
		}
		ready = `{"ready":["files"]}`
	case "waits for the lock": // as the real one: 3 if another one has it
		f, err := os.Open(hello.Dir)
		if err != nil || unix.Flock(int(f.Fd()), unix.LOCK_EX|unix.LOCK_NB) != nil {
			os.Exit(3)
		}
		lock = f
	case "never ready":
		time.Sleep(time.Hour)
	case "empty":
		ready = `{"ready":[]}`
	case "other":
		ready = `{"ready":["files"]}`
	case "late":
		time.Sleep(700 * time.Millisecond)
	case "noise":
		p.noise()
	case "closes":
		p.send(ready, nil)
		p.link.Close()
		os.Stdin.Close()
		time.Sleep(time.Hour)
	case "takes nothing":
		p.send(ready, nil)
		time.Sleep(time.Hour)
	}
	p.send(ready, nil)
	switch hello.Name {
	case "ends soon":
		os.Exit(0)
	case "ends soon with 3":
		os.Exit(3)
	}
	go func() {
		for {
			switch key, value, with := p.receive(); {
			case key == "":
				os.Exit(0)
			case key == "conn" && len(with) == 1:
				if p.name == "child" { // it has the connections too, and lives on
					cmd := exec.Command("/bin/sleep", "8")
					cmd.ExtraFiles = with
					_ = cmd.Start()
				}
				c, err := net.FileConn(with[0])
				with[0].Close()
				if err == nil && p.name == "hyper" {
					go p.asHyper(c)
				} else if err == nil {
					p.conns <- c
				}
			case key == "quiet":
				p.quiet.Store(string(value) == "true")
			default:
				if fd := p.watch.Swap(0); key == "fetched" && fd != 0 { // now, not a moment later
					look := []unix.PollFd{{Fd: int32(fd), Events: unix.POLLRDHUP}}
					_, _ = unix.Poll(look, 0)
					p.words <- look[0].Revents&unix.POLLRDHUP != 0
				}
				p.mu.Lock()
				p.heard = append(p.heard, fmt.Sprintf(`{"%s":%s}`, key, value))
				p.mu.Unlock()
			}
		}
	}()
	_ = (&http.Server{Handler: p.routes()}).Serve(p)
	select {}
}

// asHyper: a request as hyper has it with a body that is not read to its end. It asks for the
// body (100) when the handler reads, answers, and closes at once with all that is unread. A Go
// server reads a rest first and closes slowly.
func (p *part) asHyper(c net.Conn) {
	defer c.Close()
	in := bufio.NewReaderSize(c, 16)
	for {
		r, err := http.ReadRequest(in)
		if err != nil {
			return
		}
		read := func(n int64) (got int64) {
			if n != 0 && r.Header.Get("Expect") != "" {
				io.WriteString(c, "HTTP/1.1 100 Continue\r\n\r\n")
			}
			got, _ = io.CopyN(io.Discard, r.Body, n)
			return got
		}
		if r.ContentLength == 0 {
			io.WriteString(c, "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok\n")
			continue
		}
		n, _ := strconv.ParseInt(r.URL.Query().Get("read"), 10, 64)
		read(n)
		text := fmt.Sprintf("too big after %d", n)
		last := ""
		if r.Header.Get("Expect") == "" { // a small body came with it: rest.rs says that no other request may come
			last = "Connection: close\r\n"
		}
		fmt.Fprintf(c, "HTTP/1.1 413 Payload Too Large\r\n%sContent-Length: %d\r\n\r\n%s", last, len(text), text)
		return
	}
}

// noise: messages that Go must throw away, with their descriptors.
func (p *part) noise() {
	null, _ := os.Open("/dev/null")
	defer null.Close()
	for _, text := range []string{
		`{}`, `x`, `[]`, `{"file":1,"ready":[]}`, `{"ready":"files"}`, `{"file":0}`, `{"file":-1}`, `{"new":true}`,
		`{"new":"` + strings.Repeat("x", 70<<10) + `"}`,
	} {
		p.send(text, nil)
		p.send(text, null)
	}
	rights := unix.UnixRights(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
	_, _, _ = p.link.WriteMsgUnix([]byte(`{"file":1}`), rights, nil)
}

func (p *part) send(text string, with *os.File) {
	var rights []byte
	if with != nil {
		rights = unix.UnixRights(int(with.Fd()))
	}
	if _, _, err := p.link.WriteMsgUnix([]byte(text), rights, nil); err != nil {
		fmt.Fprintln(os.Stderr, "testpart: send:", err)
	}
}

func (p *part) receive() (string, json.RawMessage, []*os.File) {
	space, room := make([]byte, 64<<10), make([]byte, 64)
	n, rights, _, _, err := p.link.ReadMsgUnix(space, room)
	if err != nil {
		return "", nil, nil
	}
	var with []*os.File
	all, _ := unix.ParseSocketControlMessage(room[:rights])
	for _, m := range all {
		fds, _ := unix.ParseUnixRights(&m)
		for _, fd := range fds {
			with = append(with, os.NewFile(uintptr(fd), "conn"))
		}
	}
	var m map[string]json.RawMessage
	_ = json.Unmarshal(space[:n], &m)
	for key, value := range m {
		return key, value, with
	}
	return "?", nil, with
}

func (p *part) hand(path string) uint64 {
	f, err := os.Open(path)
	if err != nil {
		return 0
	}
	defer f.Close()
	n := p.files.Add(1)
	p.send(fmt.Sprintf(`{"file":%d}`, n), f)
	return n
}

func (p *part) routes() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("/ping", func(w http.ResponseWriter, _ *http.Request) {
		p.pings.Add(1)
		if n := p.inPing.Add(1); n > p.most.Load() {
			p.most.Store(n)
		}
		defer p.inPing.Add(-1)
		switch p.name {
		case "slow ping":
			time.Sleep(300 * time.Millisecond)
		case "bad ping":
			http.Error(w, "broken", http.StatusInternalServerError)
			return
		case "drops ping":
			panic(http.ErrAbortHandler)
		}
		io.WriteString(w, "ok\n")
	})
	mux.HandleFunc("/", func(w http.ResponseWriter, r *http.Request) {
		n, err := io.Copy(io.Discard, r.Body)
		if err != nil {
			p.gone.Add(1)
			return
		}
		dir, _ := os.Getwd()
		comm, _ := os.ReadFile("/proc/self/cmdline")
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(Seen{r.Method, r.RequestURI, r.Host, r.Header, n, r.TransferEncoding, os.Getpid(), os.Environ(), dir, string(comm), p.hello, p.quiet.Load()})
	})
	mux.HandleFunc("/numbers", func(w http.ResponseWriter, _ *http.Request) {
		fmt.Fprint(w, p.count.Load(), p.gone.Load(), p.inWait.Load(), p.got.Load(), p.pings.Load(), p.most.Load())
	})
	mux.HandleFunc("/switch", func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(http.StatusSwitchingProtocols) })
	mux.HandleFunc("/headers", func(w http.ResponseWriter, _ *http.Request) {
		h := w.Header()
		h.Set("Push-Part-Secret", "1")
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("X-Own", "yes")
		h.Set("Connection", "X-Hop")
		h.Set("X-Hop", "1")
		w.WriteHeader(http.StatusTeapot)
	})
	mux.HandleFunc("/refuse", func(w http.ResponseWriter, _ *http.Request) { http.Error(w, "read-only mode", http.StatusForbidden) })
	// refuses in the middle: a Go server then reads a small rest
	mux.HandleFunc("/some", func(w http.ResponseWriter, r *http.Request) {
		io.CopyN(io.Discard, r.Body, 1000)
		http.Error(w, "too big", http.StatusRequestEntityTooLarge)
	})
	mux.HandleFunc("/upload", func(w http.ResponseWriter, r *http.Request) {
		buf := make([]byte, 64<<10)
		var n int64
		for {
			got, err := r.Body.Read(buf)
			n += int64(got)
			p.got.Add(int64(got))
			if err == io.EOF {
				break
			}
			if err != nil {
				p.gone.Add(1)
				return
			}
		}
		fmt.Fprint(w, n)
	})
	mux.HandleFunc("/wait", func(w http.ResponseWriter, r *http.Request) { // until the client goes, or for=
		io.Copy(io.Discard, r.Body) // else we do not see that the client goes
		p.inWait.Add(1)
		defer p.inWait.Add(-1)
		var late <-chan time.Time
		if d, err := time.ParseDuration(r.URL.Query().Get("for")); err == nil {
			late = time.After(d)
		}
		select {
		case <-late:
			io.WriteString(w, "done")
		case <-r.Context().Done():
			p.gone.Add(1)
		}
	})
	// ends in the middle of a request, on a connection that was used before
	mux.HandleFunc("/crash", func(http.ResponseWriter, *http.Request) {
		if f, err := os.OpenFile("/dev/shm/testpart-crash", os.O_WRONLY|os.O_APPEND, 0); err == nil {
			io.WriteString(f, "x")
			f.Close()
		}
		os.Exit(7)
	})
	// closes the connection, and ends for= later
	mux.HandleFunc("/dies", func(_ http.ResponseWriter, r *http.Request) {
		d, _ := time.ParseDuration(r.URL.Query().Get("for"))
		time.AfterFunc(d, func() { os.Exit(7) })
		panic(http.ErrAbortHandler)
	})
	// closes only the connection. counts
	mux.HandleFunc("/cut", func(http.ResponseWriter, *http.Request) { p.count.Add(1); panic(http.ErrAbortHandler) })
	mux.HandleFunc("/half", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "application/zip")
		w.Write(make([]byte, 100<<10))
		_ = http.NewResponseController(w).Flush()
		time.Sleep(50 * time.Millisecond)
		panic(http.ErrAbortHandler)
	})
	// begins, then for= nothing, or it hangs as a whole
	mux.HandleFunc("/begins", func(w http.ResponseWriter, r *http.Request) {
		io.WriteString(w, "begun")
		_ = http.NewResponseController(w).Flush()
		if d, err := time.ParseDuration(r.URL.Query().Get("for")); err == nil {
			time.Sleep(d)
			return
		}
		time.Sleep(50 * time.Millisecond) // it is out
		_ = syscall.Kill(os.Getpid(), syscall.SIGSTOP)
		time.Sleep(time.Hour)
	})
	mux.HandleFunc("/much", func(w http.ResponseWriter, r *http.Request) {
		n, _ := strconv.ParseInt(r.URL.Query().Get("n"), 10, 64)
		buf := make([]byte, 128<<10) // as a ZIP comes from Rust
		for i := uint64(0); n > 0; n -= int64(len(buf)) {
			binary.BigEndian.PutUint64(buf, i)
			i++
			if _, err := w.Write(buf[:min(n, int64(len(buf)))]); err != nil {
				p.gone.Add(1)
				return
			}
		}
	})
	// much, then a little now and then (or none=), until the client goes
	mux.HandleFunc("/drips", func(w http.ResponseWriter, r *http.Request) {
		w.Write(make([]byte, 4<<20))
		rc := http.NewResponseController(w)
		if r.URL.Query().Has("none") {
			_ = rc.Flush()
			<-r.Context().Done()
		}
		for r.Context().Err() == nil {
			fmt.Fprintf(w, "%20d", time.Now().UnixNano())
			_ = rc.Flush()
			time.Sleep(100 * time.Millisecond)
		}
	})
	mux.HandleFunc("/events", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/event-stream")
		rc := http.NewResponseController(w)
		for i := range 5 {
			fmt.Fprintf(w, "data: %d %d\n\n", i, time.Now().UnixNano())
			_ = rc.Flush()
			time.Sleep(250 * time.Millisecond)
		}
	})
	mux.HandleFunc("/file", func(w http.ResponseWriter, r *http.Request) {
		q := r.URL.Query()
		n := p.hand(q.Get("path"))
		if q.Get("unnamed") == "" {
			w.Header().Set("Push-Part-File", fmt.Sprint(n))
			w.Header().Set("Content-Disposition", `attachment; filename="`+q.Get("name")+`"`)
		}
	})
	mux.HandleFunc("/nofile", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Push-Part-File", r.URL.Query().Get("n"))
	})
	mux.HandleFunc("/gc", func(http.ResponseWriter, *http.Request) {
		runtime.GC()
		time.Sleep(100 * time.Millisecond)
	})
	// sends the body over the link, and what came over it
	mux.HandleFunc("/say", func(_ http.ResponseWriter, r *http.Request) {
		text, _ := io.ReadAll(r.Body)
		p.send(string(text), nil)
	})
	mux.HandleFunc("/heard", func(w http.ResponseWriter, _ *http.Request) {
		p.mu.Lock()
		defer p.mu.Unlock()
		io.WriteString(w, strings.Join(p.heard, "\n"))
	})
	// one of Go's own routes: the body goes there as it is. Answer: all that came
	mux.HandleFunc("/ask", func(w http.ResponseWriter, r *http.Request) {
		fds, err := unix.Socketpair(unix.AF_UNIX, unix.SOCK_STREAM|unix.SOCK_CLOEXEC, 0)
		if err != nil {
			panic(err)
		}
		ours, theirs := os.NewFile(uintptr(fds[0]), "ours"), os.NewFile(uintptr(fds[1]), "theirs")
		defer ours.Close()
		p.send(`{"ask":true}`, theirs)
		theirs.Close()
		_, _ = io.Copy(ours, r.Body)
		_, _ = io.Copy(w, ours)
	})
	// a download by Go. stop= closes after so many bytes. Answer: number of bytes, all are x
	mux.HandleFunc("/fetch", func(w http.ResponseWriter, r *http.Request) {
		q := r.URL.Query()
		fds, err := unix.Socketpair(unix.AF_UNIX, unix.SOCK_STREAM|unix.SOCK_CLOEXEC, 0)
		if err != nil {
			panic(err)
		}
		ours, theirs := os.NewFile(uintptr(fds[0]), "ours"), os.NewFile(uintptr(fds[1]), "theirs")
		defer ours.Close()
		p.send(fmt.Sprintf(`{"fetch":{"n":%s,"url":"%s","size":%s}}`, q.Get("n"), q.Get("url"), q.Get("size")), theirs)
		theirs.Close()
		var from io.Reader = ours
		if n, err := strconv.ParseInt(q.Get("stop"), 10, 64); err == nil {
			from = io.LimitReader(ours, n)
		}
		all, _ := io.ReadAll(from)
		fmt.Fprint(w, len(all), strings.Trim(string(all), "x"))
	})
	// a download that nobody reads for 200 ms. Answer: did the word come before we read, was the socket
	// closed when it came, bytes
	mux.HandleFunc("/word", func(w http.ResponseWriter, r *http.Request) {
		q := r.URL.Query()
		fds, err := unix.Socketpair(unix.AF_UNIX, unix.SOCK_STREAM|unix.SOCK_CLOEXEC, 0)
		if err != nil {
			panic(err)
		}
		ours, theirs := os.NewFile(uintptr(fds[0]), "ours"), os.NewFile(uintptr(fds[1]), "theirs")
		defer ours.Close()
		p.watch.Store(int64(fds[0]))
		p.send(fmt.Sprintf(`{"fetch":{"n":%s,"url":"%s","size":%s}}`, q.Get("n"), q.Get("url"), q.Get("size")), theirs)
		theirs.Close()
		time.Sleep(200 * time.Millisecond)
		early := len(p.words) > 0
		all, _ := io.ReadAll(ours)
		fmt.Fprint(w, early, " ", <-p.words, " ", len(all))
	})
	mux.HandleFunc("/sleeps", func(w http.ResponseWriter, r *http.Request) { // hangs as a whole
		_ = syscall.Kill(os.Getpid(), syscall.SIGSTOP)
		time.Sleep(time.Hour)
	})
	return mux
}
