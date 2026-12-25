// safestart_http.go -- routes for the start check and "Prepare for update",
// and the quiet start before a system update. Logic: package safestart.
//
//	GET  /api/safestart           is Push Hack's screen on, why not, and at the next start
//	POST /api/safestart/prepare   hacks off now, screen off from the next start
//	POST /api/safestart/on        takes that back, or tries again
package main

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"syscall"
	"time"

	"push-manager/plugins"
	"push-manager/safestart"
)

var safeStart = newSafeStart(pushDisplayDir)

func newSafeStart(dir string) *safestart.Guard {
	g := safestart.New(dir)
	g.Quiet = quietStart.Load
	return g
}

// quietStart: the user prepared a system update before this start. The update
// flashes the screen and MIDI hardware, so we touch neither: web page only.
// Set in main. "Turn it back on" counts from the next start. Ends early only
// when Push3 has the hook all the same (endQuiet).
var quietStart atomic.Bool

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
	switch {
	case turn.job():
		return errPluginJob
	case turn.updates():
		return errUpdateRuns
	case turn.live():
		return errors.New("Live is restarting. Try again when it is done.")
	case turn.held():
		return heldErr()
	}
	return nil
}

var errHacksRun = errors.New("Hacks are being turned off or on. Try again when it is done.")

// heldErr: why "held" is on, for the user.
func heldErr() error {
	if safeStart.Running() || turn.out == "prepare" {
		return errHacksRun
	}
	return errHeld
}

// safeStartDo runs one change, for the routes and the SYSTEM tab
// (ui_safestart.go). "held" keeps jobs, restarts and updates away meanwhile;
// one of them runs now: safestart.Busy. Also in read-only mode: that is about
// files.
func safeStartDo(do func() error) error {
	st := &pluginsState
	st.Lock()
	err := safeStartBlocked()
	st.held = st.held || err == nil
	st.Unlock()
	if err != nil {
		return safestart.Busy(err.Error())
	}
	defer func() {
		st.Lock()
		st.held = false
		st.Unlock()
	}()
	return do()
}

// askSafeStart: a change by who owns it, for the SYSTEM tab. It waits for all hacks: never where the
// screen is drawn or a button is read.
func askSafeStart(path string, own http.HandlerFunc) error {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
	defer cancel()
	return asked(parts.Ask(ctx, "updates", own, http.MethodPost, path, nil))
}

// asked: the refusal in an answer, JSON or plain text.
func asked(status int, answer []byte, err error) error {
	if err != nil || status == http.StatusOK || status == http.StatusAccepted {
		return err
	}
	var a struct{ Error string }
	if json.Unmarshal(answer, &a) != nil || a.Error == "" {
		a.Error = strings.TrimSpace(string(answer))
	}
	return errors.New(a.Error)
}

func safeStartChange(w http.ResponseWriter, r *http.Request, do func() error) {
	if r.Method != http.MethodPost {
		http.Error(w, "POST required", http.StatusMethodNotAllowed)
		return
	}
	err := safeStartDo(do)
	var busy safestart.Busy
	switch {
	case errors.Is(err, safestart.ErrNoGuard):
		folderFail(w, http.StatusNotImplemented, err.Error())
	case errors.As(err, &busy):
		folderFail(w, http.StatusConflict, err.Error())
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

var quietTick = 5 * time.Second // var: tests

// chooseStart: quiet when an update is prepared and Push3 has no hook. Push3
// not there yet (boot) is quiet too. With the hook in Push3 the power cycle
// has not come yet, and Live needs us to give the surface back.
func chooseStart() {
	quiet := safeStart.Updating() && !hookInPush3(safeStart.Proc)
	quietStart.Store(quiet)
	if quiet {
		clearStaleFiles()
	}
}

// hookInPush3: yes only when seen. Cannot be read: no, and then State never
// says "ready".
func hookInPush3(proc string) bool { return safestart.HookIn(proc) == safestart.HookYes }

// clearStaleFiles is clearStaleSurface for a quiet start: some bytes in files
// that are there, nothing mapped or made. Should a hook read them after all
// (maps not readable, old start line), Live has its buttons and screen.
// buttons: Live did not have them.
func clearStaleFiles() (buttons bool) {
	buttons = clearStale(midiFiltFile, midiFiltMagic, 4, midiFiltSize-4)    // intercept, pass list
	clearStale(filepath.Join(pushDisplayDir, "framebuf"), 0x50555348, 8, 4) // mode (core/display/shm.go)
	return buttons
}

// clearStale: was the first byte set?
func clearStale(file string, magic uint32, at int64, n int) (was bool) {
	f, err := os.OpenFile(file, os.O_RDWR|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		return false // never used
	}
	defer f.Close()
	head := make([]byte, 4)
	if _, err := f.ReadAt(head, 0); err != nil || binary.LittleEndian.Uint32(head) != magic {
		return false
	}
	first := make([]byte, 1)
	_, _ = f.ReadAt(first, at)
	if _, err := f.WriteAt(make([]byte, n), at); err != nil {
		log.Printf("safestart: %s: %v", file, err)
	}
	return first[0] != 0
}

// endQuiet waits for a Push3 with the hook: another installer put its own line
// into the start script. Then nothing of the update is safe any more, and Live
// and the hook need us: normal from here. Once.
func endQuiet(hooked func() bool, start func()) {
	for quietStart.Load() {
		if hooked() {
			log.Printf("safestart: Push3 has the hook all the same: normal start")
			quietStart.Store(false)
			parts.Quiet(false)
			start()
			return
		}
		time.Sleep(quietTick)
	}
}

// startScreen: display memory and what draws on it.
func startScreen() {
	if quietStart.Load() {
		return
	}
	// Connect to push-display shared memory (non-fatal if hook not running)
	shm.Ensure()

	// Nobody holds the surface at start (release.go).
	clearStaleSurface()
	screenWorkers()
}

// screenWorkers: Push Hack Home (Shift + Help, surface.go) and the OSD. Both
// are safe without the hook. var: tests
var screenWorkers = func() {
	go runSurface()
	go watchSharedFiles()
	startOSD()
}

// startDevices: all that opens /dev/snd, and what waits with it. Never waits itself.
func startDevices() {
	if quietStart.Load() {
		log.Printf("safestart: prepared for a system update: web page only, no screen, no MIDI")
		proc := safeStart.Proc
		// No clearStaleSurface after it: the quiet start did it, and an app may have the surface by now
		go endQuiet(func() bool { return hookInPush3(proc) }, func() { begin(true) })
		return
	}
	begin(false)
}

func begin(late bool) {
	go func() {
		waitForBootSettle()
		startPluginracks() // plugin racks for Push's browser, when switched on
	}()
	go ownScreen(late)
}

// openDevices. var: tests
var openDevices = func() {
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
		startDeviceView() // an app's view in place of Push's device view (devview.go)
		if restoreLEDsAtStart {
			time.Sleep(ledRestoreDelay)
			restorePushLEDs()
		}
	}()
}
