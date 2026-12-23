//go:build linux

// Package testpart plays the Rust part in tests: same messages, same start. The
// test binary becomes it when its name is pm-parts. What it does wrong comes in
// the name of hello.
package testpart

import (
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"strconv"
	"strings"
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

// Main never comes back.
func Main() {
	c, err := net.FileConn(os.Stdin)
	if err != nil {
		fmt.Fprintln(os.Stderr, "testpart:", err)
		os.Exit(1)
	}
	p := &part{link: c.(*net.UnixConn), conns: make(chan net.Conn, 1000)}
	key, value, _ := p.receive()
	var hello struct {
		Name  string
		Quiet bool
		Dir   string `json:"config_dir"`
	}
	if key != "hello" || json.Unmarshal(value, &hello) != nil {
		os.Exit(1)
	}
	p.hello = value
	p.quiet.Store(hello.Quiet)
	ready := `{"ready":["files","picture"]}`
	if _, err := os.Stat(hello.Dir + "/stop"); err == nil { // Go gives up
		hello.Name = "other"
	}
	switch hello.Name {
	case "ends at once":
		os.Exit(3)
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
	if hello.Name == "ends soon" {
		os.Exit(0)
	}
	go func() {
		for {
			switch key, value, with := p.receive(); {
			case key == "":
				os.Exit(0)
			case key == "conn" && len(with) == 1:
				c, err := net.FileConn(with[0])
				with[0].Close()
				if err == nil {
					p.conns <- c
				}
			case key == "quiet":
				p.quiet.Store(string(value) == "true")
			}
		}
	}()
	_ = (&http.Server{Handler: p.routes()}).Serve(p)
	select {}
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
	mux.HandleFunc("/ping", func(w http.ResponseWriter, _ *http.Request) { io.WriteString(w, "ok\n") })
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
		fmt.Fprint(w, p.count.Load(), p.gone.Load(), p.inWait.Load(), p.got.Load())
	})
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
	// closes only the connection. counts
	mux.HandleFunc("/cut", func(http.ResponseWriter, *http.Request) { p.count.Add(1); panic(http.ErrAbortHandler) })
	mux.HandleFunc("/half", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "application/zip")
		w.Write(make([]byte, 100<<10))
		_ = http.NewResponseController(w).Flush()
		time.Sleep(50 * time.Millisecond)
		panic(http.ErrAbortHandler)
	})
	mux.HandleFunc("/much", func(w http.ResponseWriter, r *http.Request) {
		n, _ := strconv.ParseInt(r.URL.Query().Get("n"), 10, 64)
		buf := make([]byte, 64<<10)
		for ; n > 0; n -= int64(len(buf)) {
			if _, err := w.Write(buf[:min(n, int64(len(buf)))]); err != nil {
				p.gone.Add(1)
				return
			}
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
	mux.HandleFunc("/sleeps", func(w http.ResponseWriter, r *http.Request) { // hangs as a whole
		_ = syscall.Kill(os.Getpid(), syscall.SIGSTOP)
		time.Sleep(time.Hour)
	})
	return mux
}
