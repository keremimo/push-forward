package plugins

// apply.go: what happens to bundles while Live is stopped, and what a power
// cut in the middle of that leaves for the next start.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"log"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

const (
	phaseReady  = "ready"
	trashPrefix = "trash-" // in tmp/: old bundles, deleted when Live is back
)

// var: tests. How long Live may be kept stopped.
var applyTime = 20 * time.Second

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

// errLate: Live must start now, and somebody else may do it. No bundle moves
// any more.
var errLate = errors.New("no time left")

// trash takes bundles out of the way with a rename. Same file system.
type trash struct {
	ctx context.Context // ended: no rename any more
	dir string
	n   int
}

// late is asked right before each rename of a bundle. Not between old one out
// and new one in: its place would stay empty.
func (t *trash) late() error {
	if t.ctx.Err() != nil {
		return errLate
	}
	return nil
}

// movedOut is written before a bundle leaves VST3Dir, next to where it goes:
// a cut between two renames can need it back.
type movedOut struct {
	From string `json:"from"`
	At   string `json:"at"`
}

func (s *Store) newTrash(ctx context.Context) (*trash, error) {
	tmp := filepath.Join(s.Dir, "tmp")
	if err := os.MkdirAll(tmp, 0o755); err != nil {
		return nil, err
	}
	dir, err := os.MkdirTemp(tmp, trashPrefix)
	return &trash{ctx: ctx, dir: dir}, err
}

func (t *trash) slot(path string) string {
	t.n++
	return filepath.Join(t.dir, fmt.Sprintf("%d-%s", t.n, filepath.Base(path)))
}

func (t *trash) take(path string) error {
	if err := t.late(); err != nil {
		return err
	}
	return os.Rename(path, t.slot(path))
}

func (t *trash) record(from, at string) error {
	data, err := json.Marshal(movedOut{from, at})
	if err != nil {
		return err
	}
	t.n++
	return writeSynced(filepath.Join(t.dir, fmt.Sprintf("%d.json", t.n)), data)
}

type recorded struct {
	movedOut
	dir  string // in tmp/
	when time.Time
}

// records: what left VST3Dir and is still where it went. Newest first.
func (s *Store) records() []recorded {
	var all []recorded
	files, _ := filepath.Glob(filepath.Join(s.Dir, "tmp", trashPrefix+"*", "*.json"))
	for _, f := range files {
		r := recorded{dir: filepath.Base(filepath.Dir(f))}
		data, err := os.ReadFile(f)
		if err != nil || json.Unmarshal(data, &r.movedOut) != nil || !exists(r.At) {
			continue
		}
		if fi, err := os.Stat(f); err == nil {
			r.when = fi.ModTime()
		}
		all = append(all, r)
	}
	slices.SortFunc(all, func(a, b recorded) int { return b.when.Compare(a.when) })
	return all
}

// putBack: nothing is at path, and nothing new to put there.
func (s *Store) putBack(path string) error {
	for _, r := range s.records() {
		if r.From == path && !exists(path) {
			return os.Rename(r.At, path)
		}
	}
	return nil
}

// emptyTrash keeps a folder whose bundle may be the last copy: its place is
// empty and the new one is not in yet.
func (s *Store) emptyTrash(st State) error {
	r, err := s.openJob(filepath.Join(s.Dir, "tmp"))
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	defer r.Close()
	keep := map[string]bool{}
	for _, m := range s.records() {
		if !exists(m.From) && slices.ContainsFunc(st.Plugins, func(p Plugin) bool {
			_, waits := p.Bundles[filepath.Join(s.staged(), filepath.Base(m.From))]
			return waits && p.Phase == phaseStaged
		}) {
			keep[m.dir] = true
		}
	}
	list, err := entries(r)
	for _, e := range list {
		if strings.HasPrefix(e.Name(), trashPrefix) && !keep[e.Name()] {
			err = errors.Join(err, r.RemoveAll(e.Name()))
		}
	}
	return err
}

// Tidy does the slow rest of ApplyWhileStopped, when Live is back: deletes
// the recipe packs of removed plugins and the old bundles.
func (s *Store) Tidy() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.loadFinished()
	if err != nil {
		return err
	}
	st, err = s.dropPacks(st)
	return errors.Join(err, s.emptyTrash(st))
}

// lockUntil: mu, or false when ctx ends first.
func (s *Store) lockUntil(ctx context.Context) bool {
	for !s.mu.TryLock() {
		if ctx.Err() != nil {
			return false
		}
		time.Sleep(10 * time.Millisecond)
	}
	return true
}

// ApplyWhileStopped puts staged bundles in and takes removed ones out. Live
// must be stopped, so hashing ends after applyTime. ctx ended: no bundle moves
// any more. A plugin with trouble or with no time left stays as it is, for the
// next one. Tidy does the slow rest.
func (s *Store) ApplyWhileStopped(ctx context.Context) error {
	moves := ctx
	ctx, cancel := context.WithTimeout(ctx, applyTime)
	defer cancel()
	if !s.lockUntil(ctx) {
		s.tell("Push Manager was busy, so no plugin changed. Press Restart Live again.")
		return nil
	}
	defer s.mu.Unlock()
	st, err := s.loadFinished()
	if err != nil {
		return err
	}
	t, err := s.newTrash(moves)
	if err != nil {
		return err
	}
	defer os.Remove(t.dir) // when empty
	var errs error
	var late []string
	for _, p := range slices.Clone(st.Plugins) {
		if p.Phase == phaseReady && len(p.Drop) == 0 || s.staysOut(p) {
			continue
		}
		same, err := s.look(ctx, p)
		if err != nil {
			late = append(late, p.Name)
			continue
		}
		p.Bundles, p.Classes = maps.Clone(p.Bundles), maps.Clone(p.Classes)
		stays := true
		switch p.Phase {
		case phaseRestart, phaseReady:
			p.Phase = phaseReady
			err = s.dropOld(&p, t, same)
		case phaseStaged:
			stays, err = s.putIn(&p, t, same, false)
		case phaseRemoving:
			stays, err = s.takeOut(&p, t, same)
			if !stays {
				st.dropRecipePacks(p)
			}
		default:
			continue
		}
		st.set(p, stays)
		if errors.Is(err, errLate) {
			late, err = append(late, p.Name), nil
		}
		// one save per plugin: old bundle is in trash until the state knows
		errs = errors.Join(errs, err, s.syncBundles(), s.save(st))
	}
	if len(late) > 0 {
		s.tell("There was not enough time for %s. Press Restart Live again.", strings.Join(late, ", "))
	}
	return errs
}

// hashed: path + hash -> bundle at path has that hash.
type hashed map[[2]string]bool

func (h hashed) is(path, hash string) bool { return h[[2]string{path, hash}] }

// look does all the hashing for one plugin, before anything moves. Error:
// ctx ended.
func (s *Store) look(ctx context.Context, p Plugin) (hashed, error) {
	same := hashed{}
	ask := func(path, hash string) bool {
		got, err := hashTreeCtx(ctx, path)
		same[[2]string{path, hash}] = err == nil && got == hash
		return same.is(path, hash)
	}
	if p.Phase == phaseRestart || p.Phase == phaseReady {
		for _, path := range p.Drop {
			ask(path, p.Bundles[path])
		}
		if len(p.Drop) == 0 {
			return same, nil
		}
		return same, ctx.Err()
	}
	for path, hash := range p.Bundles {
		if ctx.Err() != nil {
			break
		}
		if !ask(path, hash) && filepath.Dir(path) == s.staged() {
			ask(filepath.Join(s.VST3Dir, filepath.Base(path)), hash)
		}
	}
	return same, ctx.Err()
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

// putIn moves p's staged bundles to VST3Dir. holes: only where no bundle is,
// Live may run. Staged bundle lost or damaged: p goes back to what is there.
func (s *Store) putIn(p *Plugin, t *trash, same hashed, holes bool) (stays bool, errs error) {
	var good []string
	lost, moved := false, false
	for _, path := range slices.Sorted(maps.Keys(p.Bundles)) {
		if filepath.Dir(path) != s.staged() {
			continue
		}
		to, hash := filepath.Join(s.VST3Dir, filepath.Base(path)), p.Bundles[path]
		switch {
		case same.is(path, hash):
			good = append(good, path)
			continue
		case same.is(to, hash): // cut after the rename, before the save
			p.Bundles[to] = hash
		default:
			lost = true
			errs = errors.Join(errs, s.putBack(to))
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
			if err = s.swap(p, path, t, same); err == nil {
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
			errs = errors.Join(errs, s.dropOld(p, t, same))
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

// swap moves one staged bundle in. On error the one there is back.
func (s *Store) swap(p *Plugin, path string, t *trash, same hashed) error {
	to := filepath.Join(s.VST3Dir, filepath.Base(path))
	out, ours := "", true
	if exists(to) {
		ours = same.is(to, p.Bundles[to])
		var err error
		if out, err = s.moveOut(to, t, ours); err != nil {
			return err
		}
	}
	if out == "" {
		if err := t.late(); err != nil {
			return err
		}
	}
	if err := os.Rename(path, to); err != nil {
		if out != "" {
			err = errors.Join(err, os.Rename(out, to))
		}
		return err
	}
	if !ours {
		s.tell("Your own copy of %s is now %s.", filepath.Base(to), out)
	}
	p.Bundles[to] = p.Bundles[path]
	delete(p.Bundles, path)
	return nil
}

// moveOut makes room at to. Ours goes to trash. The user's goes to replaced/,
// under a free name: what is in there is never overwritten or deleted.
func (s *Store) moveOut(to string, t *trash, ours bool) (out string, err error) {
	if ours {
		out = t.slot(to)
	} else {
		keep, base := filepath.Join(s.Dir, "replaced"), filepath.Base(to)
		if err := os.MkdirAll(keep, 0o755); err != nil {
			return "", err
		}
		ext := base[len(base)-len(bundleExt):]
		name := freeName(bundleName(to), func(n string) bool { return exists(filepath.Join(keep, n+ext)) })
		out = filepath.Join(keep, name+ext)
	}
	if err := t.record(to, out); err != nil {
		return "", err
	}
	if err := t.late(); err != nil { // after the slow sync of the record
		return "", err
	}
	return out, os.Rename(to, out)
}

// dropOld takes out bundles of ours that the new version does not have.
func (s *Store) dropOld(p *Plugin, t *trash, same hashed) error {
	var errs error
	var left []string
	for _, path := range p.Drop {
		if same.is(path, p.Bundles[path]) {
			if err := t.take(path); err != nil {
				errs = errors.Join(errs, err)
				if err == errLate {
					left = append(left, path) // goes at the next restart
				}
				continue // stays ours, goes with the plugin
			}
		}
		delete(p.Bundles, path)
	}
	p.Drop = left
	return errs
}

// takeOut moves p's bundles to trash. A changed one stays and is the user's.
func (s *Store) takeOut(p *Plugin, t *trash, same hashed) (stays bool, errs error) {
	// it went in, but that was not saved: ours is in its place, whatever the state says of that
	for path, hash := range maps.Clone(p.Bundles) {
		to := filepath.Join(s.VST3Dir, filepath.Base(path))
		if filepath.Dir(path) == s.staged() && !exists(path) && same.is(to, hash) {
			delete(p.Bundles, path)
			p.Bundles[to] = hash
		}
	}
	for _, path := range slices.Sorted(maps.Keys(p.Bundles)) {
		switch {
		case !exists(path):
		case filepath.Dir(path) == s.staged() || same.is(path, p.Bundles[path]):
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
		st = next
		if err != nil {
			errs = errors.Join(errs, err)
			continue
		}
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

// FillEmpty is the part of CleanUp that Live must wait for: a plugin whose
// place is empty. Changes no presets, deletes nothing. CleanUp does the rest.
func (s *Store) FillEmpty() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.Load() // not loadFinished: packs are slow, and may fail
	if err == nil {
		_, err = s.fillHoles(st, true)
	}
	return err
}

// hasEmpty: a staged bundle has nothing in its place.
func (s *Store) hasEmpty(p Plugin) bool {
	for path := range p.Bundles {
		if filepath.Dir(path) == s.staged() && !exists(filepath.Join(s.VST3Dir, filepath.Base(path))) {
			return true
		}
	}
	return false
}

// fillHoles: a power cut between two renames left no bundle at all. only:
// leave plugins alone that have no such place.
func (s *Store) fillHoles(st State, only bool) (State, error) {
	var errs error
	for _, p := range slices.Clone(st.Plugins) {
		if p.Phase != phaseStaged || s.isWindows(p) || !s.waits(p) || only && !s.hasEmpty(p) {
			continue
		}
		t, err := s.newTrash(context.Background())
		if err != nil {
			return st, errors.Join(errs, err)
		}
		was := p
		same, _ := s.look(context.Background(), p)
		p.Bundles, p.Classes = maps.Clone(p.Bundles), maps.Clone(p.Classes)
		stays, err := s.putIn(&p, t, same, true)
		errs = errors.Join(errs, err)
		if stays && p.Phase == was.Phase && maps.Equal(p.Bundles, was.Bundles) {
			continue
		}
		st.set(p, stays)
		errs = errors.Join(errs, s.syncBundles(), s.save(st))
	}
	return st, errs
}
