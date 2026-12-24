// plugins_job.go -- the Store with the real paths, one job at a time, and what
// a job turns on so that a plugin shows up on Push. Routes: plugins_http.go.
package main

import (
	"context"
	"errors"
	"fmt"
	"log"
	"net/http"
	"os"
	"os/user"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"push-manager/pluginracks"
	"push-manager/plugins"
)

// Tests swap these.
var (
	pushDisplayDir   = "/data/push-hack/hacks/push-display"
	pluginsRecipes   = plugins.Recipes
	pluginsRestartFn = func(scan bool, whileStopped func(context.Context) error) error {
		return vst3.Restart(scan, whileStopped)
	}
	pluginsBusyFn    = func() bool { return vst3.Busy() }
	pluginsScanFn    = func() string { return vst3.State().State }
	pluginsStartErr  = func() string { return vst3.StartError() }
	pluginsRecoverFn = func() { vst3.Recover(uptime()) }
	pluginsLiveFirst = func() bool { return vst3.LiveFirst(uptime()) }
	pluginsDBTimeFn  = func() time.Time { return newestMTime(pluginracksDB, pluginracksDB+"-wal") }
	pluginsListFn    = func() ([]pluginracks.Plugin, error) { return pluginracks.ExecRunner{}.List(pluginracksDB) }
)

// pluginJob: the job that runs, or the last one. Notes and Error stay until
// the next one starts; a Live restart adds to them.
type pluginJob struct {
	Running  bool     `json:"running"`
	Stopping bool     `json:"stopping"`
	What     string   `json:"what"` // "install" | "add" | ""
	ID       string   `json:"id"`   // recipe, with "install"
	Step     string   `json:"step"`
	Done     int64    `json:"done"`
	Total    int64    `json:"total"` // 0: not known
	Notes    []string `json:"notes"`
	Error    string   `json:"error"`
}

var pluginsState struct {
	sync.Mutex
	store  *plugins.Store // nil: err says why
	err    error
	ready  bool // CleanUp is done
	held   bool // a removal is going on, the rest of a restart, or Prepare for update
	job    pluginJob
	cancel context.CancelFunc
	// Live's plugin database at the last look
	seen    time.Time
	looking bool
}

// newPluginsStore: the real paths.
func newPluginsStore() (*plugins.Store, error) {
	u, err := user.Lookup("ableton")
	if err != nil {
		return nil, err
	}
	g, err := user.LookupGroup("users")
	if err != nil {
		return nil, err
	}
	uid, err := strconv.Atoi(u.Uid)
	if err != nil {
		return nil, err
	}
	gid, err := strconv.Atoi(g.Gid)
	if err != nil {
		return nil, err
	}
	const library = "/data/Music/Ableton/User Library"
	return &plugins.Store{
		Dir:        "/data/push-hack/plugins",
		VST3Dir:    "/data/.vst3",
		Library:    library,
		PresetRoot: library + "/Plugin Presets",
		Helper:     plugins.ExecHelper{},
		Chown:      plugins.ChownTo(uid, gid),
	}, nil
}

// startPlugins ends what a stop cut short. No change is accepted before
// that. Not after waitForBootSettle: better before Live looks for plugins.
func startPlugins() {
	s, err := newPluginsStore()
	if err != nil {
		err = fmt.Errorf("Plugins cannot be installed on this system: %w", err)
		log.Printf("plugins: %v", err)
	}
	beginPlugins(s, err)
}

// beginPlugins: plugins in place, then Live, then the slow rest. Jobs are
// accepted after all of it. But when we died while Live was stopped, and no boot
// brings it, Live comes first: hashing a big plugin takes time. That plugin then
// shows after one more restart.
func beginPlugins(s *plugins.Store, err error) {
	if s != nil {
		s.Note = addPluginNote
	}
	st := &pluginsState
	st.Lock()
	st.store, st.err, st.ready = s, err, false
	st.Unlock()
	liveFirst := pluginsLiveFirst()
	if err == nil && !liveFirst {
		logged("empty places", s.FillEmpty)
	}
	pluginsRecoverFn() // Live, when we died while it was stopped
	if err != nil {
		return
	}
	if liveFirst {
		logged("empty places", s.FillEmpty)
	}
	logged("clean up", s.CleanUp)
	st.Lock()
	st.ready = true
	st.Unlock()
}

// logged: trouble at start-up, also a panic, only goes to the log.
func logged(what string, do func() error) {
	defer func() {
		if r := recover(); r != nil {
			log.Printf("plugins: %s: panic: %v", what, r)
		}
	}()
	if err := do(); err != nil {
		log.Printf("plugins: %s: %v", what, err)
	}
}

func addPluginNote(note string) {
	log.Printf("plugins: %s", note)
	st := &pluginsState
	st.Lock()
	defer st.Unlock()
	st.job.Notes = append(slices.Clone(st.job.Notes), note)
}

func addPluginError(err error) {
	st := &pluginsState
	st.Lock()
	defer st.Unlock()
	if st.job.Error != "" {
		st.job.Error += "; "
	}
	st.job.Error += err.Error()
}

// pluginsBlocked: may a change start now? Lock held. code 0 = yes.
func pluginsBlocked() (code int, err error) {
	st := &pluginsState
	switch {
	case st.err != nil:
		return http.StatusServiceUnavailable, st.err
	case !st.ready:
		return http.StatusConflict, errors.New("Push Manager is still starting. Try again in a moment.")
	case st.job.Running:
		return http.StatusConflict, errors.New("Another job is running.")
	case updateRunningFn():
		return http.StatusConflict, errUpdateRuns
	case pluginsBusyFn():
		return http.StatusConflict, errors.New("Live is restarting.")
	case st.held:
		return http.StatusConflict, heldErr()
	}
	return 0, nil
}

// claimPluginJob starts the state of a new job. code 0 = go on.
func claimPluginJob(what, id, step string) (ctx context.Context, s *plugins.Store, code int, err error) {
	st := &pluginsState
	st.Lock()
	defer st.Unlock()
	if code, err := pluginsBlocked(); err != nil {
		return nil, nil, code, err
	}
	ctx, st.cancel = context.WithCancel(context.Background())
	st.job = pluginJob{Running: true, What: what, ID: id, Step: step}
	return ctx, st.store, 0, nil
}

func reportPluginJob(step string, done, total int64) {
	st := &pluginsState
	st.Lock()
	defer st.Unlock()
	st.job.Step, st.job.Done, st.job.Total = step, done, total
}

// endPluginJob: res and err stay visible until the next job.
func endPluginJob(res plugins.Result, err error) {
	seen := pluginsDBTimeFn() // only a later change can come from a restart
	st := &pluginsState
	st.Lock()
	defer st.Unlock()
	st.cancel()
	j := &st.job
	j.Running, j.Stopping, j.Step, j.Done, j.Total = false, false, "", 0, 0
	j.Notes = append(slices.Clone(j.Notes), res.Notes...)
	if err != nil {
		j.Error = strings.Replace(err.Error(), "stopped: "+context.Canceled.Error(), "stopped.", 1)
		log.Printf("plugins: %s: %v", j.What, err)
	}
	if len(res.Plugins) > 0 {
		st.seen = seen
	}
}

// runPluginJob does the claimed job. A panic is recorded, never raised.
// always: turn on what plugins need also when none was put in.
func runPluginJob(always bool, do func() (plugins.Result, error)) {
	var res plugins.Result
	var err error
	defer func() {
		if r := recover(); r != nil {
			err = fmt.Errorf("panic: %v", r)
		}
		endPluginJob(res, err)
	}()
	if res, err = do(); err == nil && (always || len(res.Plugins) > 0) {
		res.Notes = append(res.Notes, turnOnForPlugins()...)
	}
}

// turnOnForPlugins: without these two a plugin installs and does not show up
// on Push. Gives notes: what changed, what could not be done.
func turnOnForPlugins() (notes []string) {
	flag := filepath.Join(pushDisplayDir, "show-plugins")
	if fi, err := os.Stat(pushDisplayDir); err != nil || !fi.IsDir() {
		notes = append(notes, "Push Display is not installed, so Push does not show its Plugins category.")
	} else if _, err := os.Stat(flag); err != nil {
		if err := os.WriteFile(flag, nil, 0o644); err != nil {
			notes = append(notes, "Push's own Plugins category could not be turned on: "+err.Error())
		} else {
			notes = append(notes, "Push's own Plugins category is on from the next restart.")
		}
	}
	pluginracksState.Lock()
	on := enabledLocked()
	pluginracksState.Unlock()
	if !on {
		if _, err := switchPluginracks(true); err != nil {
			notes = append(notes, "Racks and encoders on Push could not be turned on: "+err.Error())
		} else {
			notes = append(notes, "Racks and encoders on Push are on now.")
		}
	}
	return notes
}

// lookForPlugins: a power cycle also makes Live find new plugins, and nobody
// tells us. Asks Live's database in the background, once per change of it.
func lookForPlugins(s *plugins.Store) {
	now := pluginsDBTimeFn()
	st := &pluginsState
	st.Lock()
	defer st.Unlock()
	if st.looking || st.job.Running || now.IsZero() || now.Equal(st.seen) {
		return
	}
	st.looking, st.seen = true, now
	ask := pluginsListFn
	go func() {
		defer func() {
			if r := recover(); r != nil {
				log.Printf("plugins: Live's plugin list: panic: %v", r)
			}
			st.Lock()
			st.looking = false
			st.Unlock()
		}()
		list, err := ask()
		if err == nil {
			var paths []string
			for _, p := range list {
				paths = append(paths, p.Path)
			}
			err = s.SeenByLive(paths)
		}
		if err != nil {
			log.Printf("plugins: Live's plugin list: %v", err)
		}
	}()
}
