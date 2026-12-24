// plugins_http.go -- routes for the Plugins page: list, install, add, remove,
// and the Live restart that puts plugins in and out. Work lives in package
// plugins, the state of the one job in plugins_job.go.
//
//	GET  /api/plugins                               rows, job, scan, restart_needed
//	POST /api/plugins/install      {"id"}           job: plugin and presets of a recipe
//	POST /api/plugins/add          multipart        job: files of the user (plugins_upload.go)
//	POST /api/plugins/cancel                        stop the job
//	POST /api/plugins/remove       {"id"}           goes away at the next /restart
//	POST /api/plugins/pack/remove  {"plugin","pack"}
//	POST /api/plugins/restart                       restart Live
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"slices"
	"strings"
	"time"

	"push-manager/plugins"
	"push-manager/vst3scan"
)

// GET /api/plugins. No helper runs, no hashing: the page asks every second.
func handlePlugins(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		http.Error(w, "GET required", http.StatusMethodNotAllowed)
		return
	}
	st := &pluginsState
	st.Lock()
	s, err, ready, job := st.store, st.err, st.ready, st.job
	st.Unlock()
	if job.Notes == nil {
		job.Notes = []string{}
	}
	rows, restarting := []plugins.Row{}, pluginsBusyFn()
	var state plugins.State
	needs := false
	switch {
	case err != nil:
	case s == nil:
		err = errStarting
	default:
		if state, err = s.Load(); err == nil {
			rows = s.Rows(state, pluginsRecipes())
			needs = s.Moving(state).NeedsRestart()
			if job.Running { // it may be getting them
				for i := range rows {
					rows[i].Missing = plugins.NoneMissing()
				}
			}
			idle := ready && !job.Running && !restarting
			if idle && state.Pending != nil && !config.Settings.ReadOnly {
				err = s.Finish() // it blocks every change: say why
			}
			if idle && state.InPhase("restart") && !config.Settings.ReadOnly {
				lookForPlugins(s)
			}
		}
	}
	msg := pluginsStartErr()
	if err != nil {
		msg = strings.TrimSpace(msg + " " + err.Error())
	}
	jsonResponse(w, map[string]any{
		"rows": rows, "job": job, "scan": pluginsScanFn(), "restart_needed": needs,
		"restarting": restarting, "error": msg,
	})
}

// pluginsPost: POST only, not in read-only mode, small JSON body into req
// (nil: no body). Other web sites: refused before, origin.go. False: answered already.
func pluginsPost(w http.ResponseWriter, r *http.Request, req any) bool {
	if r.Method != http.MethodPost {
		http.Error(w, "POST required", http.StatusMethodNotAllowed)
		return false
	}
	if config.Settings.ReadOnly {
		folderFail(w, http.StatusForbidden, "read-only mode")
		return false
	}
	if req != nil {
		if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4096)).Decode(req); err != nil {
			folderFail(w, http.StatusBadRequest, "bad JSON: "+err.Error())
			return false
		}
	}
	return true
}

func handlePluginsInstall(w http.ResponseWriter, r *http.Request) {
	var req struct{ ID string }
	if !pluginsPost(w, r, &req) {
		return
	}
	rs := pluginsRecipes()
	i := slices.IndexFunc(rs, func(r plugins.Recipe) bool { return r.ID == req.ID })
	if i < 0 {
		folderFail(w, http.StatusNotFound, "There is no such plugin in the list.")
		return
	}
	if rs[i].IsWindows() {
		folderFail(w, http.StatusConflict, plugins.ErrWindows.Error())
		return
	}
	ctx, s, code, err := claimPluginJob("install", rs[i].ID, "Starting")
	if err != nil {
		folderFail(w, code, err.Error())
		return
	}
	go runPluginJob(true, func() (plugins.Result, error) { return s.Install(ctx, rs[i], reportPluginJob) })
	jsonResponse(w, map[string]any{"ok": true})
}

// noWindows: the Rust part never answers here.
func noWindows(w http.ResponseWriter, r *http.Request) {
	folderFail(w, http.StatusConflict, plugins.ErrWindows.Error())
}

// POST /api/plugins/cancel: the job ends at its next step. A helper that
// runs is not cut off: up to 5 minutes, "stopping" is true until then.
func handlePluginsCancel(w http.ResponseWriter, r *http.Request) {
	if !pluginsPost(w, r, nil) {
		return
	}
	st := &pluginsState
	st.Lock()
	running := st.job.Running
	if running {
		st.job.Stopping = true
		st.cancel()
	}
	st.Unlock()
	if !running {
		folderFail(w, http.StatusConflict, "No job is running.")
		return
	}
	jsonResponse(w, map[string]any{"ok": true})
}

func handlePluginsRemove(w http.ResponseWriter, r *http.Request) {
	var req struct{ ID string }
	if pluginsPost(w, r, &req) {
		pluginsHeld(w, func(s *plugins.Store) (map[string]any, error) { return nil, s.MarkRemove(req.ID) })
	}
}

func handlePluginsPackRemove(w http.ResponseWriter, r *http.Request) {
	var req struct{ Plugin, Pack string }
	if pluginsPost(w, r, &req) {
		pluginsHeld(w, func(s *plugins.Store) (map[string]any, error) {
			kept, err := s.RemovePack(req.Plugin, req.Pack)
			return map[string]any{"kept": kept}, err // changed by the user
		})
	}
}

// pluginsHeld does a short change. No job and no restart starts meanwhile.
func pluginsHeld(w http.ResponseWriter, do func(*plugins.Store) (map[string]any, error)) {
	st := &pluginsState
	st.Lock()
	code, err := pluginsBlocked()
	s := st.store
	st.held = st.held || err == nil
	st.Unlock()
	if err != nil {
		folderFail(w, code, err.Error())
		return
	}
	defer func() {
		st.Lock()
		st.held = false
		st.Unlock()
	}()
	out, err := do(s)
	var unknown plugins.NotFound
	switch {
	case errors.As(err, &unknown):
		folderFail(w, http.StatusNotFound, err.Error())
	case err != nil:
		folderFail(w, http.StatusInternalServerError, err.Error())
	default:
		if out == nil {
			out = map[string]any{}
		}
		out["ok"] = true
		jsonResponse(w, out)
	}
}

// POST /api/plugins/restart: restart Live, plugins go in and out meanwhile.
// Turns VST3 scanning on when it is off and one of ours needs it.
func handlePluginsRestart(w http.ResponseWriter, r *http.Request) {
	if !pluginsPost(w, r, nil) {
		return
	}
	st := &pluginsState
	st.Lock()
	defer st.Unlock() // no job may start before busy is set
	if code, err := pluginsBlocked(); err != nil {
		folderFail(w, code, err.Error())
		return
	}
	s := st.store
	state, err := s.Load()
	if err != nil {
		folderFail(w, http.StatusInternalServerError, err.Error())
		return
	}
	scan := s.Moving(state).InPhase("restart", "ready", "staged") && pluginsScanFn() == "off"
	err = pluginsRestartFn(scan, func(ctx context.Context) (err error) {
		defer func() {
			if r := recover(); r != nil {
				err = fmt.Errorf("panic: %v", r)
			}
			if err != nil {
				addPluginError(err)
			}
			st.Lock()
			st.held = true // until the rest is done
			st.Unlock()
			go pluginsAfterRestart(s, pluginsBusyFn)
		}()
		defer keepNewest(s, state) // safestart_http.go
		return s.ApplyWhileStopped(ctx)
	})
	switch {
	case err == nil:
		jsonResponse(w, map[string]any{"ok": true})
	case errors.Is(err, vst3scan.ErrBusy):
		folderFail(w, http.StatusConflict, "Live is restarting.")
	case errors.Is(err, vst3scan.ErrLayout), errors.Is(err, vst3scan.ErrNoFile):
		folderFail(w, http.StatusUnprocessableEntity, err.Error())
	default:
		folderFail(w, http.StatusInternalServerError, err.Error())
	}
}

// pluginsAfterRestart: slow deletes wait until Live is back. Ends "held".
func pluginsAfterRestart(s *plugins.Store, busy func() bool) {
	st := &pluginsState
	defer func() {
		if r := recover(); r != nil {
			log.Printf("plugins: old files: panic: %v", r)
		}
		st.Lock()
		st.held = false
		st.Unlock()
	}()
	for busy() {
		time.Sleep(200 * time.Millisecond)
	}
	if err := s.Tidy(); err != nil {
		log.Printf("plugins: old files: %v", err)
		addPluginError(err)
	}
}
