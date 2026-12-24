// pluginracks_http.go — switch, routes and timer for the plugin racks that
// show Live's VST3 plugins in Push's own browser. Work lives in package
// pluginracks; this file holds the on/off setting, one run at a time, and
// the regular check of Live's plugin database.
package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"sync"
	"time"

	"push-manager/pluginracks"
)

// Tests swap these.
var (
	pluginracksSettingsFile = "/data/push-hack/pluginracks/settings.json"
	pluginracksDB           = "/data/.local/share/Ableton/Live Database/Live-plugins-1.db"
	pluginracksSyncFn       = func() pluginracks.Result { return pluginracks.Sync(pluginracksConfig()) }
	pluginracksClearFn      = func() pluginracks.Result { return pluginracks.Clear(pluginracksConfig()) }
	pluginracksMtimeFn      = func() time.Time { return newestMTime(pluginracksWatched...) }
)

// pluginracksWatched: a change in any of these starts a run. Live's database
// is in WAL mode: a new scan lands in -wal, the .db file changes much later.
var pluginracksWatched = []string{pluginracksDB, pluginracksDB + "-wal", pluginFoldersFile}

// newestMTime: latest mod time of the files that exist. Zero when none.
func newestMTime(files ...string) time.Time {
	var m time.Time
	for _, f := range files {
		if st, err := os.Stat(f); err == nil && st.ModTime().After(m) {
			m = st.ModTime()
		}
	}
	return m
}

// Short: a user loads a new plugin seconds after Live starts, and its
// parameter file must be there first. One tick = three stat calls.
const pluginracksTickEvery = 3 * time.Second

func pluginracksConfig() pluginracks.Config {
	return pluginracks.Config{
		DB:          pluginracksDB,
		FoldersFile: pluginFoldersFile,
		CacheFile:   "/data/push-hack/pluginracks/cache.json",
		Roots: map[string]string{
			"instrument": "/data/Music/Ableton/User Library/Presets/Instruments/Plugins",
			"effect":     "/data/Music/Ableton/User Library/Presets/Audio Effects/Plugins",
		},
		Run:         pluginracks.ExecRunner{},
		ConfigRoot:  "/data/Music/Ableton/User Library/Defaults",
		ConfigState: "/data/push-hack/pluginracks/configs.json",
	}
}

// run state; one run at a time. enabled is kept in memory (loaded from the
// settings file on first use) under the same lock that claims a run, so the
// check and the claim cannot be split by a switch.
var pluginracksState struct {
	sync.Mutex
	loaded    bool
	enabled   bool
	running   bool
	last      pluginracks.Result
	lastRun   time.Time
	lastMtime time.Time
}

// Test hook: runs at the start of a run goroutine, before the enabled re-check.
var pluginracksRunHook func()

// enabledLocked: call with the lock held.
func enabledLocked() bool {
	st := &pluginracksState
	if !st.loaded {
		st.loaded = true
		st.enabled = readPluginracksEnabled()
	}
	return st.enabled
}

func readPluginracksEnabled() bool {
	b, err := os.ReadFile(pluginracksSettingsFile)
	if err != nil {
		return false
	}
	var s struct {
		Enabled bool `json:"enabled"`
	}
	if json.Unmarshal(b, &s) != nil {
		return false
	}
	return s.Enabled
}

func savePluginracksEnabled(on bool) error {
	if err := os.MkdirAll(filepath.Dir(pluginracksSettingsFile), 0o755); err != nil {
		return err
	}
	b, _ := json.Marshal(map[string]bool{"enabled": on})
	tmp := pluginracksSettingsFile + ".tmp"
	if err := os.WriteFile(tmp, b, 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, pluginracksSettingsFile)
}

// claimLocked marks a run started. False when one is going. Lock held.
func claimLocked(mtime time.Time) bool {
	st := &pluginracksState
	if st.running {
		return false
	}
	st.running = true
	st.lastMtime = mtime
	return true
}

// runClaimed runs fn in the background; the run is already claimed. A sync
// re-checks the switch under the lock first and skips when it is off. A panic
// is recorded in last, never raised.
func runClaimed(fn func() pluginracks.Result, isSync bool) {
	st := &pluginracksState
	go func() {
		var res pluginracks.Result
		defer func() {
			if r := recover(); r != nil {
				res = pluginracks.Result{Err: asciiOnly(fmt.Sprint("panic: ", r))}
			}
			if res.Err != "" {
				log.Printf("pluginracks: %s", asciiOnly(res.Err))
			}
			for _, e := range res.Errors {
				log.Printf("pluginracks: %s", asciiOnly(e))
			}
			st.Lock()
			st.running = false
			st.last = res
			st.lastRun = time.Now()
			st.Unlock()
		}()
		if pluginracksRunHook != nil {
			pluginracksRunHook()
		}
		if isSync {
			st.Lock()
			on := enabledLocked()
			st.Unlock()
			if !on {
				return
			}
		}
		res = fn()
	}()
}

func pluginracksReply(w http.ResponseWriter, code int, v map[string]interface{}) {
	folderReply(w, code, v)
}

// switchPluginracks turns them on or off and starts the run for it. code: for HTTP.
func switchPluginracks(on bool) (code int, err error) {
	st := &pluginracksState
	st.Lock()
	if st.running {
		st.Unlock()
		return http.StatusConflict, errors.New("a run is going")
	}
	if err := savePluginracksEnabled(on); err != nil {
		st.Unlock()
		return http.StatusInternalServerError, err
	}
	st.loaded, st.enabled = true, on
	fn := pluginracksClearFn
	if on {
		fn = pluginracksSyncFn
	}
	claimLocked(pluginracksMtimeFn())
	st.Unlock()
	runClaimed(fn, on)
	return http.StatusOK, nil
}

// GET  /api/pluginracks — state. POST {"enabled":bool} — switch.
func handlePluginracks(w http.ResponseWriter, r *http.Request) {
	switch r.Method {
	case http.MethodGet:
		st := &pluginracksState
		st.Lock()
		out := map[string]interface{}{
			"enabled": enabledLocked(),
			"running": st.running,
			"last":    st.last,
		}
		if !st.lastRun.IsZero() {
			out["last_run"] = st.lastRun.Format(time.RFC3339)
		} else {
			out["last_run"] = ""
		}
		st.Unlock()
		jsonResponse(w, out)
	case http.MethodPost:
		var req struct {
			Enabled bool `json:"enabled"`
		}
		if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<12)).Decode(&req); err != nil {
			folderFail(w, http.StatusBadRequest, "bad JSON: "+err.Error())
			return
		}
		if code, err := switchPluginracks(req.Enabled); err != nil {
			folderFail(w, code, err.Error())
			return
		}
		jsonResponse(w, map[string]interface{}{"ok": true, "enabled": req.Enabled})
	default:
		http.Error(w, "GET or POST required", http.StatusMethodNotAllowed)
	}
}

// POST /api/pluginracks/rebuild — sync now. 409 when off or running.
func handlePluginracksRebuild(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "POST required", http.StatusMethodNotAllowed)
		return
	}
	st := &pluginracksState
	st.Lock()
	if !enabledLocked() {
		st.Unlock()
		folderFail(w, http.StatusConflict, "plugin racks are off")
		return
	}
	if !claimLocked(pluginracksMtimeFn()) {
		st.Unlock()
		folderFail(w, http.StatusConflict, "a run is going")
		return
	}
	st.Unlock()
	runClaimed(pluginracksSyncFn, true)
	jsonResponse(w, map[string]interface{}{"ok": true})
}

// pluginracksTick: sync when on and Live's database or plugin-folders.json changed since the last run.
func pluginracksTick() {
	m := pluginracksMtimeFn()
	st := &pluginracksState
	st.Lock()
	if !enabledLocked() || (st.lastMtime.Equal(m) && !st.lastRun.IsZero()) || !claimLocked(m) {
		st.Unlock()
		return
	}
	st.Unlock()
	runClaimed(pluginracksSyncFn, true)
}

// startPluginracks: once now, then every tick, if we own the plugins. Call after waitForBootSettle.
func startPluginracks() {
	go func() {
		<-pluginsOurs
		pluginracksTick()
		for range time.Tick(pluginracksTickEvery) {
			pluginracksTick()
		}
	}()
}
