// record: what core's client sends, byte by byte, for each call that the contract test makes. The bytes go
// into rec/. Run it twice, for both versions of core:
//
//	go run ./record 0.3.0
//	go run -modfile=new.mod -tags newer ./record 0.6.0
package main

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"fmt"
	"image"
	"image/color"
	"io"
	"net"
	"os"
	"regexp"
	"strings"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/pmclient"
)

const base = "http://127.0.0.1:7701"

func must(err error) {
	if err != nil {
		panic(err)
	}
}

// picture: wide steps, so that it packs well.
func picture(seed int) *image.NRGBA {
	img := image.NewNRGBA(image.Rect(0, 0, 960, 160))
	for i := range 960 * 160 {
		x, y := i%960, i/960
		img.SetNRGBA(x, y, color.NRGBA{R: uint8(x*3 + seed), G: uint8(y/8*13 + seed), B: uint8(x/4 + y/40*50 + seed*8), A: 255})
	}
	return img
}

// server: answers all with 200 and {}, and keeps what came.
type server struct{ got chan []byte }

func (s *server) serve(c net.Conn) {
	r := bufio.NewReader(c)
	for {
		var all bytes.Buffer
		length := 0
		for {
			line, err := r.ReadString('\n')
			if err != nil {
				return
			}
			all.WriteString(line)
			fmt.Sscanf(line, "Content-Length: %d", &length)
			if line == "\r\n" {
				break
			}
		}
		_, err := io.CopyN(&all, r, int64(length))
		must(err)
		s.got <- all.Bytes()
		// true and 1: Tempo wants them
		fmt.Fprint(c, "HTTP/1.1 200 OK\r\nContent-Length: 19\r\n\r\n{\"ok\":true,\"bpm\":1}")
	}
}

var (
	out bytes.Buffer
	srv = &server{got: make(chan []byte, 99)}
)

func gz(name string, data []byte) {
	f, err := os.Create("rec/" + name + ".gz")
	must(err)
	z, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	_, err = z.Write(data)
	must(err)
	must(z.Close())
	must(f.Close())
}

var boundary = regexp.MustCompile(`boundary=(\w+)`)

// say writes one call: its name, the head as it is, the body as it is or the file that has it.
func say(name string, req []byte) {
	if m := boundary.FindSubmatch(req); m != nil { // a random number: 0 in its place
		req = bytes.ReplaceAll(req, m[1], bytes.Repeat([]byte("0"), len(m[1])))
	}
	head, body, _ := bytes.Cut(req, []byte("\r\n\r\n"))
	fmt.Fprintf(&out, "== %s\n%s\n", name, strings.ReplaceAll(string(head), "\r\n", "\n"))
	if len(body) > 200 {
		file := fmt.Sprintf("%.4x", sha256.Sum256(body))
		gz(file, body)
		fmt.Fprintf(&out, "\n@%s.gz\n", file)
	} else if len(body) > 0 {
		fmt.Fprintf(&out, "\n%s\n", body)
	}
	out.WriteString("\n")
}

func call(name string, f func() error) {
	must(f())
	say(name, <-srv.got)
	if len(srv.got) > 0 {
		panic(name + ": more than one request")
	}
}

func main() {
	l, err := net.Listen("tcp", "127.0.0.1:7701")
	must(err)
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go srv.serve(c)
		}
	}()
	small := image.NewNRGBA(image.Rect(0, 0, 480, 80))
	for i := range small.Pix {
		small.Pix[i] = 0xFF
	}
	pm := pmclient.New(base)
	call("DisplayStatus", func() error { _, err := pm.DisplayStatus(); return err })
	call("SetMode 0", func() error { return pm.SetMode(0) })
	call("SetMode 2", func() error { return pm.SetMode(2) })
	call("PushImage 1", func() error { return pm.PushImage(picture(1)) })
	call("PushImage small", func() error { return pm.PushImage(small) })
	call("PushFrame 2", func() error { return pm.PushFrame(picture(2)) })
	call("SetMidiFilterPass true 85,86", func() error { return pm.SetMidiFilterPass(true, []int{85, 86}) })
	call("SetMidiFilterPass true nil", func() error { return pm.SetMidiFilterPass(true, nil) })
	call("SetMidiFilter true", func() error { return pm.SetMidiFilter(true) })
	call("SetMidiFilter false", func() error { return pm.SetMidiFilter(false) })
	call("MidiFilterStatus", func() error { _, err := pm.MidiFilterStatus(); return err })
	call("Tempo", func() error { _, err := pm.Tempo(); return err })
	call("LiveScale", func() error { _, err := pm.LiveScale(); return err })
	call("LiveListen on Contract", func() error { _, err := pm.LiveListen(true, "Contract"); return err })
	call("LiveListen on No such port", func() error { _, err := pm.LiveListen(true, "No such port"); return err })
	call("LiveListen off", func() error { _, err := pm.LiveListen(false, ""); return err })
	call("HasSwitcher", func() error { pm.HasSwitcher(); return nil })
	for app, pass := range map[string][]int{"one": {85, 86, 110}} {
		a := pmclient.New(base)
		a.App = app
		call("app SetMode 2", func() error { return a.SetMode(2) })
		call("app SetMidiFilterPass true 85", func() error { return a.SetMidiFilterPass(true, []int{85}) })
		call("app SetMidiFilter false", func() error { return a.SetMidiFilter(false) })
		call("app PushFrame 5", func() error { return a.PushFrame(picture(5)) })
		call("app PushImage 6", func() error { return a.PushImage(picture(6)) })
		call("app SurfaceStatus", func() error { return a.SurfaceStatus("LINE 1", "LINE 2") })
		call("app SurfaceInput false", func() error { return a.SurfaceInput(false) })
		call("app SurfaceInput true", func() error { return a.SurfaceInput(true) })
		call("app SurfaceLeave live", func() error { return a.SurfaceLeave("live") })
		call("app SurfaceLeave home", func() error { return a.SurfaceLeave("home") })
		call("app SurfaceOpen", a.SurfaceOpen)
		session("app RunSurface 85,86,110", a, pass, pmclient.SurfaceHandler{})
		session("app RunSurface none", a, nil, pmclient.SurfaceHandler{})
	}
	newer()
	fmt.Fprintf(&out, "== framebuf\n") // SHA-256 of what is in it behind the head, for each picture
	for _, i := range []int{1, 2, 5, 6} {
		fmt.Fprintf(&out, "%d %x\n", i, sha256.Sum256(display.ToBGR565(picture(i))))
	}
	text := strings.ReplaceAll(out.String(), "127.0.0.1:7701", "HOST")
	must(os.WriteFile("rec/core-"+os.Args[1]+".txt", []byte(text), 0o644))
}

// session: the question before it, then the session itself.
func session(name string, a *pmclient.Client, pass []int, h pmclient.SurfaceHandler) {
	ctx, end := context.WithCancel(context.Background())
	done := make(chan bool)
	go func() { a.RunSurface(ctx, pass, h); close(done) }() //nolint:errcheck
	first := <-srv.got
	if !bytes.HasPrefix(first, []byte("GET /api/surface HTTP")) {
		panic("another first request")
	}
	req := <-srv.got
	end()
	<-done
	time.Sleep(50 * time.Millisecond)
	for len(srv.got) > 0 {
		<-srv.got
	}
	say(name, req)
}
