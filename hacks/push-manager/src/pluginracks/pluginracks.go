// Package pluginracks writes one Live rack (.adg) per scanned VST3 into
// folders only it owns, so Push's browser shows them. It lists plugins with a
// helper (plugin_info.py), caches what the helper learns, and keeps a manifest
// per root: it removes only what the manifest lists. No Linux-only code
// outside the Runner's exec, so it tests on any computer.
package pluginracks

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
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
	maxMapped    = 16
	flagAuto     = 1
	flagReadOnly = 2
	flagHidden   = 16
	flagProgram  = 1 << 15
	flagBypass   = 1 << 16
	otherFolder  = "Other"
)

// Plugin is one DB row.
type Plugin struct {
	UID  string `json:"uid"`
	Name string `json:"name"`
	Path string `json:"path"`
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
}

// Result of one Sync or Clear.
type Result struct {
	Written, Removed int
	Failed           []string // plugins whose Info failed (rack written without a map)
	Err              string   // set when nothing was changed
}

var mu sync.Mutex

// MapParams: first 16 params that are automatable, not hidden, not read-only,
// not bypass, not program change. Plugin order. No padding.
func MapParams(ps []Param) []livedevice.RackParam {
	out := []livedevice.RackParam{}
	for _, p := range ps {
		if p.Flags&flagAuto == 0 || p.Flags&(flagReadOnly|flagHidden|flagProgram|flagBypass) != 0 {
			continue
		}
		out = append(out, livedevice.RackParam{ID: p.ID, Enum: p.List})
		if len(out) == maxMapped {
			break
		}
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

func hasLiveDevice(bundle string) bool {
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

// kindFromCache: kind a past good run gave this UID, else instrument.
func kindFromCache(c map[string]cacheEntry, uid string) string {
	e, ok := c[uid]
	if !ok {
		return "instrument"
	}
	for _, cl := range e.Info.Classes {
		if cl.UID == uid && (cl.Kind == "instrument" || cl.Kind == "effect") {
			return cl.Kind
		}
	}
	return "instrument"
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
	for _, p := range plugins {
		if hasLiveDevice(p.Path) {
			continue
		}
		var mtime int64
		if st, err := os.Stat(p.Path); err == nil {
			mtime = st.ModTime().UnixNano()
		}
		info, hit := Info{}, false
		if e, ok := cache[p.UID]; ok && e.MTime == mtime && mtime != 0 {
			info, hit = e.Info, true
		}
		if !hit {
			got, err := cfg.Run.Info(p.Path)
			if err != nil {
				res.Failed = append(res.Failed, p.Name)
				if e, ok := cache[p.UID]; ok {
					newCache[p.UID] = e // keep old, retry next time
				}
				wants = append(wants, want{kind: kindFromCache(cache, p.UID), dir: folderFor(tree, p.Name, ""),
					base: safeName(p.Name), uid: p.UID, name: asciiOnly(p.Name)})
				continue
			}
			info = got
		}
		newCache[p.UID] = cacheEntry{MTime: mtime, Info: info}
		for _, cl := range info.Classes {
			if cl.Kind != "instrument" && cl.Kind != "effect" {
				continue
			}
			wants = append(wants, want{kind: cl.Kind, dir: folderFor(tree, cl.Name, info.Vendor),
				base: safeName(cl.Name), uid: cl.UID, name: asciiOnly(cl.Name), params: MapParams(cl.Params)})
		}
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
func loadManifest(root string) manifest {
	m := manifest{files: map[string]bool{}, dirs: map[string]bool{}}
	data, err := os.ReadFile(filepath.Join(root, Manifest))
	if err != nil {
		return m
	}
	var list []string
	if json.Unmarshal(data, &list) != nil {
		return m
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
	return m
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

func syncRoot(root string, wants []want, res *Result) {
	old := loadManifest(root)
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
				continue // a user's file
			}
			break
		}
		taken[strings.ToLower(rel)] = true
		xml, err := livedevice.RenderRack(livedevice.Rack{UID: w.uid, Name: w.name, Effect: w.kind == "effect", Params: w.params})
		if err != nil {
			continue
		}
		data, err := livedevice.GzipRack(xml)
		if err != nil {
			continue
		}
		if err := mkdirSafe(root, w.dir, owner, keep.dirs); err != nil {
			continue
		}
		full := filepath.Join(root, rel)
		if cur, err := os.ReadFile(full); err == nil && bytes.Equal(cur, data) {
			keep.files[rel] = true
			continue
		}
		if st, err := os.Lstat(full); err == nil && st.Mode()&os.ModeSymlink != 0 {
			continue
		}
		if err := writeAtomic(full, data, 0o644); err != nil {
			continue
		}
		chown(full, owner)
		keep.files[rel] = true
		res.Written++
	}
	for f := range old.files {
		if !keep.files[f] && removeFile(root, f) {
			res.Removed++
		}
	}
	pruneDirs(root, keep.dirs)
	if len(keep.files) == 0 && len(keep.dirs) == 0 {
		if _, err := os.Lstat(filepath.Join(root, Manifest)); err != nil {
			return // nothing ever written here
		}
	}
	_ = saveManifest(root, keep, owner)
}

// removeFile removes one listed file. A folder or a missing file is left.
func removeFile(root, rel string) bool {
	p := filepath.Join(root, rel)
	st, err := os.Lstat(p)
	if err != nil || st.IsDir() {
		return false
	}
	return os.Remove(p) == nil
}

// pruneDirs removes listed folders that are empty, deepest first. A folder
// that holds a user's file stays listed.
func pruneDirs(root string, dirs map[string]bool) {
	list := make([]string, 0, len(dirs))
	for d := range dirs {
		list = append(list, d)
	}
	sort.Slice(list, func(i, j int) bool { return len(list[i]) > len(list[j]) })
	for _, d := range list {
		p := filepath.Join(root, d)
		st, err := os.Lstat(p)
		if err != nil {
			delete(dirs, d)
			continue
		}
		if !st.IsDir() {
			continue
		}
		if os.Remove(p) == nil { // fails when not empty
			delete(dirs, d)
		}
	}
}

// Clear removes every listed file, then listed folders that are empty.
func Clear(cfg Config) Result {
	mu.Lock()
	defer mu.Unlock()
	var res Result
	for _, root := range uniqueRoots(cfg.Roots) {
		m := loadManifest(root)
		for f := range m.files {
			if removeFile(root, f) {
				res.Removed++
			}
		}
		pruneDirs(root, m.dirs)
		if len(m.dirs) == 0 {
			_ = os.Remove(filepath.Join(root, Manifest))
		} else {
			m.files = map[string]bool{}
			_ = saveManifest(root, m, ownerOf(root))
		}
	}
	return res
}
