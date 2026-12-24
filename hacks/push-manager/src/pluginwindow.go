// pluginwindow.go -- Go's side of the plugin windows. All of it is in the Rust part
// (daemon/src/plugins/window.rs), but the screen of the Push and the page's files are ours.
package main

import (
	"net/http"
	"strings"
	"sync/atomic"
	"time"

	"push-manager/rustpart"
)

// noWindow: the Rust part never answers here.
func noWindow(w http.ResponseWriter, r *http.Request) {
	folderFail(w, http.StatusConflict, "Plugin windows do not work, because a part of Push Manager does not run. Restart the Push.")
}

// pinUntil: a PIN is on the screen, unix ms. The screen can be read by everybody in the network, so
// these routes wait. osdWorker sets it back. Hacks on the Push itself still see it.
var pinUntil atomic.Int64

func hidesPIN(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if time.Now().UnixMilli() < pinUntil.Load() {
			w.Header().Set("Retry-After", "5")
			folderFail(w, http.StatusConflict, "The Push shows a PIN now, so its screen cannot be read.")
			return
		}
		next(w, r)
	}
}

// needsScreen: no PIN that nobody can see.
func needsScreen(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if ensureShm(); r.Method == http.MethodPost && !shm.Connected() {
			folderFail(w, http.StatusConflict, "The screen of the Push is not ready, so it cannot show a PIN. Try again when Live runs.")
			return
		}
		next(w, r)
	}
}

// showPIN: for the Rust part. No lines: the PIN goes away. Never waits.
func showPIN(lines []rustpart.Line, d time.Duration) {
	if len(lines) > 0 {
		pinUntil.Store(time.Now().Add(d).UnixMilli()) // before it is drawn
	}
	all := make([]OSDLine, len(lines))
	for i, l := range lines {
		all[i] = OSDLine{Text: l.Text, Scale: min(max(l.Scale, 1), 6)}
	}
	select {
	case osdCh <- OSDRequest{Lines: all, Duration: d, PIN: true}:
	default: // many wait already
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
