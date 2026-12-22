package plugins

import (
	"context"
	"errors"
	"fmt"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
)

const minFree = 3 << 30

// Report tells the page what goes on. total 0: not known.
type Report func(step string, done, total int64)

// Result of Install or AddFiles. Notes: sentences for the user.
type Result struct{ Plugins, Packs, Notes []string }

const noteMissing = "These presets are for a plugin that is not installed."

// job: one Install or AddFiles. One at a time: the caller sees to that.
// Errors and notes are for the user: one sentence, detail after a colon.
type job struct {
	s      *Store
	ctx    context.Context
	report Report
	dir    string // in tmp/, only root writes: downloads, bundles to place
	work   string // in dir, user ableton writes: unpacked, converted
	n      int
	res    Result
	undos  []func() error
}

// run gives do a job folder. Error, also a stop: takes back what do did.
func (s *Store) run(ctx context.Context, report Report, do func(*job) error) (Result, error) {
	j := &job{s: s, ctx: ctx, report: report}
	if j.report == nil {
		j.report = func(string, int64, int64) {}
	}
	tmp := filepath.Join(s.Dir, "tmp")
	if err := os.MkdirAll(tmp, 0o755); err != nil {
		return Result{}, fmt.Errorf("The work folder cannot be made: %w", err)
	}
	if err := s.room(tmp); err != nil {
		return Result{}, err
	}
	var err error
	if j.dir, err = os.MkdirTemp(tmp, "job-"); err == nil {
		defer os.RemoveAll(j.dir)
		j.work = filepath.Join(j.dir, "work")
		err = errors.Join(os.Chmod(j.dir, 0o755), s.workFolder(j.work))
	}
	if err != nil {
		return Result{}, fmt.Errorf("The work folder cannot be made: %w", err)
	}
	if err := do(j); err != nil {
		for _, undo := range slices.Backward(j.undos) {
			if e := undo(); e != nil {
				err = fmt.Errorf("%w (not all of it could be taken back: %v)", err, e)
			}
		}
		return Result{}, err
	}
	return j.res, nil
}

func (s *Store) workFolder(path string) error {
	if err := os.Mkdir(path, 0o755); err != nil {
		return err
	}
	r, err := s.openJob(path)
	if err != nil {
		return err
	}
	defer r.Close()
	return errors.Join(r.Chmod(".", 0o755), s.Chown(r, "."))
}

func (s *Store) room(dir string) error {
	ask := s.Free
	if ask == nil {
		ask = freeBytes
	}
	free, err := ask(dir)
	if err != nil {
		return fmt.Errorf("The free space cannot be read: %w", err)
	}
	if free < minFree {
		return fmt.Errorf("There is not enough free space on Push: 3 GB are needed, %.1f GB are free.", float64(free)/(1<<30))
	}
	return nil
}

func freeBytes(dir string) (uint64, error) {
	var st syscall.Statfs_t
	if err := syscall.Statfs(dir, &st); err != nil {
		return 0, err
	}
	return uint64(st.Bavail) * uint64(st.Bsize), nil
}

// step starts the next part, or ends the job when it was stopped.
func (j *job) step(name string) error {
	if err := j.stopped(); err != nil {
		return err
	}
	j.report(name, 0, 0)
	return nil
}

func (j *job) stopped() error {
	if err := j.ctx.Err(); err != nil {
		return fmt.Errorf("The job was stopped: %w", err)
	}
	return nil
}

func (j *job) path(dir, kind string) string {
	j.n++
	return filepath.Join(dir, fmt.Sprintf("%s-%d", kind, j.n))
}

// note says a thing once.
func (j *job) note(format string, a ...any) {
	if n := fmt.Sprintf(format, a...); !slices.Contains(j.res.Notes, n) {
		j.res.Notes = append(j.res.Notes, n)
	}
}

func count(n int, what string) string {
	if n == 1 {
		return "1 " + what
	}
	return fmt.Sprintf("%d %ss", n, what)
}

// download fetches and unpacks, only these globs. Gives the folder.
func (j *job) download(name, url, sum string, size int64, only []string) (string, error) {
	if err := j.step("Downloading " + name); err != nil {
		return "", err
	}
	file := j.path(j.dir, "download")
	defer os.Remove(file)
	err := j.s.fetch(j.ctx, url, sum, size, file, func(done, total int64) { j.report("Downloading "+name, done, total) })
	if err != nil {
		return "", err
	}
	return j.unpack(name, file, only)
}

func (j *job) unpack(name, file string, only []string) (string, error) {
	if err := j.step("Unpacking " + name); err != nil {
		return "", err
	}
	dir := j.path(j.work, "in")
	args := []string{"unpack", file, dir}
	for _, g := range only {
		args = append(args, "--only="+g)
	}
	var said struct{}
	return dir, j.s.ask(&said, args...)
}

// hasRecipePack: also when the user had the name and ours got " (2)".
func (st State) hasRecipePack(plugin, name string) bool {
	plugin, name = cleanName(plugin), cleanName(name)
	return slices.ContainsFunc(st.Packs, func(p Pack) bool {
		return p.Plugin == plugin && p.Source == "recipe" && (p.Name == name || strings.HasPrefix(p.Name, name+" ("))
	})
}

// Install brings the plugin of a recipe and its presets. What is there and
// not changed is skipped. A preset pack that fails is a note.
func (s *Store) Install(ctx context.Context, r Recipe, report Report) (Result, error) {
	return s.run(ctx, report, func(j *job) error { return j.install(r) })
}

func (j *job) install(r Recipe) error {
	s := j.s
	st, err := s.Load()
	if err != nil {
		return fmt.Errorf("The list of installed plugins cannot be read: %w", err)
	}
	have := false
	if i := slices.IndexFunc(st.Plugins, func(p Plugin) bool { return p.ID == r.ID }); i >= 0 {
		var phase string
		if phase, have = s.intact(st.Plugins[i], r); have && phase != st.Plugins[i].Phase {
			if err := j.setPhase(r.ID, phase); err != nil {
				return fmt.Errorf("%s could not be installed: %w", r.Name, err)
			}
		}
	}

	var only []string // from the package
	if !have {
		for _, b := range r.Package.Bundles {
			only = append(only, b+"/**")
		}
	}
	var packs []PresetSource
	for _, p := range r.Presets {
		if st.hasRecipePack(r.Name, p.Name) {
			continue
		}
		packs = append(packs, p)
		if p.URL == "" {
			only = append(only, p.From)
		}
	}
	if have && len(packs) == 0 {
		j.note("%s is already installed.", r.Name)
		return nil
	}

	pkg := ""
	if len(only) > 0 {
		if pkg, err = j.download(r.Name, r.Package.URL, r.Package.SHA256, r.Package.Size, only); err != nil {
			return j.failed(err, "%s could not be downloaded", r.Name)
		}
	}
	if !have {
		var bundles []string
		for _, b := range r.Package.Bundles {
			bundles = append(bundles, filepath.Join(pkg, filepath.FromSlash(b)))
		}
		classes, err := j.check(r.Name, bundles, r.Package.ClassIDs)
		if err != nil {
			return err
		}
		p := Plugin{ID: r.ID, Name: r.Name, Version: r.Package.Version, Classes: classes}
		if err := j.place(p, bundles); err != nil {
			return j.failed(err, "%s could not be installed", r.Name)
		}
	}
	find := func(classID string) (target, bool) {
		st, err := s.Load()
		if err != nil {
			return target{}, false
		}
		return s.managed(st, r.ID, classID)
	}
	for _, p := range packs {
		src := pkg
		if p.URL != "" {
			src, err = j.download("presets from "+p.Name, p.URL, p.SHA256, p.Size, []string{p.From})
			if stop := j.stopped(); stop != nil {
				return stop
			}
			if err != nil {
				j.note("The presets from %s could not be downloaded: %v", p.Name, err)
				continue
			}
		}
		if _, err := j.presets(p.Name, "recipe", src, p.From, find); err != nil {
			return err
		}
	}
	return nil
}

// failed: what went wrong, or that the job was stopped.
func (j *job) failed(err error, format string, a ...any) error {
	if stop := j.stopped(); stop != nil {
		return stop
	}
	return fmt.Errorf("%s: %w", fmt.Sprintf(format, a...), err)
}

func (j *job) setPhase(id, phase string) error {
	was := ""
	set := func(to string) error {
		return j.s.change(func(st *State) error {
			for i := range st.Plugins {
				if st.Plugins[i].ID == id {
					was, st.Plugins[i].Phase = st.Plugins[i].Phase, to
				}
			}
			return nil
		})
	}
	if err := set(phase); err != nil {
		return err
	}
	old := was
	j.undos = append(j.undos, func() error { return set(old) })
	return nil
}

// presets converts, tries and adds what glob finds in src: one pack per
// class. Trouble is a note, error means stopped. Gives files not readable.
func (j *job) presets(name, source, src, glob string, find func(classID string) (target, bool)) ([]badFile, error) {
	s, step := j.s, "Adding presets from "+name
	if err := j.step(step); err != nil {
		return nil, err
	}
	classes, bad, err := s.convert(src, glob, j.path(j.work, "out"))
	if err != nil {
		j.note("The presets from %s could not be added: %v", name, err)
		return nil, nil
	}
	skipped, found := 0, false
	for _, id := range slices.Sorted(maps.Keys(classes)) {
		c := classes[id]
		if err := j.step(step); err != nil {
			return nil, err
		}
		if id == "" { // not readable
			skipped += c.Bad
			continue
		}
		found = true
		t, ok := find(id)
		if !ok {
			skipped += c.Bad
			j.note(noteMissing)
			continue
		}
		if err := s.Try(t.bundle, id, c); err != nil {
			j.note("The presets from %s could not be added: %v", name, err)
			continue
		}
		skipped += c.Bad
		if err := j.stopped(); err != nil {
			return nil, err
		}
		if c.Files == 0 && c.Same == 0 {
			continue
		}
		if err := j.addPack(Pack{Plugin: t.name, ClassID: id, Name: name, Source: source, Same: c.Same, Bad: c.Bad}, c); err != nil {
			j.note("The presets from %s could not be added: %v", name, err)
		}
	}
	if skipped > 0 {
		j.note("%s from %s could not be used.", count(skipped, "preset"), name)
	}
	if !found && skipped == 0 && source == "recipe" {
		j.note("There are no presets in %s.", name)
	}
	return bad, nil
}

func (j *job) addPack(p Pack, c *Converted) error {
	before, err := j.s.Load()
	if err != nil {
		return err
	}
	if p, err = j.s.AddPack(p, c.Dir); err != nil {
		return err
	}
	if before.pack(p.Plugin, p.Name) < 0 {
		j.undos = append(j.undos, func() error { _, err := j.s.RemovePack(p.Plugin, p.Name); return err })
	}
	j.res.Packs = append(j.res.Packs, p.Name)
	if p.Source == "user" && c.Files > 0 {
		j.note("%s: %s added.", p.Plugin, count(c.Files, "preset"))
	}
	if c.Same > 0 {
		verb := "were"
		if c.Same == 1 {
			verb = "was"
		}
		j.note("%s: %s %s in your library already.", p.Plugin, count(c.Same, "preset"), verb)
	}
	return nil
}
