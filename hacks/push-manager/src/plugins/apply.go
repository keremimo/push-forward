package plugins

// apply.go: what happens to bundles while Live is stopped, and what a power
// cut in the middle of that leaves for the next start.

import (
	"errors"
	"fmt"
	"log"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

const (
	phaseReady  = "ready"
	trashPrefix = "trash-" // in tmp/: old bundles, deleted when Live is back
)

func (s *Store) tell(format string, a ...any) {
	if msg := oneLine(fmt.Sprintf(format, a...)); s.Note != nil {
		s.Note(msg)
	} else {
		log.Printf("plugins: %s", msg)
	}
}

// find gives the plugin of this ID, or the one that has a bundle of the
// recipe of this ID: Add gave it another ID.
func (st State) find(id string) int {
	i := slices.IndexFunc(st.Plugins, func(p Plugin) bool { return p.ID == id })
	for _, r := range recipes() {
		if i < 0 && r.ID == id {
			i = slices.IndexFunc(st.Plugins, r.covers)
		}
	}
	return i
}

func (r Recipe) covers(p Plugin) bool {
	for path := range p.Bundles {
		if r.hasBundle(filepath.Base(path)) {
			return true
		}
	}
	return false
}

func (r Recipe) hasBundle(base string) bool {
	return slices.ContainsFunc(r.Package.Bundles, func(b string) bool { return filepath.Base(b) == base })
}

// MarkRemove: plugin goes away at the next ApplyWhileStopped. Install takes it back.
func (s *Store) MarkRemove(id string) error {
	return s.change(func(st *State) error {
		i := st.find(id)
		if i < 0 {
			return NotFound("This plugin was not installed by Push Manager.")
		}
		if p := &st.Plugins[i]; p.Phase != phaseRemoving {
			p.Was, p.Phase = p.Phase, phaseRemoving
		}
		return nil
	})
}

// SeenByLive: Live's own list has these modules, so Live did restart.
func (s *Store) SeenByLive(paths []string) error {
	return s.change(func(st *State) error {
		err := errSame
		for i := range st.Plugins {
			p := &st.Plugins[i]
			if p.Phase == phaseRestart && slices.ContainsFunc(paths, func(path string) bool {
				for b := range p.Bundles {
					if path == b || strings.HasPrefix(path, b+"/") {
						return true
					}
				}
				return false
			}) {
				p.Phase, err = phaseReady, nil
			}
		}
		return err
	})
}

// Finish ends what a stop cut short, or says why it cannot.
func (s *Store) Finish() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	_, err := s.loadFinished()
	return err
}

// trash takes bundles out of the way with a rename. Same file system.
type trash struct {
	dir string
	n   int
}

func (s *Store) newTrash() (*trash, error) {
	tmp := filepath.Join(s.Dir, "tmp")
	if err := os.MkdirAll(tmp, 0o755); err != nil {
		return nil, err
	}
	dir, err := os.MkdirTemp(tmp, trashPrefix)
	return &trash{dir: dir}, err
}

func (t *trash) slot(path string) string {
	t.n++
	return filepath.Join(t.dir, fmt.Sprintf("%d-%s", t.n, filepath.Base(path)))
}

func (t *trash) take(path string) error { return os.Rename(path, t.slot(path)) }

// EmptyTrash deletes what ApplyWhileStopped took out. After Live is back: slow.
func (s *Store) EmptyTrash() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.clearTmp(trashPrefix)
}

// ApplyWhileStopped puts staged bundles in and takes removed ones out, then
// deletes the recipe packs of removed plugins. Live must be stopped. A plugin
// with trouble stays as it is, for the next time.
func (s *Store) ApplyWhileStopped() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.loadFinished()
	if err != nil {
		return err
	}
	t, err := s.newTrash()
	if err != nil {
		return err
	}
	defer os.Remove(t.dir) // when empty
	var errs error
	for _, p := range slices.Clone(st.Plugins) {
		var err error
		p.Bundles, p.Classes = maps.Clone(p.Bundles), maps.Clone(p.Classes)
		stays := true
		switch p.Phase {
		case phaseRestart, phaseReady:
			if p.Phase == phaseReady && len(p.Drop) == 0 {
				continue
			}
			p.Phase = phaseReady
			err = s.dropOld(&p, t)
		case phaseStaged:
			stays, err = s.putIn(&p, t, false)
		case phaseRemoving:
			stays, err = s.takeOut(&p, t)
			if !stays {
				st.dropRecipePacks(p)
			}
		default:
			continue
		}
		st.set(p, stays)
		// one save per plugin: old bundle is in trash until the state knows
		errs = errors.Join(errs, err, s.syncBundles(), s.save(st))
	}
	_, err = s.dropPacks(st)
	return errors.Join(errs, err)
}

// set replaces the entry of p, or drops it. Not in place: st may be shared.
func (st *State) set(p Plugin, stays bool) {
	i := slices.IndexFunc(st.Plugins, func(q Plugin) bool { return q.ID == p.ID })
	st.Plugins = slices.Clone(st.Plugins)
	if stays {
		st.Plugins[i] = p
	} else {
		st.Plugins = slices.Delete(st.Plugins, i, i+1)
	}
}

// syncBundles: renames must be on disk before the state that tells of them.
func (s *Store) syncBundles() error {
	var errs error
	for _, dir := range []string{s.VST3Dir, s.staged()} {
		r, err := os.OpenRoot(dir)
		if os.IsNotExist(err) {
			continue
		}
		if err == nil {
			err = syncDir(r)
			r.Close()
		}
		errs = errors.Join(errs, err)
	}
	return errs
}

func isTree(path, hash string) bool {
	got, err := hashTree(path)
	return err == nil && got == hash
}

// putIn moves p's staged bundles to VST3Dir. holes: only where no bundle is,
// Live may run. Staged bundle lost or damaged: p goes back to what is there.
func (s *Store) putIn(p *Plugin, t *trash, holes bool) (stays bool, errs error) {
	var good []string
	lost, moved := false, false
	for _, path := range slices.Sorted(maps.Keys(p.Bundles)) {
		if filepath.Dir(path) != s.staged() {
			continue
		}
		to, hash := filepath.Join(s.VST3Dir, filepath.Base(path)), p.Bundles[path]
		switch {
		case isTree(path, hash):
			good = append(good, path)
			continue
		case isTree(to, hash): // cut after the rename, before the save
			p.Bundles[to] = hash
		default:
			lost = true
		}
		delete(p.Bundles, path)
		if exists(path) { // damaged
			errs = errors.Join(errs, t.take(path))
		}
	}
	for _, path := range good {
		to := filepath.Join(s.VST3Dir, filepath.Base(path))
		var err error
		switch {
		case !exists(to) || !holes && !lost:
			if err = s.swap(p, path, t); err == nil {
				moved = true
			}
		case lost:
			if err = t.take(path); err == nil {
				delete(p.Bundles, path)
			}
		}
		errs = errors.Join(errs, err)
	}

	if lost {
		s.tell("%s could not be replaced: the new files are gone. Install it again.", p.Name)
		p.Version, p.Drop = "", nil // so that Install does it again
		maps.DeleteFunc(p.Bundles, func(path, _ string) bool { return !exists(path) })
		maps.DeleteFunc(p.Classes, func(_, base string) bool { return !exists(filepath.Join(s.VST3Dir, base)) })
	}
	if !s.waits(*p) {
		p.Phase = phaseReady
		if holes && moved { // Live may have started before
			p.Phase = phaseRestart
		}
		if !holes && !lost {
			errs = errors.Join(errs, s.dropOld(p, t))
		}
	}
	return len(p.Bundles) > 0, errs
}

func (s *Store) waits(p Plugin) bool {
	for path := range p.Bundles {
		if filepath.Dir(path) == s.staged() {
			return true
		}
	}
	return false
}

// swap moves one staged bundle in. The one there goes to trash when it is
// ours, else to replaced/. On error it is back.
func (s *Store) swap(p *Plugin, path string, t *trash) error {
	base := filepath.Base(path)
	to, keep := filepath.Join(s.VST3Dir, base), filepath.Join(s.Dir, "replaced")
	out := ""
	switch hash, ours := p.Bundles[to]; {
	case !exists(to):
	case ours && isTree(to, hash):
		out = t.slot(to)
	default:
		if err := os.MkdirAll(keep, 0o755); err != nil {
			return err
		}
		if out = filepath.Join(keep, base); exists(out) {
			if err := t.take(out); err != nil {
				return err
			}
		}
	}
	if out != "" {
		if err := os.Rename(to, out); err != nil {
			return err
		}
	}
	if err := os.Rename(path, to); err != nil {
		if out != "" {
			err = errors.Join(err, os.Rename(out, to))
		}
		return err
	}
	if filepath.Dir(out) == keep {
		s.tell("Your own copy of %s is now in %s.", base, keep)
	}
	p.Bundles[to] = p.Bundles[path]
	delete(p.Bundles, path)
	return nil
}

// dropOld takes out bundles of ours that the new version does not have.
func (s *Store) dropOld(p *Plugin, t *trash) error {
	var errs error
	for _, path := range p.Drop {
		if isTree(path, p.Bundles[path]) {
			if err := t.take(path); err != nil {
				errs = errors.Join(errs, err)
				continue // stays ours, goes with the plugin
			}
		}
		delete(p.Bundles, path)
	}
	p.Drop = nil
	return errs
}

// takeOut moves p's bundles to trash. A changed one stays and is the user's.
func (s *Store) takeOut(p *Plugin, t *trash) (stays bool, errs error) {
	for _, path := range slices.Sorted(maps.Keys(p.Bundles)) {
		switch {
		case !exists(path):
		case filepath.Dir(path) == s.staged() || isTree(path, p.Bundles[path]):
			if err := t.take(path); err != nil {
				errs = errors.Join(errs, err)
				continue
			}
		default:
			s.tell("%s was changed, so it stays. Push Manager does not manage it any more.", filepath.Base(path))
		}
		delete(p.Bundles, path)
	}
	return len(p.Bundles) > 0, errs
}

// dropRecipePacks marks them. In the same save as the plugin: a power cut
// must not leave presets that nobody removes.
func (st *State) dropRecipePacks(p Plugin) {
	st.Packs = slices.Clone(st.Packs)
	for i := range st.Packs {
		if q := &st.Packs[i]; q.Plugin == cleanName(p.Name) && q.Source == "recipe" {
			q.Removing = true
		}
	}
}

// dropPacks deletes the marked packs. Gives the state after that. Caller holds mu.
func (s *Store) dropPacks(st State) (State, error) {
	var errs error
	for _, p := range st.Packs {
		if !p.Removing {
			continue
		}
		next, kept, err := s.removePack(st, p.Plugin, p.Name)
		if err != nil {
			errs = errors.Join(errs, err)
			continue
		}
		st = next
		if kept > 0 {
			s.tell("%s: %s from %s stay, because you changed them.", p.Plugin, count(kept, "preset"), p.Name)
		}
	}
	return st, errs
}

// settled gives the state for an install: nothing half done in it. A pack
// that cannot go now stays marked and does not count.
func (s *Store) settled() (State, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.loadFinished()
	if err != nil {
		return st, err
	}
	st, err = s.dropPacks(st)
	if err != nil {
		log.Printf("plugins: %v", err)
	}
	return st, nil
}

// fillHoles: a power cut between two renames left no bundle at all.
func (s *Store) fillHoles(st State) (State, error) {
	var errs error
	for _, p := range slices.Clone(st.Plugins) {
		if p.Phase != phaseStaged || !s.waits(p) {
			continue
		}
		t, err := s.newTrash()
		if err != nil {
			return st, errors.Join(errs, err)
		}
		was := p
		p.Bundles, p.Classes = maps.Clone(p.Bundles), maps.Clone(p.Classes)
		stays, err := s.putIn(&p, t, true)
		errs = errors.Join(errs, err)
		if stays && p.Phase == was.Phase && maps.Equal(p.Bundles, was.Bundles) {
			continue
		}
		st.set(p, stays)
		errs = errors.Join(errs, s.syncBundles(), s.save(st))
	}
	return st, errs
}
