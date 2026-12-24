package plugins

// rows.go: the list for the page. Cheap: no helper, no hashing.

import (
	"cmp"
	"net/url"
	"path/filepath"
	"slices"
	"strings"

	"push-manager/pluginracks"
)

// Row: one plugin on the page.
type Row struct {
	ID        string    `json:"id"`
	Name      string    `json:"name"`
	Kind      string    `json:"kind"`
	Size      int64     `json:"size"`  // bytes to download, presets too
	Hosts     []string  `json:"hosts"` // where from
	Homepage  string    `json:"homepage"`
	Phase     string    `json:"phase"` // "" = not managed
	Managed   bool      `json:"managed"`
	Installed bool      `json:"installed"` // a bundle is there, or waits for the restart
	Recipe    bool      `json:"recipe"`
	Windows   bool      `json:"windows"` // a Windows plugin, or a recipe for one
	Packs     []RowPack `json:"packs"`
	Missing   Missing   `json:"missing"`
}

// Missing: presets of the recipe that are not here, and what Install would
// download now. Only for a plugin that is ours and in place. No names but a
// size: only the plugin itself. Lists are never nil.
type Missing struct {
	Names   []string `json:"names"`
	Size    int64    `json:"size"`
	Hosts   []string `json:"hosts"`   // where from
	Removed []string `json:"removed"` // of Names: the user took these away
}

// NoneMissing: also for the page while a job runs.
func NoneMissing() Missing { return Missing{Names: []string{}, Hosts: []string{}, Removed: []string{}} }

// RowPack: Plugin and Name are what RemovePack takes.
type RowPack struct {
	Plugin string `json:"plugin"`
	Name   string `json:"name"`
	Source string `json:"source"`
	Count  int    `json:"count"` // Same too
	Same   int    `json:"same"`  // were in the library already
}

// NeedsRestart: something waits for the next Live restart.
func (st State) NeedsRestart() bool {
	return slices.ContainsFunc(st.Plugins, func(p Plugin) bool { return p.Phase != phaseReady })
}

// InPhase: a plugin is in one of these phases.
func (st State) InPhase(phases ...string) bool {
	return slices.ContainsFunc(st.Plugins, func(p Plugin) bool { return slices.Contains(phases, p.Phase) })
}

func (p Plugin) onDisk() bool {
	for path := range p.Bundles {
		if exists(path) {
			return true
		}
	}
	return false
}

// Rows: recipes in file order, then the rest by name: our other plugins,
// bundles we did not install, packs whose plugin is gone. A recipe's row
// stands for all its bundles.
func (s *Store) Rows(st State, rs []Recipe) []Row {
	shown := map[string]bool{} // plugin IDs, bundle paths
	packed := map[string]bool{}
	packs := func(names ...string) []RowPack {
		list := []RowPack{}
		for _, p := range st.Packs {
			if !p.Removing && !packed[p.Plugin] && slices.Contains(names, p.Plugin) {
				list = append(list, RowPack{p.Plugin, p.Name, p.Source, len(p.Files) + p.Same, p.Same})
			}
		}
		for _, n := range names {
			packed[n] = true
		}
		return list
	}
	manage := func(row *Row, p Plugin) {
		row.Phase, row.Managed, row.Installed = p.Phase, true, row.Installed || p.onDisk()
		row.Windows = row.Windows || s.isWindows(p)
		shown[p.ID] = true
		for path := range p.Bundles {
			shown[path] = true
		}
	}

	var first, rest []Row
	for _, r := range rs {
		row := Row{ID: r.ID, Name: r.Name, Kind: r.Kind, Homepage: r.Homepage, Size: r.Package.Size, Hosts: hosts(r), Recipe: true, Windows: r.IsWindows(), Missing: NoneMissing()}
		for _, p := range r.Presets {
			if p.URL != "" {
				row.Size += p.Size
			}
		}
		names := []string{cleanName(r.Name)} // of folders in PresetRoot
		for _, b := range r.Package.Bundles {
			path := filepath.Join(s.VST3Dir, filepath.Base(b))
			row.Installed = row.Installed || exists(path)
			shown[path] = true
			names = append(names, cleanName(bundleName(path)))
		}
		i := slices.IndexFunc(st.Plugins, func(p Plugin) bool { return p.ID == r.ID })
		if i < 0 { // Add gave it another ID
			i = slices.IndexFunc(st.Plugins, r.covers)
		}
		if i >= 0 {
			manage(&row, st.Plugins[i])
			names = append(names, cleanName(st.Plugins[i].Name))
			if row.Installed {
				row.Missing = s.missing(st, st.Plugins[i], r)
			}
		}
		row.Packs = packs(names...)
		first = append(first, row)
	}
	for _, p := range st.Plugins {
		if !shown[p.ID] {
			row := Row{ID: p.ID, Name: p.Name, Hosts: []string{}, Missing: NoneMissing(), Packs: packs(cleanName(p.Name))}
			manage(&row, p)
			rest = append(rest, row)
		}
	}
	for _, path := range s.bundlesOnDisk() {
		if shown[path] || pluginracks.HasLiveDevice(path) {
			continue
		}
		rel, _ := filepath.Rel(s.VST3Dir, path)
		name := bundleName(path)
		rest = append(rest, Row{ID: "disk:" + rel, Name: name, Installed: true, Hosts: []string{}, Missing: NoneMissing(), Packs: packs(cleanName(name))})
	}
	for _, p := range st.Packs {
		if !p.Removing && !packed[p.Plugin] {
			rest = append(rest, Row{ID: "packs:" + p.Plugin, Name: p.Plugin, Hosts: []string{}, Missing: NoneMissing(), Packs: packs(p.Plugin)})
		}
	}
	slices.SortStableFunc(rest, func(a, b Row) int {
		return cmp.Or(strings.Compare(strings.ToLower(a.Name), strings.ToLower(b.Name)), strings.Compare(a.ID, b.ID))
	})
	return append(first, rest...)
}

// missing goes the way of Install. One thing it does not see: a bundle that
// was changed by hand. That needs hashing, and Install brings the package.
func (s *Store) missing(st State, p Plugin, r Recipe) Missing {
	m, from := NoneMissing(), Recipe{}
	_, placed := s.placed(p, r)
	pkg := p.ID != r.ID || !placed
	for _, src := range r.Presets {
		if st.hasRecipePack(r.Name, src.Name) {
			continue
		}
		m.Names = append(m.Names, src.Name)
		if slices.ContainsFunc(p.RemovedPacks, func(pack string) bool { return isPackOf(pack, src.Name) }) {
			m.Removed = append(m.Removed, src.Name)
		}
		if src.URL == "" {
			pkg = true
			continue
		}
		m.Size += src.Size
		from.Presets = append(from.Presets, src)
	}
	if pkg {
		m.Size += r.Package.Size
		from.Package.URL = r.Package.URL
	}
	m.Hosts = hosts(from)
	return m
}

func hosts(r Recipe) []string {
	list := []string{}
	add := func(address string) {
		if u, err := url.Parse(address); err == nil && u.Hostname() != "" && !slices.Contains(list, u.Hostname()) {
			list = append(list, u.Hostname())
		}
	}
	add(r.Package.URL)
	for _, p := range r.Presets {
		add(p.URL)
	}
	return list
}
