package plugins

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
	"unicode"
	"unicode/utf8"
)

const (
	nameMax    = 200              // bytes; room for tempSuffix
	tempSuffix = ".push-hack-new" // folder not finished
	presetExt  = ".vstpreset"
)

// cleanName makes one safe path element. Same result when run again.
func cleanName(s string) string {
	s = strings.Map(func(r rune) rune {
		switch {
		case r == '/' || r == '\\':
			return '-'
		case unicode.IsControl(r):
			return -1
		}
		return r
	}, strings.ToValidUTF8(s, "_"))
	for was := ""; was != s; {
		was = s
		s = cut(strings.TrimLeft(strings.TrimSpace(s), "."), nameMax)
		if at := len(s) - len(tempSuffix); at >= 0 && strings.EqualFold(s[at:], tempSuffix) {
			s = s[:at]
		}
	}
	if s == "" {
		return "Unnamed"
	}
	return s
}

// cut to n bytes, on a rune border.
func cut(s string, n int) string {
	if len(s) <= n {
		return s
	}
	for n > 0 && !utf8.RuneStart(s[n]) {
		n--
	}
	return strings.TrimSpace(s[:n])
}

func freeName(base string, taken func(string) bool) string {
	name := base
	for n := 2; taken(name); n++ {
		suffix := fmt.Sprintf(" (%d)", n)
		name = cut(base, nameMax-len(suffix)) + suffix
	}
	return name
}

func (st State) pack(plugin, name string) int {
	return slices.IndexFunc(st.Packs, func(p Pack) bool { return p.Plugin == plugin && p.Name == name })
}

func (st State) taken(plugin, name string) bool {
	return slices.ContainsFunc(st.Packs, func(p Pack) bool { return p.Plugin == plugin && strings.EqualFold(p.Name, name) })
}

// presetFiles lists a job folder. Anything but plain preset files is an error.
func presetFiles(r *os.Root) ([]string, error) {
	list, err := entries(r)
	if err != nil {
		return nil, err
	}
	var names []string
	for _, e := range list {
		// ext check: root chowns these names, in a folder that could get swapped
		if !e.Type().IsRegular() || !strings.HasSuffix(e.Name(), presetExt) || !utf8.ValidString(e.Name()) {
			return nil, fmt.Errorf("%s is not a plain preset file", filepath.Join(r.Name(), e.Name()))
		}
		names = append(names, e.Name())
	}
	return names, nil
}

// AddPack moves dir's files to PresetRoot/<Plugin>/<Name>. dir is "" or a
// folder in tmp/. No files but Same = all of them are in the User Library:
// still a pack, or the one of that name, class and source when there is one.
// Else a used name gets " (2)". p.Shares: paths of Same files, we keep those of ours.
func (s *Store) AddPack(p Pack, dir string) (Pack, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	old, err := s.loadFinished()
	if err != nil {
		return Pack{}, err
	}
	p.Plugin, p.Name = cleanName(p.Plugin), cleanName(p.Name)
	p.Files = map[string]string{}
	p.Shares = old.onlyShared(p.Shares, nil)
	var from *os.Root
	var names []string
	if dir != "" {
		if from, err = s.openJob(dir); err != nil {
			return Pack{}, err
		}
		defer from.Close()
		if names, err = presetFiles(from); err != nil {
			return Pack{}, err
		}
	}
	if len(names) == 0 {
		if p.Same <= 0 {
			return Pack{}, errors.New("there are no presets to add")
		}
		same := func(n string) int {
			i := old.pack(p.Plugin, n)
			if i >= 0 && (old.Packs[i].ClassID != p.ClassID || old.Packs[i].Source != p.Source) {
				return -1
			}
			return i
		}
		p.Name = freeName(p.Name, func(n string) bool { return same(n) < 0 && old.taken(p.Plugin, n) })
		if i := same(p.Name); i >= 0 {
			q := old.Packs[i]
			shares := old.onlyShared(append(slices.Clone(q.Shares), p.Shares...), q.Files)
			if len(shares) == len(q.Shares) {
				return q, nil
			}
			q.Shares, q.Same = shares, max(q.Same, len(shares))
			old.Packs = slices.Clone(old.Packs)
			old.Packs[i] = q
			return q, s.save(old)
		}
		return p, s.save(old.with(p))
	}

	newPlugin := false
	folder, err := s.openPresets(p.Plugin, func(r *os.Root) error {
		newPlugin = true // it is the last one
		return s.Chown(r, ".")
	})
	if err == nil {
		defer folder.Close()
		err = s.place(old, &p, folder, from, names)
	}
	if err != nil {
		if newPlugin {
			s.prune(p.Plugin)
		}
		return Pack{}, err
	}
	for _, n := range names {
		_ = from.Remove(n) // job folder goes anyway
	}
	return p, nil
}

func (st State) with(p Pack) State {
	st.Packs = append(slices.Clip(st.Packs), p)
	return st
}

// onlyShared: those of paths that a pack of ours has, each once, not in own.
func (st State) onlyShared(paths []string, own map[string]string) []string {
	if len(paths) == 0 {
		return nil
	}
	ours := map[string]bool{}
	for _, p := range st.Packs {
		for path := range p.Files {
			ours[path] = own[path] == ""
		}
	}
	var left []string
	for _, path := range paths {
		if ours[path] {
			left = append(left, path)
			ours[path] = false
		}
	}
	return left
}

// handOver gives files of pack i to packs that count on them. Changed files
// not: the user's now. Never to a pack that goes too. done: relative paths.
func (s *Store) handOver(st State, i int, dirs map[string]*os.Root) (_ State, done []string, err error) {
	heirs := map[string]int{}
	for n, p := range slices.Backward(st.Packs) { // first one wins
		for _, path := range p.Shares {
			if n != i && !p.Removing {
				heirs[path] = n
			}
		}
	}
	next := st
	next.Packs = slices.Clone(st.Packs)
	for n := range next.Packs {
		next.Packs[n].Files = maps.Clone(next.Packs[n].Files)
	}
	for path, hash := range st.Packs[i].Files {
		n, ok := heirs[path]
		if !ok {
			continue
		}
		rel, err := under(s.PresetRoot, path)
		if err != nil {
			return st, nil, err
		}
		if same, _, err := unchanged(dirs[filepath.Dir(rel)], filepath.Base(rel), hash); err != nil {
			return st, nil, err
		} else if !same {
			continue
		}
		q := &next.Packs[n]
		if q.Files == nil {
			q.Files = map[string]string{}
		}
		q.Files[path] = hash
		q.Same = max(q.Same-1, 0)
		delete(next.Packs[i].Files, path)
		done = append(done, rel)
	}
	if len(done) == 0 {
		return st, nil, nil
	}
	next.dropShares()
	return next, done, s.save(next)
}

// dropShares forgets paths that are no longer another pack's. st.Packs must be a copy.
func (st State) dropShares() {
	for i := range st.Packs {
		st.Packs[i].Shares = st.onlyShared(st.Packs[i].Shares, st.Packs[i].Files)
	}
}

// unchanged: file name in r (nil: no folder) has this hash. there: something is.
func unchanged(r *os.Root, name, want string) (same, there bool, err error) {
	if r == nil {
		return false, false, nil
	}
	fi, err := r.Lstat(name)
	if errors.Is(err, fs.ErrNotExist) {
		return false, false, nil
	}
	if err != nil || !fi.Mode().IsRegular() {
		return false, true, err
	}
	hash, err := hashFile(r, name)
	return err == nil && hash == want, true, err
}

// place saves what it will do, writes the temp folder, saves the pack,
// renames, clears the note. finish does the rest after a stop at any point.
func (s *Store) place(old State, p *Pack, folder, from *os.Root, names []string) (err error) {
	there := func(n string) bool { _, err := folder.Lstat(n); return err == nil }
	p.Name = freeName(p.Name, func(n string) bool { return old.taken(p.Plugin, n) || there(n) })
	// a temp name in use is the user's: finish took ours away
	temp := freeName(p.Name, func(n string) bool { return there(n + tempSuffix) }) + tempSuffix
	noted := old
	noted.Pending = &Pending{Plugin: p.Plugin, Name: p.Name, Folder: temp}
	made := false
	defer func() {
		if err != nil {
			err = errors.Join(err, s.undo(old, noted, folder, made))
		}
	}()
	if err := s.save(noted); err != nil {
		return err
	}
	if err := folder.Mkdir(temp, 0o755); err != nil {
		return err
	}
	made = true
	to, err := enter(folder, temp)
	if err != nil {
		return err
	}
	defer to.Close()
	if err := to.Chmod(".", 0o755); err != nil { // umask
		return err
	}
	for _, n := range names {
		hash, err := copyFile(to, from, n)
		if err != nil {
			return err
		}
		if err := s.Chown(to, n); err != nil {
			return err
		}
		p.Files[filepath.Join(s.PresetRoot, p.Plugin, p.Name, n)] = hash
	}
	// folder last: until here nobody else could swap a file we chown
	if err := s.Chown(to, "."); err != nil {
		return err
	}
	syscall.Sync() // one for all: thousands of fsyncs are slow
	if err := s.save(noted.with(*p)); err != nil {
		return err
	}
	st, err := s.settle(noted.with(*p), len(old.Packs), folder)
	if err != nil {
		return err
	}
	*p = st.Packs[len(old.Packs)]
	// pack is there and listed. Note not cleared: next finish does it
	if syncDir(folder) == nil {
		_ = s.save(old.with(*p))
	}
	return nil
}

// settle renames the pending folder in r to the name of pack i. Name in use
// by now: next free one, saved first.
func (s *Store) settle(st State, i int, r *os.Root) (State, error) {
	p := *st.Pending
	there := func(n string) bool { _, err := r.Lstat(n); return err == nil }
	if there(p.Name) { // user took the name meanwhile
		name := freeName(p.Name, func(n string) bool { return st.taken(p.Plugin, n) || there(n) })
		files := map[string]string{}
		for path, hash := range st.Packs[i].Files {
			files[filepath.Join(s.PresetRoot, p.Plugin, name, filepath.Base(path))] = hash
		}
		st.Packs = slices.Clone(st.Packs)
		st.Packs[i].Name, st.Packs[i].Files = name, files
		p.Name = name
		st.Pending = &p
		if err := s.save(st); err != nil {
			return st, err
		}
	}
	return st, r.Rename(p.Folder, p.Name)
}

// undo: pack out of the state first, then its files, then the note.
func (s *Store) undo(old, noted State, folder *os.Root, made bool) error {
	if made {
		if err := s.save(noted); err != nil {
			now, e := s.Load()
			if e != nil || now.Pending != nil && now.pack(now.Pending.Plugin, now.Pending.Name) >= 0 {
				return err // still listed: finish takes it from here
			}
		}
		if err := folder.RemoveAll(noted.Pending.Folder); err != nil {
			return err
		}
	}
	return s.save(old)
}

func (p Pending) valid() bool {
	name, ok := strings.CutSuffix(p.Folder, tempSuffix)
	return ok && cleanName(name) == name && cleanName(p.Plugin) == p.Plugin
}

// loadFinished: Load, then end what a stop cut short. Before every change,
// and before we look for presets the user has. Caller holds mu.
func (s *Store) loadFinished() (State, error) {
	st, err := s.Load()
	if err != nil || st.Pending == nil {
		return st, err
	}
	if st, err = s.finish(st); err != nil {
		return State{}, fmt.Errorf("a preset pack was not finished: %w", err)
	}
	return st, nil
}

// finish renames the pending folder when its pack is listed, else removes it.
func (s *Store) finish(st State) (State, error) {
	p := *st.Pending
	if !p.valid() {
		return st, fmt.Errorf("%s: bad pending entry", s.stateFile())
	}
	done := func() (State, error) {
		st.Pending = nil
		return st, s.save(st)
	}
	r, err := s.openPresets(p.Plugin, nil)
	if errors.Is(err, fs.ErrNotExist) {
		return done()
	}
	if err != nil {
		return st, err
	}
	defer r.Close()
	fi, err := r.Lstat(p.Folder)
	if errors.Is(err, fs.ErrNotExist) || err == nil && !fi.IsDir() {
		return done() // renamed already, or user put something else there
	}
	if err != nil {
		return st, err
	}
	i := st.pack(p.Plugin, p.Name)
	if i < 0 {
		if err := errors.Join(r.RemoveAll(p.Folder), syncDir(r)); err != nil {
			return st, err
		}
		return done()
	}
	if st, err = s.settle(st, i, r); err != nil {
		return st, err
	}
	if err := syncDir(r); err != nil {
		return st, err
	}
	return done()
}

// RemovePack deletes the pack's files that did not change, then empty
// folders. kept: changed files, they stay and are no longer ours.
func (s *Store) RemovePack(plugin, name string) (kept int, err error) {
	return s.takePack(plugin, name, true)
}

// takePack: byUser remembers a recipe's pack, so that the page does not nag.
func (s *Store) takePack(plugin, name string, byUser bool) (kept int, err error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.loadFinished()
	if err != nil {
		return 0, err
	}
	if i := st.pack(plugin, name); byUser && i >= 0 && st.Packs[i].Source == "recipe" {
		st = st.remember(plugin, name) // saved with the removal
	}
	_, kept, err = s.removePack(st, plugin, name)
	return kept, err
}

func (st State) remember(plugin, name string) State {
	st.Plugins = slices.Clone(st.Plugins)
	for i := range st.Plugins {
		if p := &st.Plugins[i]; cleanName(p.Name) == plugin && !slices.Contains(p.RemovedPacks, name) {
			p.RemovedPacks = append(slices.Clone(p.RemovedPacks), name)
		}
	}
	return st
}

// removePack: caller holds mu. Gives the state as saved, also with an error.
// Can run again after a stop.
func (s *Store) removePack(st State, plugin, name string) (_ State, kept int, err error) {
	i := st.pack(plugin, name)
	if i < 0 {
		return st, 0, NotFound(fmt.Sprintf("there is no pack %s for %s", name, plugin))
	}
	// open all folders first: one bad path removes nothing
	dirs := map[string]*os.Root{} // nil: gone
	defer func() {
		for _, r := range dirs {
			if r != nil {
				r.Close()
			}
		}
	}()
	files := map[string]string{} // relative path -> hash
	for path, hash := range st.Packs[i].Files {
		rel, err := under(s.PresetRoot, path)
		if err != nil {
			return st, 0, err
		}
		dir := filepath.Dir(rel)
		if dir == "." { // root itself, or a file no pack has there
			return st, 0, fmt.Errorf("%s is outside the packs", path)
		}
		files[rel] = hash
		if _, seen := dirs[dir]; seen {
			continue
		}
		r, err := s.openPresets(dir, nil)
		if err != nil && !errors.Is(err, fs.ErrNotExist) {
			return st, 0, err
		}
		dirs[dir] = r
	}
	// new owners are saved before anything is deleted
	after, given, err := s.handOver(st, i, dirs)
	if err != nil {
		return st, 0, err
	}
	st = after
	for _, rel := range given {
		delete(files, rel)
	}
	for rel, want := range files {
		r, name := dirs[filepath.Dir(rel)], filepath.Base(rel)
		same, there, err := unchanged(r, name, want)
		if err != nil {
			return st, kept, err
		}
		if !same {
			if there {
				kept++
			}
			continue
		}
		if err := r.Remove(name); err != nil {
			return st, kept, err
		}
	}
	for dir := range dirs {
		s.prune(dir)
	}
	next := st
	next.Packs = slices.Delete(slices.Clone(st.Packs), i, i+1)
	next.dropShares()
	if err := s.save(next); err != nil {
		return st, kept, err
	}
	return next, kept, nil
}

// prune removes PresetRoot/rel and its parents while empty. Not PresetRoot.
func (s *Store) prune(rel string) {
	for ; rel != "."; rel = filepath.Dir(rel) {
		r, err := s.openPresets(filepath.Dir(rel), nil)
		if errors.Is(err, fs.ErrNotExist) {
			continue
		}
		if err != nil {
			return
		}
		name := filepath.Base(rel)
		fi, err := r.Lstat(name)
		if err == nil && fi.IsDir() {
			err = r.Remove(name) // not empty: fails
		} else if err == nil {
			err = fs.ErrInvalid
		}
		r.Close()
		if err != nil && !errors.Is(err, fs.ErrNotExist) {
			return
		}
	}
}

// CleanUp ends what a stop cut short. Call once at start, after FillEmpty.
func (s *Store) CleanUp() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, err := s.Load(); err != nil {
		return err
	}
	st, err := s.loadFinished()
	if err == nil {
		if st, err = s.forgetLost(st); err == nil {
			st, err = s.fillHoles(st, false)
		}
		var e error
		if st, e = s.dropPacks(st); err == nil {
			e = errors.Join(e, s.emptyTrash(st))
		}
		err = errors.Join(err, e)
	}
	// error: trash may hold the last copy of a bundle
	return errors.Join(err, s.clearJobs())
}

// forgetLost: a plugin is saved before it is put in place. A stop between
// the two: not there, so not ours. Packs stay.
func (s *Store) forgetLost(st State) (State, error) {
	lost := false
	var left []Plugin
	for _, p := range st.Plugins {
		if p.Phase == phaseRestart {
			there := map[string]string{}
			for path, hash := range p.Bundles {
				if _, err := os.Lstat(path); errors.Is(err, fs.ErrNotExist) {
					lost = true
					continue
				}
				there[path] = hash
			}
			if p.Bundles = there; len(there) == 0 {
				continue
			}
		}
		left = append(left, p)
	}
	if !lost {
		return st, nil
	}
	st.Plugins = left
	return st, s.save(st)
}

// clearJobs empties tmp/, but not the trash.
func (s *Store) clearJobs() error {
	r, err := s.openJob(filepath.Join(s.Dir, "tmp"))
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	defer r.Close()
	list, err := entries(r)
	for _, e := range list {
		if !strings.HasPrefix(e.Name(), trashPrefix) {
			err = errors.Join(err, r.RemoveAll(e.Name()))
		}
	}
	return err
}
