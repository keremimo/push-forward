//go:build linux

package rustpart

import (
	"bufio"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

// What passing on costs: one small GET, and a file of 256 MB. "ms-cpu/op" is
// us, the client and the part together.
func BenchmarkPass(b *testing.B) {
	big := filepath.Join(b.TempDir(), "big")
	if err := os.WriteFile(big, make([]byte, 256<<20), 0o644); err != nil {
		b.Fatal(err)
	}
	small := func(w http.ResponseWriter, _ *http.Request) { io.WriteString(w, "ok\n") }
	file := func(w http.ResponseWriter, r *http.Request) { http.ServeFile(w, r, big) }
	quiet := func(string, ...any) {}
	fake := newFront("good", nil, quiet)
	b.Run("small/go", func(b *testing.B) { bench(b, serve(b, small)+"/ping", nil) })
	b.Run("small/testpart", func(b *testing.B) { bench(b, fake.url+"/ping", fake.p) })
	if runtime.GOARCH == "amd64" {
		b.Run("small/rust", func(b *testing.B) {
			old, all := program, known
			defer func() { program, known = old, all }()
			program, known = real, nil
			p := &Part{lim: limits, memfd: memfdCreate, state: starting, changed: make(chan struct{}), c: Config{
				Hello: Hello{Name: "Push Manager", ConfigDir: b.TempDir(), Files: "/data", Media: "/run/media"}, Logf: quiet}}
			go p.keep()
			bench(b, serve(b, p.Route("", nil))+"/ping", p)
		})
	}
	b.Run("file/go", func(b *testing.B) { bench(b, serve(b, file)+"/", nil) })
	b.Run("file/testpart", func(b *testing.B) { bench(b, fake.url+"/file?path="+big, fake.p) })
}

func serve(b *testing.B, h http.HandlerFunc) string {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		b.Fatal(err)
	}
	b.Cleanup(func() { l.Close() })
	go http.Serve(l, h)
	return "http://" + l.Addr().String()
}

func bench(b *testing.B, url string, p *Part) {
	get := func() {
		a, err := http.Get(url)
		if err != nil || a.StatusCode != 200 {
			b.Fatal(err, a)
		}
		io.Copy(io.Discard, a.Body)
		a.Body.Close()
	}
	for p != nil && p.running(b.Context(), true) == nil {
		time.Sleep(time.Millisecond)
	}
	get()
	pid := 0
	if p != nil {
		pid = p.running(b.Context(), true).cmd.Process.Pid
	}
	before := cpu(pid)
	b.ResetTimer()
	for b.Loop() {
		get()
	}
	b.StopTimer()
	b.ReportMetric(float64(cpu(pid)-before)/float64(b.N)/1e6, "ms-cpu/op")
}

// cpu: time of this process, and of the part.
func cpu(part int) time.Duration {
	var u syscall.Rusage
	_ = syscall.Getrusage(syscall.RUSAGE_SELF, &u)
	all := u.Utime.Nano() + u.Stime.Nano()
	if part != 0 {
		b, _ := os.ReadFile(fmt.Sprintf("/proc/%d/stat", part))
		_, rest, _ := strings.Cut(string(b), ") ")
		for _, ticks := range strings.Fields(rest)[11:13] { // of 10 ms
			n, _ := strconv.ParseInt(ticks, 10, 64)
			all += n * 1e7
		}
	}
	return time.Duration(all)
}

// What a big stream, as a ZIP, costs us alone: the front is its own process.
func BenchmarkStream(b *testing.B) {
	cmd := exec.Command("/proc/self/exe")
	cmd.Env = append(os.Environ(), "RUSTPART_FRONT=good")
	out, _ := cmd.StdoutPipe()
	if err := cmd.Start(); err != nil {
		b.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	addr, _ := bufio.NewReader(out).ReadString('\n')
	url := "http://" + strings.TrimSpace(addr) + "/much?n="
	get := func(n int64) int64 {
		a, err := http.Get(url + strconv.FormatInt(n, 10))
		if err != nil {
			b.Fatal(err)
		}
		defer a.Body.Close()
		got, _ := io.Copy(io.Discard, a.Body)
		return got
	}
	for get(1000) != 1000 { // Go's own code answers until the part is there
		time.Sleep(time.Millisecond)
	}
	us := func() time.Duration { return cpu(cmd.Process.Pid) - cpu(0) }
	before := us()
	for b.Loop() {
		get(500 << 20)
	}
	b.ReportMetric(float64(us()-before)/float64(b.N)/1e6, "ms-cpu-front/op")
}

// A small body: it goes only when the part asks for it, on a new connection.
func BenchmarkPost(b *testing.B) {
	f := newFront("good", nil, func(string, ...any) {})
	for f.p.State()["files"] != "rust" {
		time.Sleep(time.Millisecond)
	}
	for b.Loop() {
		a, err := http.Post(f.url+"/upload", "", strings.NewReader("abc"))
		if err != nil {
			b.Fatal(err)
		}
		io.Copy(io.Discard, a.Body)
		a.Body.Close()
	}
}
