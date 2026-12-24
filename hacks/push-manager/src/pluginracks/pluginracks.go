// Package pluginracks writes one Live rack (.adg) per scanned VST3 into
// folders only it owns, so Push's browser shows them. It lists plugins with a
// helper (plugin_info.py), caches what the helper learns, and keeps a manifest
// per root: it removes only what the manifest lists, and only while no user
// saved over it (isBareRack). No Linux-only code outside the Runner's exec, so
// it tests on any computer.
package pluginracks

import (
	"bytes"
	"compress/gzip"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"sync"
	"syscall"

	"github.com/federico-pepe/ableton-push-hack/core/livedevice"

	"push-manager/plugintree"
)

// Manifest sits in each root: JSON array of paths relative to the root. A
// trailing "/" marks a folder this package made.
const Manifest = ".pluginracks"

const (
	flagAuto     = 1
	flagReadOnly = 2
	flagHidden   = 16
	flagProgram  = 1 << 15
	flagBypass   = 1 << 16
	otherFolder  = "Other"
)

// Plugin is one DB row.
type Plugin struct {
	UID    string `json:"uid"`
	Name   string `json:"name"`
	Vendor string `json:"vendor"`
	Path   string `json:"path"`
	Type   string `json:"type"` // DB device type: instr, audiofx, ...
}

// Kind: "instrument", "effect" or "" from the DB device type.
func (p Plugin) Kind() string {
	switch p.Type {
	case "instr":
		return "instrument"
	case "audiofx":
		return "effect"
	}
	return ""
}

// Info is what the helper reads from one bundle.
type Info struct {
	Vendor  string  `json:"vendor"`
	Classes []Class `json:"classes"`
}

// Class is one VST3 class in a bundle.
type Class struct {
	UID    string  `json:"uid"`
	Name   string  `json:"name"`
	Kind   string  `json:"kind"` // instrument, effect, other
	Params []Param `json:"params"`
}

// Param is one plugin parameter, flags raw from VST3.
type Param struct {
	ID    uint32 `json:"id"`
	Title string `json:"title"`
	Flags int32  `json:"flags"`
	List  bool   `json:"list"`
}

// Runner reads Live's plugin DB and a bundle. Fake in tests.
type Runner interface {
	List(db string) ([]Plugin, error)
	Info(bundle string) (Info, error)
}

// Config: where things are.
type Config struct {
	DB, FoldersFile, CacheFile string
	Roots                      map[string]string // "instrument", "effect" -> root folder
	Run                        Runner
	// Live's Defaults folder and our record of the files in it. "" = no parameter files.
	ConfigRoot, ConfigState string
}

// Result of one Sync or Clear.
type Result struct {
	Written int      `json:"written"`
	Removed int      `json:"removed"`
	Failed  []string `json:"failed"` // plugins whose Info failed (rack written without a map)
	Err     string   `json:"err"`    // set when nothing was changed
	Errors  []string `json:"errors"` // one ASCII line per problem; the rest still ran
}

func (r *Result) fail(format string, a ...any) {
	r.Errors = append(r.Errors, asciiOnly(fmt.Sprintf(format, a...)))
}

var mu sync.Mutex

// rackParams: params as a rack's encoder map.
func rackParams(ps []Param) []livedevice.RackParam {
	out := []livedevice.RackParam{}
	for _, p := range ps {
		out = append(out, livedevice.RackParam{ID: p.ID, Enum: p.List})
	}
	return out
}

var unsafeChars = regexp.MustCompile(`[^\w .()-]`)

// safeName: same rule as core's file names. Dot-only names get "_".
func safeName(s string) string {
	s = strings.TrimSpace(unsafeChars.ReplaceAllString(s, "_"))
	if s == "" || strings.Trim(s, ".") == "" {
		return "_"
	}
	return s
}

// asciiOnly: the panel font has no glyph beyond ASCII.
func asciiOnly(s string) string {
	var b strings.Builder
	for _, r := range s {
		if r < 0x20 || r > 0x7e {
			r = '_'
		}
		b.WriteRune(r)
	}
	return b.String()
}

type cacheEntry struct {
	MTime int64 `json:"mtime"`
	Info  Info  `json:"info"`
}

func loadCache(file string) map[string]cacheEntry {
	c := map[string]cacheEntry{}
	if data, err := os.ReadFile(file); err == nil {
		if json.Unmarshal(data, &c) != nil || c == nil {
			c = map[string]cacheEntry{}
		}
	}
	return c
}

func saveCache(file string, c map[string]cacheEntry) {
	data, err := json.Marshal(c)
	if err != nil {
		return
	}
	_ = writeAtomic(file, data, 0o644)
}

func writeAtomic(file string, data []byte, mode os.FileMode) error {
	if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(filepath.Dir(file), ".pluginracks-*.tmp")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Chmod(mode); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), file)
}

// bundleRoot: nearest .vst3 folder at or above p. p itself when none.
func bundleRoot(p string) string {
	for d := p; ; d = filepath.Dir(d) {
		if strings.HasSuffix(strings.ToLower(filepath.Base(d)), ".vst3") {
			return d
		}
		if filepath.Dir(d) == d {
			return p
		}
	}
}

// HasLiveDevice: bundle is a hack's own device, not a user's plugin.
func HasLiveDevice(bundle string) bool {
	bundle = bundleRoot(bundle)
	for _, p := range []string{"livedevice.json", "Resources/livedevice.json", "Contents/Resources/livedevice.json"} {
		if _, err := os.Stat(filepath.Join(bundle, p)); err == nil {
			return true
		}
	}
	return false
}

// want: one rack to write.
type want struct {
	kind, dir, base, uid, name string
	params                     []livedevice.RackParam
}

// kindFromCache: kind a past good run gave this UID in this bundle, else "".
func kindFromCache(c map[string]cacheEntry, bundle, uid string) string {
	for _, cl := range c[bundle].Info.Classes {
		if cl.UID == uid && (cl.Kind == "instrument" || cl.Kind == "effect") {
			return cl.Kind
		}
	}
	return ""
}

// BundleMTime: newer of the bundle folder and its module binary. 0 = unknown.
func BundleMTime(bundle string) int64 {
	bundle = bundleRoot(bundle)
	var m int64
	if st, err := os.Stat(bundle); err == nil {
		m = st.ModTime().UnixNano()
	}
	mods, _ := filepath.Glob(filepath.Join(bundle, "Contents", "x86_64-linux", "*.so"))
	for _, p := range mods {
		if st, err := os.Stat(p); err == nil && st.ModTime().UnixNano() > m {
			m = st.ModTime().UnixNano()
		}
	}
	return m
}

func folderFor(cfg plugintree.Config, name, vendor string) string {
	parts := cfg.PathOf(name)
	if len(parts) == 0 {
		if vendor == "" {
			vendor = otherFolder
		}
		parts = []string{vendor}
	}
	out := make([]string, len(parts))
	for i, p := range parts {
		out[i] = safeName(p)
	}
	return strings.Join(out, "/")
}

// Sync makes the roots match Live's plugin list.
func Sync(cfg Config) Result {
	mu.Lock()
	defer mu.Unlock()
	plugins, err := cfg.Run.List(cfg.DB)
	if err != nil {
		return Result{Err: err.Error()}
	}
	tree, err := plugintree.Load(cfg.FoldersFile)
	if err != nil {
		return Result{Err: "plugin-folders.json: " + err.Error()}
	}
	cache := loadCache(cfg.CacheFile)
	newCache := map[string]cacheEntry{}
	var res Result
	var wants []want
	var configs []wantConfig
	type got struct {
		info Info
		ok   bool
	}
	infos := map[string]got{} // one Info run per bundle per Sync
	for _, p := range plugins {
		bp := bundleRoot(p.Path)
		if HasLiveDevice(bp) {
			continue
		}
		g, seen := infos[bp]
		if !seen {
			mtime := BundleMTime(bp)
			if e, ok := cache[bp]; ok && e.MTime == mtime && mtime != 0 {
				g = got{e.Info, true}
				newCache[bp] = e
			} else if in, err := cfg.Run.Info(bp); err == nil {
				g = got{in, true}
				newCache[bp] = cacheEntry{MTime: mtime, Info: in}
			} else if e, ok := cache[bp]; ok {
				newCache[bp] = e // keep old, retry next time
			}
			infos[bp] = g
		}
		var cl *Class
		for i := range g.info.Classes {
			if g.info.Classes[i].UID == p.UID {
				cl = &g.info.Classes[i]
				break
			}
		}
		if cl != nil {
			kind := p.Kind() // DB first, then the class
			if kind == "" && (cl.Kind == "instrument" || cl.Kind == "effect") {
				kind = cl.Kind
			}
			if kind == "" {
				kind = kindFromCache(cache, bp, p.UID)
			}
			if kind == "" {
				res.fail("%s: unknown kind, no rack", p.Name)
				continue
			}
			ps := encoders(*cl)
			wants = append(wants, want{kind: kind, dir: folderFor(tree, p.Name, g.info.Vendor),
				base: safeName(cl.Name), uid: cl.UID, name: asciiOnly(cl.Name), params: rackParams(ps)})
			if len(ps) > 0 {
				c := wantConfig{rel: configPath(p.Vendor, p.Name), name: p.Name}
				if c.data, err = renderConfig(p.UID, kind, p.Name, ps); err != nil {
					res.fail("%s: %v", p.Name, err)
				}
				configs = append(configs, c)
			}
			continue
		}
		res.Failed = append(res.Failed, p.Name)
		configs = append(configs, wantConfig{rel: configPath(p.Vendor, p.Name), name: p.Name})
		kind := p.Kind()
		if kind == "" {
			kind = kindFromCache(cache, bp, p.UID)
		}
		if kind == "" {
			res.fail("%s: unknown kind, no rack", p.Name)
			continue
		}
		wants = append(wants, want{kind: kind, dir: folderFor(tree, p.Name, g.info.Vendor),
			base: safeName(p.Name), uid: p.UID, name: asciiOnly(p.Name)})
	}

	byRoot := map[string][]want{}
	for _, w := range wants {
		if root := cfg.Roots[w.kind]; root != "" {
			byRoot[root] = append(byRoot[root], w)
		}
	}
	roots := uniqueRoots(cfg.Roots)
	for _, root := range roots {
		syncRoot(root, byRoot[root], &res)
	}
	syncConfigs(cfg, configs, &res)
	saveCache(cfg.CacheFile, newCache)
	sort.Strings(res.Failed)
	return res
}

func uniqueRoots(m map[string]string) []string {
	seen := map[string]bool{}
	var out []string
	for _, k := range []string{"instrument", "effect"} {
		if r := m[k]; r != "" && !seen[r] {
			seen[r] = true
			out = append(out, r)
		}
	}
	return out
}

type manifest struct {
	files map[string]bool
	dirs  map[string]bool
}

// loadManifest: only clean relative paths survive.
func loadManifest(root string) (manifest, error) {
	m := manifest{files: map[string]bool{}, dirs: map[string]bool{}}
	data, err := os.ReadFile(filepath.Join(root, Manifest))
	if errors.Is(err, os.ErrNotExist) {
		return m, nil
	}
	if err != nil {
		return m, err
	}
	var list []string
	if err := json.Unmarshal(data, &list); err != nil {
		return m, fmt.Errorf("manifest does not parse: %v", err)
	}
	for _, e := range list {
		isDir := strings.HasSuffix(e, "/")
		c := path.Clean(strings.TrimSuffix(e, "/"))
		if c == "." || c == ".." || strings.HasPrefix(c, "../") || strings.HasPrefix(c, "/") ||
			strings.Contains(c, "\\") || c == Manifest || filepath.IsAbs(c) {
			continue
		}
		if isDir {
			m.dirs[c] = true
		} else {
			m.files[c] = true
		}
	}
	return m, nil
}

func saveManifest(root string, m manifest, owner [2]int) error {
	list := []string{}
	for f := range m.files {
		list = append(list, f)
	}
	for d := range m.dirs {
		list = append(list, d+"/")
	}
	sort.Strings(list)
	data, _ := json.MarshalIndent(list, "", "  ")
	p := filepath.Join(root, Manifest)
	if err := writeAtomic(p, append(data, '\n'), 0o644); err != nil {
		return err
	}
	chown(p, owner)
	return nil
}

// ownerOf: owner of the nearest existing parent of root. -1 when unknown.
func ownerOf(root string) [2]int {
	dir := filepath.Dir(root)
	for {
		if st, err := os.Stat(dir); err == nil {
			if s, ok := st.Sys().(*syscall.Stat_t); ok {
				return [2]int{int(s.Uid), int(s.Gid)}
			}
			break
		}
		next := filepath.Dir(dir)
		if next == dir {
			break
		}
		dir = next
	}
	return [2]int{-1, -1}
}

func chown(p string, o [2]int) {
	if o[0] >= 0 && os.Geteuid() == 0 {
		_ = os.Lchown(p, o[0], o[1])
	}
}

// mkdirSafe makes rel under root one folder at a time, never through a
// symlink. New folders go into dirs.
func mkdirSafe(root, rel string, owner [2]int, dirs map[string]bool) error {
	if _, err := os.Lstat(root); errors.Is(err, os.ErrNotExist) {
		if err := os.MkdirAll(root, 0o755); err != nil {
			return err
		}
		chown(root, owner)
	}
	cur, relCur := root, ""
	for _, comp := range strings.Split(rel, "/") {
		cur = filepath.Join(cur, comp)
		relCur = path.Join(relCur, comp)
		st, err := os.Lstat(cur)
		switch {
		case errors.Is(err, os.ErrNotExist):
			if err := os.Mkdir(cur, 0o755); err != nil {
				return err
			}
			chown(cur, owner)
			dirs[relCur] = true
		case err != nil:
			return err
		case !st.IsDir():
			return fmt.Errorf("%s is not a folder", cur)
		}
	}
	return nil
}

// isBareRack: rack with no plugin state in it, as we write them. Rack that Live
// saved has the state in <ProcessorState>. Not a rack at all: not bare. Empty: bare,
// a power cut leaves that. Error: disk cannot say.
// From core/livedevice (private there, and core is frozen).
func isBareRack(path string) (bool, error) {
	f, err := os.Open(path)
	if err != nil {
		return false, err
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, 16<<20))
	if err != nil || len(data) == 0 {
		return err == nil, err
	}
	z, err := gzip.NewReader(bytes.NewReader(data))
	if err != nil {
		return false, nil
	}
	xml, err := io.ReadAll(io.LimitReader(z, 16<<20))
	if err != nil {
		return false, nil
	}
	return bytes.Contains(xml, []byte("<ProcessorState />")) && !bytes.Contains(xml, []byte("<ProcessorState>")), nil
}

// dropSaved takes files off our list that the user saved over. Any doubt about
// what is in it: it is the user's. File gone, or folder on the way swapped: stays
// listed, for the code that deals with that. It gives those that the disk cannot
// read: nobody knows whose they are, so they stay as they are, and listed.
func (m manifest) dropSaved(root string, res *Result) (unread map[string]bool) {
	unread = map[string]bool{}
	for f := range m.files {
		p := filepath.Join(root, f)
		if parentsPlain(root, f) != nil {
			continue
		}
		st, err := os.Lstat(p)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		bare := false
		if err == nil && st.Mode().IsRegular() {
			bare, err = isBareRack(p)
		}
		if err != nil {
			unread[f] = true
			res.fail("%s: left as it is: %v", f, err)
		} else if !bare {
			delete(m.files, f)
		}
	}
	return unread
}

func syncRoot(root string, wants []want, res *Result) {
	old, err := loadManifest(root)
	if err != nil {
		res.fail("%s: %v", root, err)
		return
	}
	unread := old.dropSaved(root, res)
	owner := ownerOf(root)
	sort.Slice(wants, func(i, j int) bool {
		if wants[i].dir != wants[j].dir {
			return wants[i].dir < wants[j].dir
		}
		return wants[i].uid < wants[j].uid
	})
	taken := map[string]bool{}
	keep := manifest{files: map[string]bool{}, dirs: map[string]bool{}}
	for d := range old.dirs {
		keep.dirs[d] = true
	}
	for _, w := range wants {
		rel := ""
		for n := 1; ; n++ {
			name := w.base
			if n > 1 {
				name = fmt.Sprintf("%s (%d)", w.base, n)
			}
			rel = w.dir + "/" + name + ".adg"
			if taken[strings.ToLower(rel)] {
				continue
			}
			if _, err := os.Lstat(filepath.Join(root, rel)); err == nil && !old.files[rel] {
				continue // user's file, or user saved over ours
			}
			break
		}
		taken[strings.ToLower(rel)] = true
		if unread[rel] {
			continue
		}
		xml, err := livedevice.RenderRack(livedevice.Rack{UID: w.uid, Name: w.name, Effect: w.kind == "effect", Params: w.params})
		if err != nil {
			res.fail("%s: %v", w.name, err)
			continue
		}
		data, err := livedevice.GzipRack(xml)
		if err != nil {
			res.fail("%s: %v", w.name, err)
			continue
		}
		if err := mkdirSafe(root, w.dir, owner, keep.dirs); err != nil {
			res.fail("%s: %v", w.name, err)
			continue
		}
		full := filepath.Join(root, rel)
		if cur, err := os.ReadFile(full); err == nil && bytes.Equal(cur, data) {
			keep.files[rel] = true
			continue
		}
		if st, err := os.Lstat(full); err == nil && st.Mode()&os.ModeSymlink != 0 {
			res.fail("%s: is a symlink", rel)
			continue
		}
		if err := writeAtomic(full, data, 0o644); err != nil {
			res.fail("%s: %v", rel, err)
			continue
		}
		chown(full, owner)
		keep.files[rel] = true
		res.Written++
	}
	for f := range old.files {
		if unread[f] {
			keep.files[f] = true
		}
		if keep.files[f] {
			continue
		}
		ok, err := removeFile(root, f)
		if err != nil {
			res.fail("%s: %v", f, err)
			keep.files[f] = true // still ours, try again later
		} else if ok {
			res.Removed++
		}
	}
	pruneDirs(root, keep.dirs, res)
	if len(keep.files) == 0 && len(keep.dirs) == 0 {
		if _, err := os.Lstat(filepath.Join(root, Manifest)); err != nil {
			return // nothing ever written here
		}
	}
	if err := saveManifest(root, keep, owner); err != nil {
		res.fail("%s: manifest: %v", root, err)
	}
}

// parentsPlain: no folder between root and rel (rel itself excluded) is a
// symlink, so a remove never leaves the root.
func parentsPlain(root, rel string) error {
	parts := strings.Split(rel, "/")
	cur := root
	for _, c := range parts[:len(parts)-1] {
		cur = filepath.Join(cur, c)
		st, err := os.Lstat(cur)
		if errors.Is(err, os.ErrNotExist) {
			return nil
		}
		if err != nil {
			return err
		}
		if !st.IsDir() {
			return fmt.Errorf("%s is not a plain folder", c)
		}
	}
	return nil
}

// removeFile removes one listed file. A folder or a missing file is left.
func removeFile(root, rel string) (bool, error) {
	if err := parentsPlain(root, rel); err != nil {
		return false, err
	}
	p := filepath.Join(root, rel)
	st, err := os.Lstat(p)
	if err != nil || st.IsDir() {
		return false, nil
	}
	if err := os.Remove(p); err != nil {
		return false, err
	}
	return true, nil
}

// pruneDirs removes listed folders that are empty, deepest first. A folder
// that holds a user's file stays listed.
func pruneDirs(root string, dirs map[string]bool, res *Result) {
	list := make([]string, 0, len(dirs))
	for d := range dirs {
		list = append(list, d)
	}
	sort.Slice(list, func(i, j int) bool { return len(list[i]) > len(list[j]) })
	for _, d := range list {
		if err := parentsPlain(root, d); err != nil {
			res.fail("%s: %v", d, err)
			continue
		}
		p := filepath.Join(root, d)
		st, err := os.Lstat(p)
		if err != nil {
			delete(dirs, d)
			continue
		}
		if !st.IsDir() {
			res.fail("%s: not a plain folder", d)
			continue
		}
		if os.Remove(p) == nil { // fails when not empty
			delete(dirs, d)
		}
	}
}

// Clear removes every listed file that no user saved over, then listed folders that are empty.
func Clear(cfg Config) Result {
	mu.Lock()
	defer mu.Unlock()
	var res Result
	for _, root := range uniqueRoots(cfg.Roots) {
		m, err := loadManifest(root)
		if err != nil {
			res.fail("%s: %v", root, err)
			continue
		}
		unread := m.dropSaved(root, &res)
		for f := range m.files {
			if unread[f] {
				continue
			}
			ok, err := removeFile(root, f)
			if err != nil {
				res.fail("%s: %v", f, err) // stays listed
				continue
			}
			if ok {
				res.Removed++
			}
			delete(m.files, f)
		}
		pruneDirs(root, m.dirs, &res)
		if len(m.dirs) == 0 && len(m.files) == 0 {
			_ = os.Remove(filepath.Join(root, Manifest))
			removeEmptyRoot(root)
		} else {
			if err := saveManifest(root, m, ownerOf(root)); err != nil {
				res.fail("%s: manifest: %v", root, err)
			}
		}
	}
	syncConfigs(cfg, nil, &res)
	return res
}

// removeEmptyRoot: os.Remove only, so a folder with files stays. Never a symlink.
func removeEmptyRoot(root string) {
	if st, err := os.Lstat(root); err == nil && st.IsDir() {
		_ = os.Remove(root)
	}
}
