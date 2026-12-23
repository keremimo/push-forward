// Package plugins installs VST3 plugins with their presets, and removes them.
package plugins

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"sync"
)

const stateVersion = 1

// Store: where things are. Use one per process: mu guards the state file.
type Store struct {
	Dir        string // ours: state.json, tmp/
	VST3Dir    string
	Library    string // User Library, all of it
	PresetRoot string // in Library
	Helper     Helper
	// Chown gives name in r to ableton:users. See ChownTo.
	Chown func(r *os.Root, name string) error
	Check Checker                          // nil: pluginracks.ExecRunner
	HTTP  *http.Client                     // nil: ours
	Free  func(dir string) (uint64, error) // free bytes; nil: ask the system
	Note  func(string)                     // for the user, what a restart did; nil: log

	mu    sync.Mutex
	infos sync.Map // bundle path -> infoAt, see onDisk
}

// Pack: presets we placed in PresetRoot/<Plugin>/<Name>.
type Pack struct {
	Plugin  string            `json:"plugin"`
	ClassID string            `json:"class_id"`
	Name    string            `json:"name"`
	Source  string            `json:"source"` // "recipe" | "user"
	Files   map[string]string `json:"files"`  // full path -> SHA-256
	Same    int               `json:"same"`   // were in the User Library already
	Bad     int               `json:"bad"`
	// paths of Same files that another pack of ours has. That pack goes: the
	// file is ours then. Same files not in here are the user's. Old state: none.
	Shares []string `json:"shares,omitempty"`
	// its plugin is gone, files may be half gone. See dropPacks.
	Removing bool `json:"removing,omitempty"`
}

// Plugin: one we installed.
type Plugin struct {
	ID      string `json:"id"`
	Name    string `json:"name"`
	Version string `json:"version"`
	Phase   string `json:"phase"`         // "restart" | "ready" | "removing" | "staged"
	Was     string `json:"was,omitempty"` // phase before "removing"
	// path -> hashTree. Staged: new ones in Dir/staged, plus the ones of
	// ours in VST3Dir that they replace.
	Bundles map[string]string `json:"bundles"`
	Drop    []string          `json:"drop,omitempty"` // of Bundles: not in the new version, go at the restart
	Classes map[string]string `json:"classes"`        // class ID -> bundle, last path element
	// names of recipe packs the user took away. Next Install that ends well clears it.
	RemovedPacks []string `json:"removed_packs,omitempty"`
}

// Pending: PresetRoot/<Plugin>/<Folder> is ours and not finished. Saved
// before that folder is made. Pack Name in the state = finish it, else remove it.
type Pending struct {
	Plugin string `json:"plugin"`
	Name   string `json:"name"`
	Folder string `json:"folder"`
}

type State struct {
	Plugins []Plugin `json:"plugins"`
	Packs   []Pack   `json:"packs"`
	Pending *Pending `json:"pending,omitempty"`
}

type stateFile struct {
	Version int `json:"version"`
	State
}

// PutIn: names of the plugins that waited for a restart of Live before, and
// are in place after it.
func PutIn(before, after State) (names []string) {
	for _, p := range before.Plugins {
		if p.Phase == phaseReady || p.Phase == phaseRemoving {
			continue
		}
		if i := slices.IndexFunc(after.Plugins, func(q Plugin) bool { return q.ID == p.ID }); i >= 0 && after.Plugins[i].Phase == phaseReady {
			names = append(names, after.Plugins[i].Name)
		}
	}
	return names
}

// NotFound: the user asks for something that is not in the state.
type NotFound string

func (e NotFound) Error() string { return string(e) }

func (s *Store) stateFile() string { return filepath.Join(s.Dir, "state.json") }

// Load: no file = empty. A bad file is an error, never empty: we would
// forget what is ours.
func (s *Store) Load() (State, error) {
	data, err := os.ReadFile(s.stateFile())
	if errors.Is(err, fs.ErrNotExist) {
		return State{}, nil
	}
	if err != nil {
		return State{}, err
	}
	var f stateFile
	if err := json.Unmarshal(data, &f); err != nil {
		return State{}, fmt.Errorf("%s: %v", s.stateFile(), err)
	}
	if f.Version != stateVersion {
		return State{}, fmt.Errorf("%s: unknown version %d", s.stateFile(), f.Version)
	}
	return f.State, nil
}

// save: caller holds mu.
func (s *Store) save(st State) error {
	data, err := json.MarshalIndent(stateFile{stateVersion, st}, "", " ")
	if err != nil {
		return err
	}
	return writeSynced(s.stateFile(), data)
}
