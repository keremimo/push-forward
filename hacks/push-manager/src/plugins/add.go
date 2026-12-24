package plugins

// add.go: plugins and presets from files the user gives us.

import (
	"context"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

const loosePack = "My presets"

// group: files that make one pack. Scan reads dir, convert reads src.
type group struct {
	name, dir, src string
	got            scanned
}

// NewUpload makes a folder for AddFiles. Error when space is short.
func (s *Store) NewUpload() (string, error) {
	tmp := filepath.Join(s.Dir, "tmp")
	if err := os.MkdirAll(tmp, 0o755); err != nil {
		return "", fmt.Errorf("The work folder cannot be made: %w", err)
	}
	if err := s.room(); err != nil {
		return "", fmt.Errorf("Push cannot do this now: %w", err)
	}
	dir, err := os.MkdirTemp(tmp, "upload-")
	if err != nil {
		return "", fmt.Errorf("The work folder cannot be made: %w", err)
	}
	return dir, os.Chmod(dir, 0o755) // user ableton reads it
}

// AddFiles takes what is in dir, a folder in tmp/, and removes dir.
// Subfolders and files must be readable for user ableton.
func (s *Store) AddFiles(ctx context.Context, dir string, report Report) (Result, error) {
	rel, err := under(filepath.Join(s.Dir, "tmp"), dir)
	if err != nil || rel == "." {
		return Result{}, fmt.Errorf("The uploaded files are not in the work folder: %s", dir)
	}
	defer os.RemoveAll(dir)
	return s.run(ctx, report, func(j *job) error { return j.addFiles(dir) })
}

func (j *job) addFiles(dir string) error {
	groups, err := j.sort(dir)
	if err != nil {
		return j.failed(err, "The uploaded files cannot be read")
	}
	// all plugins before any presets: they may come in different files
	for i := range groups {
		if err := j.scan(&groups[i]); err != nil {
			return err
		}
	}
	for _, g := range groups {
		if err := j.addBundles(g); err != nil {
			return err
		}
	}
	unknown := 0
	for _, g := range groups {
		n, err := j.addPresets(g)
		if err != nil {
			return err
		}
		unknown += n
	}
	r := j.res
	switch {
	case len(r.Plugins)+len(r.Packs)+len(r.Notes) == 0:
		j.note("No plugin or known preset in this file.")
	case unknown == 1:
		j.note("1 file was not recognised.")
	case unknown > 1:
		j.note("%d files were not recognised.", unknown)
	}
	return nil
}

// sort makes the groups: one per archive, bank and top folder, one for all
// loose files. Moves files to the job folder. Archives in archives stay.
func (j *job) sort(dir string) ([]group, error) {
	tmp := filepath.Join(j.s.Dir, "tmp")
	r, err := j.s.openJob(tmp)
	if err != nil {
		return nil, err
	}
	defer r.Close()
	in := func(path string) string { rel, _ := filepath.Rel(tmp, path); return rel }
	newGroup := func(name string) (group, error) {
		d := j.path(j.dir, "in")
		return group{name: name, dir: d, src: d}, os.Mkdir(d, 0o755)
	}
	from, err := j.s.openJob(dir)
	if err != nil {
		return nil, err
	}
	defer from.Close()
	list, err := entries(from)
	if err != nil {
		return nil, err
	}

	// archives first, also those in folders
	var groups []group
	err = fs.WalkDir(from.FS(), ".", func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() && isBundle(d.Name()) {
			return fs.SkipDir
		}
		if !d.Type().IsRegular() || isJunk(d.Name()) || !isArchive(from, p) {
			return nil
		}
		file := j.path(j.dir, "archive")
		if err := errors.Join(r.Rename(in(filepath.Join(dir, p)), in(file)), r.Chmod(in(file), 0o644)); err != nil {
			return err
		}
		defer os.Remove(file)
		folder, err := j.unpack(d.Name(), file, nil)
		if stop := j.stopped(); stop != nil {
			return stop
		}
		if err != nil {
			j.note("%s could not be unpacked: %v", d.Name(), err)
			return nil
		}
		groups = append(groups, group{name: stem(d.Name()), dir: folder, src: folder})
		return nil
	})
	if err != nil {
		return nil, err
	}

	loose := -1
	var names []string
	for _, e := range list {
		path := filepath.Join(dir, e.Name())
		if isJunk(e.Name()) || !exists(path) { // archive: moved
			continue
		}
		single := e.IsDir() || strings.EqualFold(filepath.Ext(e.Name()), ".vitalbank")
		i := loose
		if single || loose < 0 {
			name := e.Name()
			if !e.IsDir() || isBundle(name) {
				name = stem(name)
			}
			g, err := newGroup(name)
			if err != nil {
				return nil, err
			}
			if e.IsDir() && !isBundle(e.Name()) {
				g.src = filepath.Join(g.dir, e.Name())
			}
			groups = append(groups, g)
			i = len(groups) - 1
		}
		if !single {
			loose = i
			names = append(names, e.Name())
		}
		if err := r.Rename(in(path), in(filepath.Join(groups[i].dir, e.Name()))); err != nil {
			return nil, err
		}
	}
	if len(names) > 1 {
		groups[loose].name = loosePack
	}
	return groups, nil
}

func isJunk(name string) bool {
	return strings.HasPrefix(name, "._") || name == ".DS_Store" || name == "__MACOSX"
}

// stem: name with no extension.
func stem(name string) string {
	s := strings.TrimSuffix(name, filepath.Ext(name))
	if strings.EqualFold(filepath.Ext(s), ".tar") {
		s = s[:len(s)-len(".tar")]
	}
	return s
}

// isArchive goes by content. The unpack helper reads the same kinds.
func isArchive(r *os.Root, name string) bool {
	switch strings.ToLower(filepath.Ext(name)) {
	case ".vitalbank", ".vital", ".fxp", presetExt, bundleExt: // one preset file or plugin, whatever it looks like
		return false
	}
	f, err := openRegular(r, name)
	if err != nil {
		return false
	}
	defer f.Close()
	head := make([]byte, 262)
	n, _ := io.ReadFull(f, head)
	h := string(head[:n])
	for _, magic := range []string{"PK\x03\x04", "PK\x05\x06", "!<arch>\n", "\xfd7zXZ\x00", "\x1f\x8b"} {
		if strings.HasPrefix(h, magic) {
			return true
		}
	}
	return strings.HasSuffix(h, "ustar") && n == len(head)
}

type scanned struct {
	Bundles []struct{ Path, Name, System string }
	Presets int
	Unknown int
}

func (j *job) scan(g *group) error {
	if err := j.step("Looking at " + g.name); err != nil {
		return err
	}
	if err := j.s.ask(&g.got, "scan", g.dir); err != nil {
		j.note("%s could not be read: %v", g.name, err)
	}
	return nil
}

func (j *job) addBundles(g group) error {
	for _, b := range g.got.Bundles {
		if _, err := under(g.dir, b.Path); err != nil || !isBundle(filepath.Base(b.Path)) {
			j.note("%s could not be read: bad helper output", g.name)
			continue
		}
		switch b.System {
		case "linux":
			if err := j.addBundle(b.Path); err != nil {
				return err
			}
		case "windows", "windows32":
			j.note("This is a Windows plugin. Push needs the Linux version.")
		case "mac":
			j.note("This is a Mac plugin. Push needs the Linux version.")
		default:
			j.note("%s holds no plugin that Push can use.", filepath.Base(b.Path))
		}
	}
	return nil
}

// addPresets gives the number of unknown files.
func (j *job) addPresets(g group) (unknown int, err error) {
	unknown = g.got.Unknown - countJunk(g.dir)
	if g.got.Presets+unknown <= 0 {
		return 0, nil
	}
	bad, err := j.presets(g.name, "user", g.src, "", func(classID string) (target, bool) {
		st, err := j.s.Load()
		if err != nil {
			return target{}, false
		}
		if t, ok := j.s.managed(st, "", classID); ok {
			return t, true
		}
		return j.onDisk(st, classID)
	})
	for _, b := range bad {
		// counted as a preset not usable. In a bank: the bank is known
		if exists(filepath.Join(g.src, filepath.FromSlash(b.File))) {
			unknown--
		}
	}
	return max(unknown, 0), err
}

// countJunk: Mac leftovers that scan counts as unknown files.
func countJunk(dir string) (n int) {
	_ = filepath.WalkDir(dir, func(p string, d fs.DirEntry, err error) error {
		if err == nil && d.IsDir() && p != dir && isBundle(d.Name()) {
			return fs.SkipDir
		}
		if err == nil && d.Name() == ".DS_Store" && d.Type().IsRegular() {
			n++
		}
		return nil
	})
	return n
}

// addBundle puts in a plugin with no recipe. Trouble is a note.
func (j *job) addBundle(path string) error {
	s, base, name := j.s, filepath.Base(path), bundleName(path)
	if cleanName(base) != base {
		j.note("A plugin has a name that cannot be used: %q", base)
		return nil
	}
	st, err := s.Load()
	if err != nil {
		return fmt.Errorf("The list of installed plugins cannot be read: %w", err)
	}
	at := slices.IndexFunc(st.Plugins, func(p Plugin) bool {
		for b := range p.Bundles {
			if strings.EqualFold(filepath.Base(b), base) && exists(b) {
				return true
			}
		}
		return false
	})
	if at >= 0 && st.Plugins[at].Phase == phaseRemoving {
		p := st.Plugins[at]
		if err := j.setPhase(p.ID, s.keptPhase(p)); err != nil {
			return fmt.Errorf("%s could not be installed: %w", p.Name, err)
		}
		j.note("%s stays installed.", p.Name)
		return nil
	}
	list, _ := os.ReadDir(s.VST3Dir)
	if at >= 0 || slices.ContainsFunc(list, func(e fs.DirEntry) bool { return strings.EqualFold(e.Name(), base) }) {
		j.note("%s is already installed. Nothing changed.", name)
		return nil
	}
	classes, err := j.check(name, []string{path}, nil)
	if err == nil {
		if err = j.place(Plugin{ID: st.userID(name), Name: name, Classes: classes}, []string{path}); err != nil {
			err = fmt.Errorf("%s could not be installed: %w", name, err)
		}
	}
	if stop := j.stopped(); stop != nil {
		return stop
	}
	if err != nil {
		j.note("%v", err)
	}
	return nil
}

// userID: "My Synth 2" -> user-my-synth-2, and one more number when used.
func (st State) userID(name string) string {
	id := "user-" + strings.Map(func(r rune) rune {
		if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' {
			return r
		}
		return '-'
	}, strings.ToLower(name))
	free := id
	for n := 2; slices.ContainsFunc(st.Plugins, func(p Plugin) bool { return p.ID == free }); n++ {
		free = fmt.Sprintf("%s-%d", id, n)
	}
	return free
}
