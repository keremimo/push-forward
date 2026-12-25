// inside.go -- who has the screen, the buttons and the lights of the Push: the Rust part (daemon/src/screen)
// or we, never both. And what the two ask each other for it. Plan: plans/2026-12-25-rust-screen-slice.md.
package main

import (
	"context"
	"encoding/json"
	"log"
	"net/http"
	"sync/atomic"
	"time"

	"push-manager/rustpart"
	"push-manager/update"
)

// screenOurs is closed when we are the owner, for good.
var screenOurs = make(chan struct{})

// screenHad: the Rust part ran with the screen before us. buttons: it still had them when it ended.
var screenHad struct{ ran, buttons atomic.Bool }

// screenIsOurs: the Rust part does not have it. Before anybody has it: no.
func screenIsOurs() bool { return parts.Mine("screen") }

// takeOver: Go becomes the owner of a slice.
func takeOver(slice string) {
	switch slice {
	case "plugins":
		ownPlugins()
	case "screen":
		close(screenOurs)
	}
}

// freeScreen: the Rust part has ended. Live needs its buttons and its screen now, not when the next one
// runs. Only bytes in files that are there: we draw nothing.
func freeScreen() (buttons bool) {
	buttons = clearStaleFiles()
	screenHad.ran.Store(true)
	if buttons {
		screenHad.buttons.Store(true)
	}
	return buttons
}

// ownScreen waits until we are the owner, if ever, and does what a start does. late: no reset and no
// start picture, somebody can have the screen by now.
func ownScreen(late bool) {
	<-screenOurs
	loadMidiPersist() // the Rust part can have changed them
	loadUITabs()
	if screenHad.buttons.Load() {
		ledsCleared.Store(true)
		restoreLEDsAtStart = true
	}
	if late || screenHad.ran.Load() {
		startupSplashOnce.Do(func() {})
	}
	if late {
		shm.KeepMode()
		shm.Ensure()
		screenWorkers()
	} else {
		startScreen()
	}
	openDevices()
}

// releaseLive: before Live stops, intercept goes off and our list closes. Else both are half dead after it:
// the list on a screen that Push3 makes new, and intercept with the buttons that Push3 needs.
func releaseLive() {
	if !screenIsOurs() {
		if _, err := askScreen(3*time.Second, http.MethodPost, "/inside/release", nil); err != nil {
			log.Printf("screen: release: %v", err)
		}
		return
	}
	if filt := ensureMidiFilt(); filt != nil {
		filt[4] = 0
	}
	shadowUIStop()
}

// ── we ask the Rust part ───────────────────────────────────────────────────

type noAnswer int

func (n noAnswer) Error() string { return "the Rust part answers " + http.StatusText(int(n)) }

func askScreen(limit time.Duration, method, path string, body any) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	text, err := json.Marshal(body)
	if err != nil {
		return nil, err
	}
	code, answer, err := parts.Ask(ctx, "screen", nil, method, path, text)
	if err == nil && code != http.StatusOK {
		err = noAnswer(code)
	}
	return answer, err
}

// screenConnected: can a picture be shown?
func screenConnected() bool {
	if screenIsOurs() {
		ensureShm()
		return shm.Connected()
	}
	var s struct{ Connected bool }
	answer, err := askScreen(3*time.Second, http.MethodGet, "/api/display/status", nil)
	return err == nil && json.Unmarshal(answer, &s) == nil && s.Connected
}

// pinInRust shows a PIN there, and comes back when it is away. No lines: takes it away.
func pinInRust(lines []rustpart.Line, d time.Duration, no int64) {
	_, err := askScreen(d+10*time.Second, http.MethodPost, "/inside/pin",
		map[string]any{"lines": lines, "seconds": int(d / time.Second)})
	if err != nil {
		log.Printf("screen: PIN: %v", err)
	}
	if len(lines) > 0 {
		pinOff(no)
	}
}

// ── the Rust part asks us ──────────────────────────────────────────────────

// lateHandler: the Rust part starts before all routes are there.
type lateHandler struct {
	ready chan struct{}
	h     http.Handler
}

var inside = &lateHandler{ready: make(chan struct{})}

func (l *lateHandler) set(h http.Handler) {
	l.h = h
	close(l.ready)
}

func (l *lateHandler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	select {
	case <-l.ready:
		l.h.ServeHTTP(w, r)
	case <-r.Context().Done():
	}
}

// insideRoutes: all public ones, and two that nobody outside sees.
func insideRoutes(public http.Handler) http.Handler {
	mux := http.NewServeMux()
	mux.Handle("/", public)
	mux.HandleFunc("GET /inside/update", handleInsideUpdate)
	mux.HandleFunc("POST /inside/update/install", handleInsideInstall)
	return mux
}

// handleInsideUpdate: what the bar about a new version needs (screen/list/update.rs).
func handleInsideUpdate(w http.ResponseWriter, r *http.Request) {
	out := map[string]any{}
	if v, ok := updatePending(); ok {
		out["pending"] = v
	}
	if v, ok := updateNeedsInstaller(); ok {
		out["needs_installer"] = v
	}
	if updateChecker != nil {
		st := updateChecker.Status()
		out["no_address"], out["refused"] = st.NoAddress, st.Refused
	}
	if updateApplier != nil {
		out["state"] = updateApplier.State()
	}
	if updateDir != "" {
		if res, ok := update.LoadResult(updateDir); ok {
			out["result"] = res
		}
	}
	jsonResponse(w, out)
}

func handleInsideInstall(w http.ResponseWriter, r *http.Request) {
	var body struct{ Version string }
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		http.Error(w, "bad JSON", http.StatusBadRequest)
		return
	}
	if updateAPI == nil {
		http.Error(w, "Install is not available", http.StatusServiceUnavailable)
		return
	}
	if err := updateAPI.Install(body.Version); err != nil {
		http.Error(w, err.Error(), http.StatusConflict)
		return
	}
	jsonResponse(w, map[string]bool{"ok": true})
}
