// safestart_http.go -- routes for the start check and "Prepare for update",
// and the quiet start before a system update. Logic: package safestart.
//
//	GET  /api/safestart           is Push Hack's screen on, why not, and at the next start
//	POST /api/safestart/prepare   hacks off now, screen off from the next start
//	POST /api/safestart/on        takes that back, or tries again
package main

import (
	"errors"
	"log"
	"net/http"
	"time"

	"push-manager/plugins"
	"push-manager/safestart"
)

var safeStart = safestart.New(pushDisplayDir)

// quietStart: the user prepared a system update before this start. The update
// flashes the screen and MIDI hardware, so we touch neither: web page only.
// Set once in main. "Turn it back on" counts from the next start.
var quietStart bool

var errQuiet = errors.New("Push Hack's screen is off for a system update.")

// GET /api/safestart
func handleSafeStart(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		http.Error(w, "GET required", http.StatusMethodNotAllowed)
		return
	}
	jsonResponse(w, safeStart.State())
}

// POST /api/safestart/prepare. Answers when the hacks are off: some seconds.
func handleSafeStartPrepare(w http.ResponseWriter, r *http.Request) {
	safeStartChange(w, r, func() error { return safeStart.Prepare() })
}

// POST /api/safestart/on
func handleSafeStartOn(w http.ResponseWriter, r *http.Request) {
	safeStartChange(w, r, func() error { return safeStart.ScreenOn() })
}

// safeStartBlocked: like pluginsBlocked, but plugins that cannot be installed
// are no reason here. Lock of pluginsState held.
func safeStartBlocked() error {
	st := &pluginsState
	switch {
	case st.job.Running:
		return errPluginJob
	case updateRunningFn():
		return errUpdateRuns
	case pluginsBusyFn():
		return errors.New("Live is restarting. Try again when it is done.")
	case st.held:
		return errHeld
	}
	return nil
}

// safeStartChange: "held" keeps jobs, restarts and updates away meanwhile.
// Also in read-only mode: that is about files.
func safeStartChange(w http.ResponseWriter, r *http.Request, do func() error) {
	if r.Method != http.MethodPost {
		http.Error(w, "POST required", http.StatusMethodNotAllowed)
		return
	}
	st := &pluginsState
	st.Lock()
	err := safeStartBlocked()
	st.held = st.held || err == nil
	st.Unlock()
	if err != nil {
		folderFail(w, http.StatusConflict, err.Error())
		return
	}
	defer func() {
		st.Lock()
		st.held = false
		st.Unlock()
	}()
	err = do()
	switch {
	case errors.Is(err, safestart.ErrNoGuard):
		folderFail(w, http.StatusNotImplemented, err.Error())
	case err != nil:
		log.Printf("safestart: %v", err)
		folderFail(w, http.StatusInternalServerError, err.Error())
	default:
		jsonResponse(w, map[string]any{"ok": true, "state": safeStart.State()})
	}
}

// keepNewest: which plugins did this Live restart put in? before: the state
// when Live stopped. When Live then crashes, the page names them.
func keepNewest(s *plugins.Store, before plugins.State) {
	after, err := s.Load()
	if err == nil {
		err = safeStart.SetNewest(plugins.PutIn(before, after))
	}
	if err != nil {
		log.Printf("safestart: newest plugins: %v", err)
	}
}

// ── start ──────────────────────────────────────────────────────────────────

// startScreen: display memory and what draws on it.
func startScreen() {
	if quietStart {
		log.Printf("safestart: prepared for a system update: web page only, no screen, no MIDI")
		return
	}
	// Connect to push-display shared memory (non-fatal if hook not running)
	initDisplayShm()

	// Nobody holds the surface at start (release.go).
	clearStaleSurface()
	go runSurface() // Push Hack Home: Shift + Help (surface.go)

	// Start OSD goroutine (uses display shm; safe if hook not loaded)
	startOSD()
}

// startDevices: all that opens /dev/snd, and what waits with it.
func startDevices() {
	if quietStart {
		return
	}
	// Defer ALSA seq init (LED output fd + reader) past the early boot window.
	// Opening /dev/snd during the USB-A port's enumeration window after a COLD
	// boot can wedge that port — a USB-Audio device plugged into USB-A fails to
	// enumerate and the port stays dead until a power cycle. Run in a goroutine
	// so the HTTP server comes up immediately. No delay on a manual restart of
	// an already-running system (uptime already past the threshold).
	go func() {
		waitForBootSettle()
		initMidiOut()
		startMidiReader()
		go watchInterceptOff()
		startDeviceView()  // an app's view in place of Push's device view (devview.go)
		startPluginracks() // plugin racks for Push's browser, when switched on
		if restoreLEDsAtStart {
			time.Sleep(ledRestoreDelay)
			restorePushLEDs()
		}
	}()
}
