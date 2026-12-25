// turns.go -- one thing at a time: jobs and changes with plugins, restarts of Live, updates, Prepare
// for update. And who owns the plugins, the Rust part or we: only the owner reads and writes their
// files (plans/2026-12-24-rust-push-manager-plugins.md, decisions 2 and 3).
package main

import (
	"context"
	"errors"
	"log"
	"net/http"
	"time"

	"push-manager/plugins"
	"push-manager/rustpart"
)

// turns: what the Rust part does with plugins now. Our own copy has its job and "held" in
// pluginsState. The lock of that one is for both.
type turns struct {
	out      string    // job, change, restart, update, prepare. "": nothing
	recovers bool      // beside all others
	left     bool      // it died in the middle: the guard may have to start Live
	helper   time.Time // until then the helper of an update can be at work: the part died in it
}

// helperTime: the helper restarts us in some seconds. If not, the user can go on after this.
const helperTime = 30 * time.Second

var turn turns

// guardTime: so long after a stop we believe that somebody starts Live.
const guardTime = 180 * time.Second

// var: tests
var pluginsGuardFn = func() bool { return vst3.Guarded(guardTime) }

func (t *turns) job() bool { return pluginsState.job.Running || t.out == "job" }

func (t *turns) live() bool {
	return pluginsBusyFn() || t.out == "restart" || t.recovers || t.left && pluginsGuardFn()
}

func (t *turns) held() bool {
	return pluginsState.held || t.out == "change" || t.out == "prepare"
}

func (t *turns) updates() bool {
	return updateRunningFn() || t.out == "update" || time.Now().Before(t.helper)
}

// blocked: why no work with plugins can begin. Lock held.
func (t *turns) blocked() error {
	switch {
	case t.job():
		return errors.New("Another job is running.")
	case t.updates():
		return errUpdateRuns
	case t.live():
		return errors.New("Live is restarting.")
	case t.held():
		return heldErr()
	}
	return nil
}

// take gives the Rust part its turn, or a text for the user. It has looked at its own work before.
// recover: Live is off since a Push Manager that died. Never refused, and nothing of the screen
// changes: it only keeps updates and Prepare away.
func (t *turns) take(do string) (refused string) {
	st := &pluginsState
	st.Lock()
	var err error
	switch do {
	case "job", "change", "restart":
		err = t.blocked()
	case "update":
		if err = updateBlocked(); err == nil && t.updates() {
			err = errUpdateRuns
		}
	case "prepare":
		err = safeStartBlocked()
	case "recover":
	default:
		err = errHeld
	}
	switch {
	case err != nil:
	case do == "recover":
		t.recovers, t.left = true, false
	default:
		t.out, t.left = do, false
	}
	st.Unlock()
	if err != nil {
		return err.Error()
	}
	if do == "restart" && screenIsOurs() { // it stops Live soon after our yes. Its own screen it frees itself
		logged("before the restart", func() error { vst3.BeforeStop(); return nil })
	}
	return ""
}

// over: died = the Rust part ended with the turn. Its process is gone.
func (t *turns) over(do string, died bool) {
	st := &pluginsState
	st.Lock()
	defer st.Unlock()
	switch do {
	case "recover":
		t.recovers, t.left = false, died
	case "update":
		if t.out = ""; died {
			t.helper = time.Now().Add(helperTime)
		}
	case "prepare":
		t.out = ""
	default:
		t.out, t.left = "", died
	}
}

// ── the owner ──────────────────────────────────────────────────────────────

// pluginsOurs is closed when we are the owner.
var pluginsOurs = make(chan struct{})

func pluginsAreOurs() bool {
	select {
	case <-pluginsOurs:
		return true
	default:
		return false
	}
}

// ownPlugins makes us the owner of the plugins, until we end, and begins with their files as after
// a start. Comes back when we are it. Once.
func ownPlugins() {
	takeOwnerLock("/data/push-hack/plugins")
	pluginracksState.Lock()
	pluginracksState.loaded = false // others could change the switch
	pluginracksState.Unlock()
	close(pluginsOurs)
	go startPlugins() // ends plugin work that a power cut stopped (plugins_job.go)
}

var ownerTry = time.Second // var: tests

// ownerRelease is never called, only kept: it holds the file of the lock open. Nobody has the file:
// the garbage collector closes it, and then a second owner can come.
var ownerRelease func()

func takeOwnerLock(dir string) {
	said := ""
	for {
		release, err := plugins.OwnerLock(dir)
		if err == nil {
			ownerRelease = release
			return
		}
		if said != err.Error() {
			said = err.Error()
			log.Printf("plugins: %v. Trying again each second", err)
		}
		time.Sleep(ownerTry)
	}
}

// takeOver: the Rust part is not used for this slice.
func takeOver(slice, configPath string) {
	switch slice {
	case "plugins":
		ownPlugins()
	case "updates":
		startUpdateChecker(configPath)
	case "presets":
		ownPresets()
	case "screen":
		close(screenOurs)
	}
}

// ours: a route of the plugins in Go. Before we are the owner nothing may change.
func ours(h http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodGet || pluginsAreOurs() {
			h(w, r)
			return
		}
		folderFail(w, http.StatusConflict, errStarting.Error())
	}
}

var errStarting = errors.New("Push Manager is still starting. Try again in a moment.")

// askVst3 asks the owner for the scan switch, for the PLUGINS tab. It can take seconds: never where
// the screen is drawn or a button is read. var: tests
var askVst3 = func(method string, body []byte) (int, []byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	return parts.Ask(ctx, "plugins", ours(handleVst3), method, "/api/vst3", body)
}

// pluginsPaths: for the Rust part. The same as our own code has.
func pluginsPaths() *rustpart.Paths {
	return &rustpart.Paths{
		Dir:         "/data/push-hack/plugins",
		VST3:        "/data/.vst3",
		Library:     "/data/Music/Ableton/User Library",
		Configs:     "/data/.config/Ableton",
		Database:    pluginracksDB,
		Folders:     pluginFoldersFile,
		Racks:       "/data/push-hack/pluginracks",
		PushDisplay: pushDisplayDir,
		Backup:      "/data/push-hack/backup/Preferences.cfg.bak",
		Marker:      "/data/push-hack/plugins/live-stopped",
	}
}
