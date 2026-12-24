package plugins

import (
	"context"
	"fmt"
	"log"
	"maps"
	"path/filepath"
	"slices"
	"strings"
)

// Report tells the page what goes on. total 0: not known.
type Report func(step string, done, total int64)

// Result of Install or AddFiles. Notes: sentences for the user.
type Result struct{ Plugins, Packs, Notes []string }

// hasRecipePack: also when the user had the name and ours got " (2)".
func (st State) hasRecipePack(plugin, name string) bool {
	plugin = cleanName(plugin)
	return slices.ContainsFunc(st.Packs, func(p Pack) bool {
		return p.Plugin == plugin && p.Source == "recipe" && !p.Removing && isPackOf(p.Name, name)
	})
}

// isPackOf: folder name pack came from the recipe's name.
func isPackOf(pack, name string) bool {
	name = cleanName(name)
	return pack == name || strings.HasPrefix(pack, name+" (")
}

// Install brings the plugin of a recipe and its presets. What is there and
// not changed is skipped. A preset pack that fails is a note.
func (s *Store) Install(ctx context.Context, r Recipe, report Report) (Result, error) {
	return s.run(ctx, report, func(j *job) error { return j.install(r) })
}

func (j *job) install(r Recipe) error {
	if r.IsWindows() {
		return ErrWindows
	}
	s := j.s
	st, err := s.settled()
	if err != nil {
		return fmt.Errorf("The list of installed plugins cannot be changed: %w", err)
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
		if pkg, err = j.download(r.Name, r.Name, r.Package.URL, r.Package.SHA256, r.Package.Size, only); err != nil {
			return err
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
			src, err = j.download("The presets from "+p.Name, "presets from "+p.Name, p.URL, p.SHA256, p.Size, []string{p.From})
			if stop := j.stopped(); stop != nil {
				return stop
			}
			if err != nil {
				j.note("%v", err)
				continue
			}
		}
		if _, err := j.presets(p.Name, "recipe", src, p.From, find); err != nil {
			return err
		}
	}
	// user asked for them: what is still missing now failed
	err = s.change(func(st *State) error {
		i := slices.IndexFunc(st.Plugins, func(p Plugin) bool { return p.ID == r.ID })
		if i < 0 || len(st.Plugins[i].RemovedPacks) == 0 {
			return errSame
		}
		st.Plugins[i].RemovedPacks = nil
		return nil
	})
	if err != nil {
		log.Printf("plugins: %v", err) // no reason to take the plugin back
	}
	return nil
}

func (j *job) setPhase(id, phase string) error {
	var was Plugin
	set := func(to, back string) error {
		return j.s.change(func(st *State) error {
			for i := range st.Plugins {
				if st.Plugins[i].ID == id {
					was, st.Plugins[i].Phase, st.Plugins[i].Was = st.Plugins[i], to, back
				}
			}
			return nil
		})
	}
	if err := set(phase, ""); err != nil {
		return err
	}
	old := was
	j.undos = append(j.undos, func() error { return set(old.Phase, old.Was) })
	return nil
}

// presets converts, tries and adds what glob finds in src: one pack per
// class. Trouble is a note, error means stopped. Gives files not readable.
func (j *job) presets(name, source, src, glob string, find func(classID string) (target, bool)) ([]badFile, error) {
	s, step := j.s, "Adding presets from "+name
	if err := j.step(step); err != nil {
		return nil, err
	}
	var classes map[string]*Converted
	var bad []badFile
	err := s.room()
	if err == nil && j.have == nil {
		j.have, err = s.digests()
	}
	if err == nil {
		classes, bad, err = s.convert(src, glob, j.path(j.work, "out"), j.have)
	}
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
		if err := j.stopped(); err != nil {
			return nil, err
		}
		if !ok {
			skipped += c.Bad
			if name := pluginOf(id); name != "" {
				j.note("These presets need %s, which is not installed.", name)
			} else {
				j.note("These presets are for a plugin that is not installed.")
			}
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
		if err := j.addPack(Pack{Plugin: t.name, ClassID: id, Name: name, Source: source, Same: c.Same, Bad: c.Bad, Shares: c.shares}, c); err != nil {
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
	if err := j.s.room(); err != nil {
		return err
	}
	before, err := j.s.Load()
	if err != nil {
		return err
	}
	if p, err = j.s.AddPack(p, c.Dir); err != nil {
		return err
	}
	for path := range p.Files { // next convert must know them
		if d := c.digests[filepath.Base(path)]; d != "" {
			j.have[d] = path
		}
	}
	if i := before.pack(p.Plugin, p.Name); i < 0 {
		j.undos = append(j.undos, func() error { _, err := j.s.takePack(p.Plugin, p.Name, false); return err })
	} else if was := before.Packs[i]; len(was.Shares) != len(p.Shares) {
		j.undos = append(j.undos, func() error {
			return j.s.change(func(st *State) error {
				if i := st.pack(p.Plugin, p.Name); i >= 0 {
					st.Packs[i] = was
				}
				return nil
			})
		})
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
