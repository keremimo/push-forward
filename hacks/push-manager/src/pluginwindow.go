// pluginwindow.go -- Go's side of the plugin windows. All of it is in the Rust part
// (daemon/src/plugins/window.rs), but the screen of the Push and the page's files are ours.
package main

import (
	"errors"
	"log"
	"maps"
	"net/http"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"push-manager/rustpart"
)

// noWindow: the Rust part never answers here.
func noWindow(w http.ResponseWriter, r *http.Request) {
	folderFail(w, http.StatusConflict, "Plugin windows do not work, because a part of Push Manager does not run. Restart the Push.")
}

// pinUntil: a PIN is on the screen, unix ms. The screen can be read by everybody in the network, so
// these routes wait. pinOff sets it back. Hacks on the Push itself still see it. pinCount: PINs so far.
var (
	pinMu              sync.Mutex // for changes
	pinUntil, pinCount atomic.Int64
)

func hidesPIN(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		p := &noPIN{ResponseWriter: w, before: w.Header().Clone(), count: pinCount.Load()}
		if p.sees() {
			p.refuse()
			return
		}
		next(p, r)
	}
}

// noPIN: a request can wait for a picture, and the PIN comes meanwhile. So it is asked again before each
// piece goes out.
type noPIN struct {
	http.ResponseWriter
	before        http.Header
	count         int64
	begun, closed bool
}

var errPIN = errors.New("the screen shows a PIN")

// sees: a PIN is there, or was since the request began.
func (p *noPIN) sees() bool {
	return time.Now().UnixMilli() < pinUntil.Load() || pinCount.Load() != p.count
}

func (p *noPIN) refuse() {
	p.closed = true
	clear(p.Header()) // of the picture
	maps.Copy(p.Header(), p.before)
	p.Header().Set("Retry-After", "5")
	folderFail(p.ResponseWriter, http.StatusConflict, "The Push shows a PIN now, so its screen cannot be read.")
}

func (p *noPIN) WriteHeader(code int) {
	if p.begun || p.closed {
		return
	}
	if p.sees() {
		p.refuse()
		return
	}
	p.begun = true
	p.ResponseWriter.WriteHeader(code)
}

func (p *noPIN) Write(b []byte) (int, error) {
	if p.WriteHeader(http.StatusOK); p.closed {
		return len(b), nil // it has its answer
	}
	if p.sees() {
		return 0, errPIN // the rest never comes
	}
	return p.ResponseWriter.Write(b)
}

func (p *noPIN) Unwrap() http.ResponseWriter { return p.ResponseWriter }

// needsScreen: no PIN that nobody can see.
func needsScreen(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost && !screenConnected() {
			folderFail(w, http.StatusConflict, "The screen of the Push is not ready, so it cannot show a PIN. Try again when Live runs.")
			return
		}
		next(w, r)
	}
}

// showPIN: for the Rust part. No lines: the PIN goes away. Never waits.
func showPIN(lines []rustpart.Line, d time.Duration) {
	var no int64
	if len(lines) > 0 {
		pinMu.Lock()
		no = pinCount.Add(1)
		// before it is drawn. Longer than the PIN: pinOff ends it
		pinUntil.Store(time.Now().Add(d + 5*time.Second).UnixMilli())
		pinMu.Unlock()
	}
	if !screenIsOurs() {
		go pinInRust(lines, d, no)
		return
	}
	all := make([]OSDLine, len(lines))
	for i, l := range lines {
		all[i] = OSDLine{Text: l.Text, Scale: min(max(l.Scale, 1), 6)}
	}
	select {
	case osdCh <- OSDRequest{Lines: all, Duration: d, PIN: true, no: no}:
	default: // many wait already
	}
}

// pinOff: this PIN is not in our picture any more. Until the hook has sent a new one, it is in the
// mirror, and up to mirrorMinGap in what was encoded last.
func pinOff(no int64) {
	if mirrorSrc.Ensure(); mirrorSrc.Connected() {
		// one can be on its way: two. None comes: Live has stopped
		seq, end := mirrorSrc.Seq(), time.Now().Add(time.Second)
		for n := 0; n < 2 && time.Now().Before(end); time.Sleep(5 * time.Millisecond) {
			if now := mirrorSrc.Seq(); now != seq {
				seq, n = now, n+1
			}
		}
		time.Sleep(2 * mirrorMinGap)
	}
	pinMu.Lock()
	defer pinMu.Unlock()
	if pinCount.Load() == no { // else there is a new PIN
		pinUntil.Store(0)
		log.Print("PIN gone")
	}
}

// giveScreenBack: before we end. A PIN would stay on the screen, and Live's picture away.
func giveScreenBack() {
	if pinUntil.Load() == 0 || !screenIsOurs() { // the Rust part sees our end
		return
	}
	done := make(chan struct{})
	select {
	case osdCh <- OSDRequest{PIN: true, OnComplete: func() { close(done) }}:
	case <-time.After(time.Second):
	}
	select {
	case <-done:
	case <-time.After(time.Second):
	}
}

// GET /novnc/... -- noVNC's own files, as they came. See ui/novnc/README.md.
func handleNoVNC(w http.ResponseWriter, r *http.Request) {
	data, err := embeddedUI.ReadFile("ui" + r.URL.Path)
	if err != nil {
		http.NotFound(w, r)
		return
	}
	ctype := "text/plain; charset=utf-8"
	if strings.HasSuffix(r.URL.Path, ".js") {
		ctype = "application/javascript; charset=utf-8"
	}
	w.Header().Set("Content-Type", ctype)
	w.Header().Set("Cache-Control", "no-store")
	w.Write(data)
}
