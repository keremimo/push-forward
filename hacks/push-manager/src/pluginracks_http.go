// pluginracks_http.go — switch, routes and timer for the plugin racks that
// show Live's VST3 plugins in Push's own browser. Work lives in package
// pluginracks; this file holds the on/off setting, one run at a time, and
// the 60 s check of Live's plugin database.
package main

import (
	"encoding/json"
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
	pluginracksMtimeFn      = func() time.Time {
		st, err := os.Stat(pluginracksDB)
		if err != nil {
			return time.Time{}
		}
		return st.ModTime()
	}
)

const pluginracksTickEvery = 60 * time.Second

func pluginracksConfig() pluginracks.Config {
	return pluginracks.Config{
		DB:          pluginracksDB,
		FoldersFile: pluginFoldersFile,
		CacheFile:   "/data/push-hack/pluginracks/cache.json",
		Roots: map[string]string{
			"instrument": "/data/Music/Ableton/User Library/Presets/Instruments/Plugins",
			"effect":     "/data/Music/Ableton/User Library/Presets/Audio Effects/Plugins",
		},
		Run: pluginracks.ExecRunner{},
	}
}

// run state; one run at a time.
var pluginracksState struct {
	sync.Mutex
	running   bool
	last      pluginracks.Result
	lastRun   time.Time
	lastMtime time.Time
}

func pluginracksEnabled() bool {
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

// startPluginracksRun runs fn in the background. False when a run is going.
func startPluginracksRun(fn func() pluginracks.Result, mtime time.Time) bool {
	st := &pluginracksState
	st.Lock()
	if st.running {
		st.Unlock()
		return false
	}
	st.running = true
	st.lastMtime = mtime
	st.Unlock()
	go func() {
		res := fn()
		st.Lock()
		st.running = false
		st.last = res
		st.lastRun = time.Now()
		st.Unlock()
	}()
	return true
}

func pluginracksReply(w http.ResponseWriter, code int, v map[string]interface{}) {
	folderReply(w, code, v)
}

// GET  /api/pluginracks — state. POST {"enabled":bool} — switch.
func handlePluginracks(w http.ResponseWriter, r *http.Request) {
	switch r.Method {
	case http.MethodGet:
		st := &pluginracksState
		st.Lock()
		out := map[string]interface{}{
			"enabled": pluginracksEnabled(),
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
		fn := pluginracksClearFn
		if req.Enabled {
			fn = pluginracksSyncFn
		}
		// Claim the run first, so a busy answer leaves the setting alone.
		if !startPluginracksRun(fn, pluginracksMtimeFn()) {
			folderFail(w, http.StatusConflict, "a run is going")
			return
		}
		if err := savePluginracksEnabled(req.Enabled); err != nil {
			folderFail(w, http.StatusInternalServerError, err.Error())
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
	if !pluginracksEnabled() {
		folderFail(w, http.StatusConflict, "plugin racks are off")
		return
	}
	if !startPluginracksRun(pluginracksSyncFn, pluginracksMtimeFn()) {
		folderFail(w, http.StatusConflict, "a run is going")
		return
	}
	jsonResponse(w, map[string]interface{}{"ok": true})
}

// pluginracksTick: sync when on and Live's database changed since the last run.
func pluginracksTick() {
	if !pluginracksEnabled() {
		return
	}
	m := pluginracksMtimeFn()
	st := &pluginracksState
	st.Lock()
	same := st.lastMtime.Equal(m) && !st.lastRun.IsZero()
	st.Unlock()
	if same {
		return
	}
	startPluginracksRun(pluginracksSyncFn, m)
}

// startPluginracks: once now, then every 60 s. Call after waitForBootSettle.
func startPluginracks() {
	pluginracksTick()
	go func() {
		for range time.Tick(pluginracksTickEvery) {
			pluginracksTick()
		}
	}()
}
