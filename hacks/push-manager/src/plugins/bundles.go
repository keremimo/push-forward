package plugins

// bundles.go: check a plugin, put it in place, find it by class ID.

import (
	"errors"
	"fmt"
	"io/fs"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"

	"push-manager/pluginracks"
)

const (
	phaseRestart  = "restart" // in VST3Dir, Live did not see it yet
	phaseRemoving = "removing"
	phaseStaged   = "staged" // in Dir/staged, goes in while Live is stopped
	bundleExt     = ".vst3"
)

// Checker loads a bundle, 20 s at most. Real one: pluginracks.ExecRunner.
type Checker interface {
	Info(bundle string) (pluginracks.Info, error)
}

func (s *Store) info(bundle string) (pluginracks.Info, error) {
	if s.Check == nil {
		return pluginracks.ExecRunner{}.Info(bundle)
	}
	return s.Check.Info(bundle)
}

func (s *Store) staged() string { return filepath.Join(s.Dir, "staged") }

func isBundle(name string) bool {
	return len(name) > len(bundleExt) && strings.EqualFold(name[len(name)-len(bundleExt):], bundleExt)
}

func bundleName(path string) string {
	base := filepath.Base(path)
	return base[:len(base)-len(bundleExt)]
}

func exists(path string) bool { _, err := os.Lstat(path); return err == nil }

var errSame = errors.New("nothing to save")

// change edits the state file under the lock. errSame from edit: no save.
func (s *Store) change(edit func(*State) error) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.loadFinished()
	if err != nil {
		return err
	}
	if err := edit(&st); err != nil {
		if err == errSame {
			return nil
		}
		return err
	}
	return s.save(st)
}

// keptPhase: the phase of p when it is not to be removed.
func (s *Store) keptPhase(p Plugin) string {
	switch {
	case s.waits(p):
		return phaseStaged
	case p.Phase != phaseRemoving:
		return p.Phase
	case p.Was != "":
		return p.Was
	}
	return phaseReady
}

// intact: all bundles of r are where we put them, not changed. Gives the
// phase p should have: installing again takes back a removal.
func (s *Store) intact(p Plugin, r Recipe) (phase string, ok bool) {
	paths, ok := s.placed(p, r)
	if !ok {
		return "", false
	}
	for _, path := range paths {
		if got, err := hashTree(path); err != nil || got != p.Bundles[path] {
			return "", false
		}
	}
	return s.keptPhase(p), true
}

// placed: where all bundles of r are. The cheap half of intact, no hashing.
func (s *Store) placed(p Plugin, r Recipe) (paths []string, ok bool) {
	if p.Version != r.Package.Version {
		return nil, false
	}
	dir := s.VST3Dir
	if s.waits(p) {
		dir = s.staged()
	}
	for _, b := range r.Package.Bundles {
		path := filepath.Join(dir, filepath.Base(b))
		if _, ours := p.Bundles[path]; !ours || !exists(path) {
			return nil, false
		}
		paths = append(paths, path)
	}
	return paths, true
}

// check loads each bundle as user ableton. want: one of these classes must
// be there. Gives class ID -> bundle.
func (j *job) check(name string, bundles, want []string) (map[string]string, error) {
	classes := map[string]string{}
	for _, b := range bundles {
		if err := j.step("Checking " + name); err != nil {
			return nil, err
		}
		if !exists(b) {
			return nil, fmt.Errorf("The package of %s does not hold %s.", name, filepath.Base(b))
		}
		info, err := j.s.info(b)
		if err == nil && len(info.Classes) == 0 {
			err = errors.New("no plugin inside")
		}
		if err != nil {
			return nil, fmt.Errorf("%s does not work on Push: %w", name, err)
		}
		for _, c := range info.Classes {
			classes[c.UID] = filepath.Base(b)
		}
	}
	if len(want) > 0 && !slices.ContainsFunc(want, func(id string) bool { return classes[id] != "" }) {
		return nil, fmt.Errorf("The package of %s holds another plugin.", name)
	}
	return classes, nil
}

type move struct{ from, to, hash string } // hash: "" = not checked on the way back

// place copies checked bundles and puts them in VST3Dir. One of them is
// there already: all go to staged/. On error nothing is left.
func (j *job) place(p Plugin, from []string) error {
	s := j.s
	if err := j.step("Installing " + p.Name); err != nil {
		return err
	}
	if err := s.room(); err != nil {
		return err
	}
	// same file system as VST3Dir, and out of the way of the unpack folder.
	// Guards against broken archives and links, not a hostile plugin: see job.dir
	fresh, hashes := j.path(j.dir, "new"), map[string]string{}
	for _, path := range from {
		hash, err := s.copyBundle(fresh, path)
		if err != nil {
			return err
		}
		hashes[filepath.Base(path)] = hash
	}
	syscall.Sync() // state must not list half files after a power cut
	vst3, err := openDir(filepath.Dir(s.VST3Dir), filepath.Base(s.VST3Dir), func(r *os.Root) error { return s.Chown(r, ".") })
	if err != nil {
		return err
	}
	defer vst3.Close()
	if err := os.MkdirAll(s.staged(), 0o755); err != nil {
		return err
	}
	old := j.path(j.dir, "old")
	if err := os.Mkdir(old, 0o755); err != nil {
		return err
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.loadFinished()
	if err != nil {
		return err
	}
	before := st.Plugins
	to := s.VST3Dir
	p.Phase, p.Bundles = phaseRestart, map[string]string{}
	for base := range hashes {
		if exists(filepath.Join(s.VST3Dir, base)) {
			to, p.Phase = s.staged(), phaseStaged
		}
	}
	var moves []move
	st.Plugins = nil
	for _, q := range before {
		// q: this plugin's last version, or another entry with the same bundle
		q.Bundles, q.Classes = maps.Clone(q.Bundles), maps.Clone(q.Classes)
		for path, hash := range q.Bundles {
			base := filepath.Base(path)
			if q.ID != p.ID && hashes[base] == "" {
				continue
			}
			delete(q.Bundles, path)
			maps.DeleteFunc(q.Classes, func(_, b string) bool { return b == base })
			switch {
			case !exists(path):
			case filepath.Dir(path) == s.staged():
				moves = append(moves, move{path, filepath.Join(old, base), ""})
			default:
				p.Bundles[path] = hash // ours until the swap
				if hashes[base] == "" {
					p.Drop = append(p.Drop, path)
				}
			}
		}
		if q.ID != p.ID && len(q.Bundles) > 0 {
			st.Plugins = append(st.Plugins, q)
		}
	}
	if to == s.staged() {
		// left by a stop, in no list
		for base := range hashes {
			m := move{filepath.Join(to, base), filepath.Join(old, base), ""}
			if exists(m.from) && !slices.Contains(moves, m) {
				moves = append(moves, m)
			}
		}
	}
	for base, hash := range hashes {
		p.Bundles[filepath.Join(to, base)] = hash
		moves = append(moves, move{filepath.Join(fresh, base), filepath.Join(to, base), hash})
	}
	st.Plugins = append(st.Plugins, p)

	done := 0
	undo := func(st State) error { // holds mu
		var err error
		lost := map[string]bool{} // the user's by now
		for _, m := range slices.Backward(moves[:done]) {
			if m.hash != "" {
				if !exists(m.to) {
					continue
				}
				if now, e := hashTree(m.to); e != nil || now != m.hash {
					lost[m.to] = true
					continue
				}
			}
			err = errors.Join(err, os.Rename(m.to, m.from))
		}
		done = 0
		st.Plugins = without(before, lost)
		return errors.Join(err, s.save(st))
	}
	err = s.save(st) // before the bundle: see forgetLost
	for _, m := range moves {
		if err == nil {
			if err = os.Rename(m.from, m.to); err == nil {
				done++
			}
		}
	}
	if err != nil {
		return errors.Join(err, undo(st))
	}
	_ = syncDir(vst3)
	if to == s.staged() {
		if r, err := os.OpenRoot(to); err == nil {
			_ = syncDir(r)
			r.Close()
		}
	}
	j.undos = append(j.undos, func() error {
		s.mu.Lock()
		defer s.mu.Unlock()
		st, err := s.loadFinished()
		if err != nil {
			return err
		}
		return undo(st)
	})
	j.res.Plugins = append(j.res.Plugins, p.Name)
	return nil
}

// without drops these bundles, and a plugin that has no other.
func without(ps []Plugin, paths map[string]bool) []Plugin {
	var left []Plugin
	for _, p := range ps {
		p.Bundles, p.Classes = maps.Clone(p.Bundles), maps.Clone(p.Classes)
		for path := range p.Bundles {
			if paths[path] {
				delete(p.Bundles, path)
				maps.DeleteFunc(p.Classes, func(_, base string) bool { return base == filepath.Base(path) })
			}
		}
		if len(p.Bundles) > 0 {
			left = append(left, p)
		}
	}
	return left
}

// copyBundle copies a bundle in a job folder to folder to, for user ableton.
func (s *Store) copyBundle(to, path string) (string, error) {
	if err := os.Mkdir(to, 0o755); err != nil && !errors.Is(err, fs.ErrExist) {
		return "", err
	}
	dst, err := s.openJob(to)
	if err != nil {
		return "", err
	}
	defer dst.Close()
	src, err := s.openJob(path)
	if err != nil {
		return "", err
	}
	defer src.Close()
	base := filepath.Base(path)
	if err := copyTree(dst, base, src); err != nil {
		return "", err
	}
	hash, err := hashTree(filepath.Join(to, base))
	if err != nil {
		return "", err
	}
	r, err := enter(dst, base)
	if err != nil {
		return "", err
	}
	defer r.Close()
	return hash, s.chownTree(r)
}

// target: an installed plugin that takes presets.
type target struct{ name, bundle string }

// managed finds the class in our plugins. id "": any of them.
func (s *Store) managed(st State, id, classID string) (target, bool) {
	for _, p := range st.Plugins {
		base := p.Classes[classID]
		if base == "" || p.Phase == phaseRemoving || id != "" && p.ID != id {
			continue
		}
		for _, dir := range []string{s.staged(), s.VST3Dir} {
			path := filepath.Join(dir, base)
			if p.Bundles[path] != "" && exists(path) {
				return target{p.Name, path}, true
			}
		}
	}
	return target{}, false
}

type infoAt struct {
	mtime int64
	info  pluginracks.Info
}

// onDisk asks the bundles in VST3Dir that we did not install. Also ends
// when the job was stopped: the caller looks.
func (j *job) onDisk(st State, classID string) (target, bool) {
	s := j.s
	ours := map[string]bool{}
	for _, p := range st.Plugins {
		for path := range p.Bundles {
			ours[path] = true
		}
	}
	for _, path := range s.bundlesOnDisk() {
		if j.stopped() != nil {
			break
		}
		if ours[path] || j.noInfo[path] || pluginracks.HasLiveDevice(path) {
			continue
		}
		mtime := pluginracks.BundleMTime(path)
		known, ok := s.infos.Load(path)
		if !ok || mtime == 0 || known.(infoAt).mtime != mtime {
			info, err := s.info(path)
			if err != nil {
				// for this job only: a busy Push may just be slow
				j.noInfo[path] = true
				continue
			}
			known = infoAt{mtime, info}
			s.infos.Store(path, known)
		}
		for _, c := range known.(infoAt).info.Classes {
			if c.UID == classID {
				return target{bundleName(path), path}, true
			}
		}
	}
	return target{}, false
}

// bundlesOnDisk: in VST3Dir, and one level down (yabridge).
func (s *Store) bundlesOnDisk() []string {
	var found []string
	list, _ := os.ReadDir(s.VST3Dir)
	for _, e := range list {
		path := filepath.Join(s.VST3Dir, e.Name())
		if isBundle(e.Name()) {
			found = append(found, path)
			continue
		}
		if !e.IsDir() {
			continue
		}
		below, _ := os.ReadDir(path)
		for _, b := range below {
			if isBundle(b.Name()) {
				found = append(found, filepath.Join(path, b.Name()))
			}
		}
	}
	return found
}
