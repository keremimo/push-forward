package main

// vst3.go -- routes for the VST3 scan switch. Logic: vst3scan package.
//
//	GET  /api/vst3                 state: on | off | unknown, plugin count
//	POST /api/vst3 {"enabled":b}   change the flag, restart the Push stack

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"

	"push-manager/vst3scan"
)

var vst3 = newVst3()

// newVst3 wires the switch. Before Live stops, MIDI intercept goes off and the
// Shadow UI closes, as /api/display/mode does when an app takes the screen:
// the restart would leave both half-dead (Shadow UI drawing on a screen that
// Push3 is about to rebuild, intercept holding the MIDI Push3 needs back).
func newVst3() *vst3scan.Ctl {
	c := vst3scan.New()
	c.Running = liveRunning
	c.Planned = func() error { return safeStart.Planned() }
	c.BeforeStop = func() {
		if filt := ensureMidiFilt(); filt != nil {
			filt[4] = 0
		}
		shadowUIStop()
	}
	return c
}

// errHeld: a removal, the rest of a restart, or Prepare for update
var errHeld = errors.New("Something else is being changed. Try again in a moment.")

var errPluginJob = errors.New("A plugin job is running. Try again when it is done.")

// switchVst3: the one way to the switch, for the page and the Shadow UI.
// Not during a plugin job: it would lose Live in the middle of its work.
func switchVst3(want bool) (restarting bool, err error) {
	st := &pluginsState
	st.Lock()
	defer st.Unlock() // no job may start before busy is set
	if st.job.Running {
		return false, errPluginJob
	}
	if st.held {
		return false, heldErr()
	}
	if updateRunningFn() { // it restarts us: Live would stay stopped
		return false, errUpdateRuns
	}
	return vst3.Set(want)
}

// liveRunning: Live, or what will start it: Push3 and its launcher.
func liveRunning() bool {
	files, _ := filepath.Glob("/proc/[0-9]*/cmdline")
	for _, f := range files {
		raw, err := os.ReadFile(f)
		if err != nil {
			continue
		}
		for _, name := range []string{"/opt/push3/Live", "/opt/push3/Push3", "push3-launcher"} {
			if strings.Contains(string(raw), name) {
				return true
			}
		}
	}
	return false
}

// uptime of the system. Not readable: long.
func uptime() time.Duration {
	var up float64
	data, err := os.ReadFile("/proc/uptime")
	if err == nil {
		_, err = fmt.Sscanf(string(data), "%f", &up)
	}
	if err != nil {
		return 24 * time.Hour
	}
	return time.Duration(up * float64(time.Second))
}

func handleVst3(w http.ResponseWriter, r *http.Request) {
	switch r.Method {
	case http.MethodGet:
		jsonResponse(w, vst3.State())
	case http.MethodPost:
		var req struct {
			Enabled *bool `json:"enabled"`
		}
		if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4096)).Decode(&req); err != nil && err != io.EOF || req.Enabled == nil {
			http.Error(w, "bad JSON: need {\"enabled\": bool}", http.StatusBadRequest)
			return
		}
		restarting, err := switchVst3(*req.Enabled)
		switch {
		case err == nil:
			jsonResponse(w, map[string]interface{}{"restarting": restarting})
		case errors.Is(err, vst3scan.ErrBusy), errors.Is(err, errPluginJob), errors.Is(err, errUpdateRuns),
			errors.Is(err, errHeld), errors.Is(err, errHacksRun):
			http.Error(w, err.Error(), http.StatusConflict)
		case errors.Is(err, vst3scan.ErrLayout), errors.Is(err, vst3scan.ErrNoFile):
			http.Error(w, err.Error(), http.StatusUnprocessableEntity)
		default:
			http.Error(w, err.Error(), http.StatusInternalServerError)
		}
	default:
		http.Error(w, "GET or POST only", http.StatusMethodNotAllowed)
	}
}
