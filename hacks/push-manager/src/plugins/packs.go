package plugins

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"unicode"
	"unicode/utf8"
)

const (
	nameMax   = 200    // bytes; room for newSuffix
	newSuffix = ".new" // folder not finished
	presetExt = ".vstpreset"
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
		if at := len(s) - len(newSuffix); at >= 0 && strings.EqualFold(s[at:], newSuffix) {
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

// knows: a pack or plugin of ours uses this plugin folder.
func (st State) knows(folder string) bool {
	return slices.ContainsFunc(st.Packs, func(p Pack) bool { return p.Plugin == folder }) ||
		slices.ContainsFunc(st.Plugins, func(p Plugin) bool { return cleanName(p.Name) == folder })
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
// folder in tmp/. No files = all of them are in the User Library: still a
// pack, or the one of that name when there is one. Else a used name gets " (2)".
func (s *Store) AddPack(p Pack, dir string) (Pack, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	old, err := s.Load()
	if err != nil {
		return Pack{}, err
	}
	p.Plugin, p.Name = cleanName(p.Plugin), cleanName(p.Name)
	p.Files = map[string]string{}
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
		if i := old.pack(p.Plugin, p.Name); i >= 0 {
			return old.Packs[i], nil
		}
		p.Name = freeName(p.Name, func(n string) bool { return old.taken(p.Plugin, n) })
		return p, s.save(old.with(p))
	}

	newPlugin := false
	folder, err := s.openPresets(p.Plugin, func(path string) error {
		newPlugin = path == filepath.Join(s.PresetRoot, p.Plugin)
		return s.Chown(path)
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

// place writes <Name>.new, saves the state, renames. Undoes all on error.
func (s *Store) place(old State, p *Pack, folder, from *os.Root, names []string) (err error) {
	there := func(n string) bool { _, err := folder.Lstat(n); return err == nil }
	p.Name = freeName(p.Name, func(n string) bool {
		return old.taken(p.Plugin, n) || there(n) || there(n+newSuffix)
	})
	temp := p.Name + newSuffix
	final := filepath.Join(s.PresetRoot, p.Plugin, p.Name)
	if err := folder.Mkdir(temp, 0o755); err != nil {
		return err
	}
	saved := false
	defer func() {
		if err == nil {
			return
		}
		if saved {
			if e := s.save(old); e != nil {
				if now, e2 := s.Load(); e2 != nil || now.pack(p.Plugin, p.Name) >= 0 {
					err = errors.Join(err, e) // state may list it: CleanUp finishes it
					return
				}
			}
		}
		err = errors.Join(err, folder.RemoveAll(temp))
	}()
	to, err := enter(folder, temp)
	if err != nil {
		return err
	}
	defer to.Close()
	if err := errors.Join(to.Chmod(".", 0o755), s.Chown(final+newSuffix)); err != nil { // umask
		return err
	}
	for _, n := range names {
		hash, err := copyFile(to, from, n)
		if err != nil {
			return err
		}
		if err := s.Chown(filepath.Join(final+newSuffix, n)); err != nil {
			return err
		}
		p.Files[filepath.Join(final, n)] = hash
	}
	syscall.Sync() // one for all: thousands of fsyncs are slow
	saved = true
	if err := s.save(old.with(*p)); err != nil {
		return err
	}
	if err := folder.Rename(temp, p.Name); err != nil {
		return err
	}
	_ = syncDir(folder) // lost rename: CleanUp does it again
	return nil
}

// RemovePack deletes the pack's files that did not change, then empty
// folders. kept: changed files, they stay and are no longer ours.
func (s *Store) RemovePack(plugin, name string) (kept int, err error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.Load()
	if err != nil {
		return 0, err
	}
	i := st.pack(plugin, name)
	if i < 0 {
		return 0, fmt.Errorf("there is no pack %s for %s", name, plugin)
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
			return 0, err
		}
		dir := filepath.Dir(rel)
		if dir == "." { // root itself, or a file no pack has there
			return 0, fmt.Errorf("%s is outside the packs", path)
		}
		files[rel] = hash
		if _, seen := dirs[dir]; seen {
			continue
		}
		r, err := s.openPresets(dir, nil)
		if err != nil && !errors.Is(err, fs.ErrNotExist) {
			return 0, err
		}
		dirs[dir] = r
	}
	for rel, want := range files {
		r, name := dirs[filepath.Dir(rel)], filepath.Base(rel)
		if r == nil {
			continue
		}
		fi, err := r.Lstat(name)
		if errors.Is(err, fs.ErrNotExist) {
			continue
		}
		if err != nil {
			return kept, err
		}
		if !fi.Mode().IsRegular() {
			kept++
			continue
		}
		hash, err := hashFile(r, name)
		if err != nil {
			return kept, err
		}
		if hash != want {
			kept++
			continue
		}
		if err := r.Remove(name); err != nil {
			return kept, err
		}
	}
	for dir := range dirs {
		s.prune(dir)
	}
	st.Packs = slices.Delete(st.Packs, i, i+1)
	return kept, s.save(st)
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

// CleanUp ends what a stop cut short. Call once at start.
func (s *Store) CleanUp() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	st, err := s.Load()
	if err != nil {
		return err
	}
	return errors.Join(s.clearTmp(), s.finishPacks(st))
}

func (s *Store) clearTmp() error {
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
		err = errors.Join(err, r.RemoveAll(e.Name()))
	}
	return err
}

func (s *Store) finishPacks(st State) error {
	top, err := s.openPresets(".", nil)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	defer top.Close()
	list, err := entries(top)
	for _, e := range list {
		if e.IsDir() {
			err = errors.Join(err, s.finishPlugin(st, top, e.Name()))
		}
	}
	return err
}

// finishPlugin: <Name>.new gets its name when the state lists the pack, else goes.
func (s *Store) finishPlugin(st State, top *os.Root, plugin string) error {
	r, err := enter(top, plugin)
	if err != nil {
		return err
	}
	defer r.Close()
	list, err := entries(r)
	for _, e := range list {
		name, isNew := strings.CutSuffix(e.Name(), newSuffix)
		if !isNew {
			continue
		}
		i := st.pack(plugin, name)
		_, there := r.Lstat(name)
		switch {
		case !e.IsDir() || !st.knows(plugin):
			err = errors.Join(err, fmt.Errorf("%s is not ours, left there", filepath.Join(s.PresetRoot, plugin, e.Name())))
		case i < 0 || len(st.Packs[i].Files) == 0:
			err = errors.Join(err, r.RemoveAll(e.Name()))
		case errors.Is(there, fs.ErrNotExist):
			err = errors.Join(err, r.Rename(e.Name(), name), syncDir(r))
		default:
			err = errors.Join(err, fmt.Errorf("%s: the pack is there twice, left there", filepath.Join(s.PresetRoot, plugin, e.Name())))
		}
	}
	return err
}
