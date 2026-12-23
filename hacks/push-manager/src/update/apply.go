package update

// apply.go -- download a release, check it, and put it in place.
//
// Steps: signed manifest, then tarball, then hash and extract, then a trial run of
// each new binary and sh -n for the start check, then an atomic swap that
// keeps the old file as <file>.prev.
// Nothing here restarts anything: the swap ends by starting a detached helper
// (finish.go) that restarts the services and rolls back if they do not come up.
//
// Every file in the tarball must be named in the manifest, and its SHA-256
// must match. The manifest must be signed by us (sign.go).
// Plan: plans/2026-10-20-push-hack-self-update.md.

import (
	"archive/tar"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"time"

	"push-manager/semver"
)

const (
	defaultMaxTarball = 64 << 20
	manifestAsset     = "manifest.json"
)

// Refusals the user should read. Anything else is a failure.
var (
	ErrNeedsInstaller = errors.New("This version needs the installer on a computer")
	ErrNoLayout       = errors.New("This version does not say which layout it needs, so it was not installed. Nothing was changed.")
	ErrHookMismatch   = errors.New("this release needs a new display hook: restart Push first, then update")
	ErrBusy           = errors.New("an update is already running")
)

// Manifest is manifest.json from the release.
type Manifest struct {
	Version     string         `json:"version"`
	ShmProtocol uint32         `json:"shm_protocol"`
	Layout      int            `json:"layout"` // number the service scripts must have at least (layout.go)
	Files       []ManifestFile `json:"files"`
	Tarball     struct {
		Name   string `json:"name"`
		SHA256 string `json:"sha256"`
		Size   int64  `json:"size"`
	} `json:"tarball"`
}

// ManifestFile is one file inside the tarball.
type ManifestFile struct {
	Path   string `json:"path"` // e.g. "push-manager/push-manager"
	SHA256 string `json:"sha256"`
	Size   int64  `json:"size"`
}

// swapOrder: all files an update can write, in the order they go in. The way
// back is the other way round.
//
// Push app can start in the middle. start-guard reads known-os, runs
// guard-watch, then hook gets loaded. So reader goes in after what it reads:
//   - hook before known-os: new list never vouches for old hook.
//   - guard-watch before start-guard: new guard never runs old watcher. Old
//     guard with new watcher can happen, so a new guard-watch must work with
//     the start-guard of the release before. If it does not: no healthy start,
//     and the guard's own count leaves the hook out.
//
// push-manager last: it runs after a power cut = all others are in (Recover).
var swapOrder = []string{
	"push-catalog/push-catalog",
	"push-display/push_hook.so",
	"push-display/known-os",
	"push-display/guard-watch",
	"push-display/start-guard",
	managerFile,
}

const managerFile = "push-manager/push-manager"

// startCheck: files of the start check, with mode. Release has all or none
// (releases before the start check).
var startCheck = map[string]os.FileMode{
	"push-display/known-os":    0o644,
	"push-display/guard-watch": 0o755,
	"push-display/start-guard": 0o755,
}

// Targets: where each file goes. hacks is /data/push-hack/hacks.
func Targets(hacks string) map[string]string {
	t := map[string]string{}
	for _, p := range swapOrder {
		t[p] = filepath.Join(hacks, filepath.FromSlash(p))
	}
	return t
}

// ApplyConfig sets up an Applier.
type ApplyConfig struct {
	Dir     string            // update dir, e.g. /data/push-hack/update
	Targets map[string]string // manifest path -> installed path
	// Dirs maps a manifest directory to an installed directory, e.g.
	// "remote-script/PushHack" -> Live's User Library. Its files are checked
	// like any other, then the whole directory is swapped at once, so a
	// removed file does not linger. The old one is kept in Dir/remote-script.prev.
	Dirs            map[string]string
	ExecFiles       map[string]bool // manifest paths that must be executable
	AllowedPrefixes []string        // a download URL must start with one of these
	Installed       string
	// Vet returns the manifest of a release if its signature is good: Checker.Vet.
	// Nil: every release is refused.
	Vet func(ctx context.Context, rel Release) (Manifest, error)
	// Layout is the number of the installed service scripts. Nil: 0, so every
	// release needs the installer.
	Layout     func() int
	Client     *http.Client
	MaxTarball int64

	// Hooks, so tests need no device. Nil means the real thing.
	RunVersion func(binary string) (string, error)
	LoadedShm  func() (uint32, bool) // the display hook loaded in Push3, if any
	FreeBytes  func(dir string) (uint64, error)
	// StartHelper runs "<binary> -finish-update" in its own session. The
	// channel gets the helper's exit if it ends while this process still runs.
	StartHelper func(binary string) (<-chan error, error)
	Logf        func(format string, args ...any)
}

// ApplyState is what the screen and the page show.
type ApplyState struct {
	Phase   string `json:"phase"` // "", downloading, verifying, installing, restarting, failed
	Version string `json:"version"`
	Error   string `json:"error"`
}

// Applier runs one update at a time.
type Applier struct {
	cfg ApplyConfig
	mu  sync.Mutex
	st  ApplyState
}

// NewApplier fills in defaults.
func NewApplier(cfg ApplyConfig) *Applier {
	if cfg.MaxTarball == 0 {
		cfg.MaxTarball = defaultMaxTarball
	}
	if cfg.Client == nil {
		cfg.Client = &http.Client{Timeout: 5 * time.Minute}
	}
	if cfg.Logf == nil {
		cfg.Logf = func(string, ...any) {}
	}
	if cfg.RunVersion == nil {
		cfg.RunVersion = runVersion
	}
	if cfg.FreeBytes == nil {
		cfg.FreeBytes = freeBytes
	}
	return &Applier{cfg: cfg}
}

// State returns a snapshot.
func (a *Applier) State() ApplyState {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.st
}

// Busy: an update runs, from its download to our restart.
func (a *Applier) Busy() bool {
	p := a.State().Phase
	return p != "" && p != "failed"
}

func (a *Applier) set(phase, version, errMsg string) {
	a.mu.Lock()
	a.st = ApplyState{Phase: phase, Version: version, Error: errMsg}
	a.mu.Unlock()
}

// Start runs the update for rel in the background. It returns ErrBusy while
// another one runs. Progress shows in State; a failure ends in phase "failed".
func (a *Applier) Start(rel Release) error {
	a.mu.Lock()
	if p := a.st.Phase; p != "" && p != "failed" {
		a.mu.Unlock()
		return ErrBusy
	}
	a.st = ApplyState{Phase: "downloading", Version: rel.Version}
	a.mu.Unlock()
	go func() {
		if err := a.Run(rel); err != nil {
			a.cfg.Logf("update to %s failed: %v", rel.Version, err)
			a.set("failed", rel.Version, err.Error())
		}
	}()
	return nil
}

// Run does the whole update and returns when the helper is started.
func (a *Applier) Run(rel Release) error {
	c := a.cfg
	cur, err := semver.Parse(c.Installed)
	if err != nil {
		return fmt.Errorf("this is a dev build (%q): it does not update itself", c.Installed)
	}
	tgt, err := semver.Parse(rel.Version)
	if err != nil || tgt.Compare(cur) <= 0 {
		return fmt.Errorf("%s is not newer than %s", rel.Version, c.Installed)
	}

	stage := filepath.Join(c.Dir, stagingDir)
	defer os.RemoveAll(stage) // the files are moved out or not wanted; the tarball is 6 MB
	if err := os.RemoveAll(stage); err != nil {
		return err
	}
	if err := os.MkdirAll(stage, 0o755); err != nil {
		return err
	}

	// 1. The manifest says what the release holds and whether it may apply. The
	// checker saw it before the bar did, but the answer can be another one now.
	a.set("downloading", rel.Version, "")
	if c.Vet == nil {
		return ErrNotSigned
	}
	m, err := c.Vet(context.Background(), rel)
	if err != nil {
		return err
	}
	if err := fits(m, layoutNow(c.Layout), c.Targets, c.Dirs); err != nil {
		return err
	}
	if c.LoadedShm != nil {
		if have, ok := c.LoadedShm(); ok && have != m.ShmProtocol {
			return ErrHookMismatch
		}
	}
	if m.Tarball.Size <= 0 || m.Tarball.Size > c.MaxTarball {
		return fmt.Errorf("tarball size %d is not acceptable", m.Tarball.Size)
	}
	if free, err := c.FreeBytes(c.Dir); err == nil && free < uint64(m.Tarball.Size)*3 {
		return fmt.Errorf("not enough free space (%d MB)", free>>20)
	}

	// 2. The tarball, checked against the manifest while it downloads.
	tURL, ok := findAsset(rel, m.Tarball.Name)
	if !ok {
		return fmt.Errorf("release has no %s", m.Tarball.Name)
	}
	tarPath := filepath.Join(stage, "release.tar.gz")
	if err := a.download(tURL, tarPath, m.Tarball.SHA256, m.Tarball.Size); err != nil {
		return fmt.Errorf("tarball: %v", err)
	}

	// 3. Extract, hash every file, and run each new binary once.
	a.set("verifying", rel.Version, "")
	files := filepath.Join(stage, "files")
	if err := extract(tarPath, files, m); err != nil {
		return fmt.Errorf("tarball: %v", err)
	}
	for p := range c.ExecFiles {
		got, err := c.RunVersion(filepath.Join(files, filepath.FromSlash(p)))
		if err != nil {
			return fmt.Errorf("%s does not run here: %v", p, err)
		}
		if gv, err := semver.Parse(got); err != nil || gv.Compare(tgt) != 0 {
			return fmt.Errorf("%s reports version %q, not %s", p, got, rel.Version)
		}
	}
	for f := range startCheck {
		if err := checkShell(filepath.Join(files, filepath.FromSlash(f)), f); err != nil {
			return err
		}
	}

	// 4. Swap in the files that differ.
	a.set("installing", rel.Version, "")
	p := Pending{Target: rel.Version, From: c.Installed, StartedAt: time.Now()}
	if err := a.install(&p, m, files); err != nil {
		return a.undo(p, err)
	}
	if len(p.Swapped) == 0 && len(p.Dirs) == 0 {
		return fmt.Errorf("every file is already the one in %s: nothing to install", rel.Version)
	}

	// 5. Hand over. The helper restarts the services and undoes the swap if
	// they do not come up.
	a.set("restarting", rel.Version, "")
	if c.StartHelper == nil {
		return a.undo(p, errors.New("no helper to start"))
	}
	// The helper is the OLD push-manager, kept as .prev: it is known to work,
	// and it is the code that knows how to put the old files back. The new
	// binary only passed "-version", which proves little.
	helper := c.Targets[managerFile]
	if p.ManagerChanged {
		helper += ".prev"
	}
	done, err := c.StartHelper(helper)
	if err != nil {
		return a.undo(p, fmt.Errorf("helper: %v", err))
	}
	go a.watchHelper(done, p, rel.Version)
	return nil
}

// watchHelper runs while this process is alive. A helper that ends now did not
// restart us: it failed, or had nothing to restart. Say which, and undo the
// swap if the helper died before it could.
func (a *Applier) watchHelper(done <-chan error, p Pending, version string) {
	err := <-done
	if r, ok := LoadResult(a.cfg.Dir); ok { // the helper finished its job and wrote the outcome
		if r.OK {
			a.set("", version, "")
		} else {
			a.set("failed", version, r.Error)
		}
		return
	}
	var back error
	if _, perr := LoadPending(a.cfg.Dir); !errors.Is(perr, os.ErrNotExist) { // it died before cleaning up
		back = a.rollback(p)
	}
	msg := "the update helper stopped before it finished"
	if err != nil {
		msg += ": " + err.Error()
	}
	if back != nil {
		msg += notBack(back)
	} else {
		msg += ". The old version was put back."
	}
	a.cfg.Logf("update to %s: %s", version, msg)
	a.set("failed", version, msg)
}

// checkShell: does sh read this script? known-os is no script, and a release
// can come without the start check.
func checkShell(file, name string) error {
	if startCheck[name]&0o111 == 0 {
		return nil
	}
	if _, err := os.Stat(file); errors.Is(err, os.ErrNotExist) {
		return nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	out, err := exec.CommandContext(ctx, "/bin/sh", "-n", file).CombinedOutput()
	if err != nil {
		msg, _, _ := strings.Cut(strings.TrimSpace(strings.ReplaceAll(string(out), file, name)), "\n")
		return fmt.Errorf("%s is broken in this release, nothing was changed (sh -n: %v: %s)", name, err, msg)
	}
	return nil
}

// fits: can this build install the release on this Push? Signature is checked
// already. have: InstalledLayout. Layout first: a new one can come with files that
// we do not know, and then install.sh is the answer.
func fits(m Manifest, have int, targets, dirs map[string]string) error {
	if m.Layout < 1 {
		return ErrNoLayout
	}
	if have < m.Layout {
		return ErrNeedsInstaller
	}
	return checkManifestFiles(m, targets, dirs)
}

// checkManifestFiles: every file must map to an install path, and the ones we
// run must be listed. A file we do not know is a release we do not trust.
func checkManifestFiles(m Manifest, targets, dirs map[string]string) error {
	seen := map[string]bool{}
	inDir := map[string]int{}
	for _, f := range m.Files {
		if f.Size == 0 { // sh -n says yes to an empty script
			return fmt.Errorf("%q is empty in this release", f.Path)
		}
		if len(f.SHA256) != 64 || f.Size < 0 || seen[f.Path] {
			return fmt.Errorf("manifest entry for %q is bad", f.Path)
		}
		seen[f.Path] = true
		if prefix, ok := dirOf(f.Path, dirs); ok {
			inDir[prefix]++
			continue
		}
		if _, ok := targets[f.Path]; !ok {
			return fmt.Errorf("manifest lists %q, which this version does not know", f.Path)
		}
	}
	guard := false
	for p := range startCheck {
		guard = guard || seen[p]
	}
	for p := range targets {
		if _, ok := startCheck[p]; ok && !guard {
			continue
		}
		if !seen[p] {
			return fmt.Errorf("manifest has no entry for %q", p)
		}
	}
	// A release may carry a managed directory or not (0.1.16 does not). One
	// that carries it must be a whole script: Live needs __init__.py.
	for prefix, n := range inDir {
		if n > 0 && !seen[prefix+"/__init__.py"] {
			return fmt.Errorf("manifest has no %s/__init__.py", prefix)
		}
	}
	return nil
}

// dirOf says which managed directory a manifest path belongs to.
func dirOf(p string, dirs map[string]string) (string, bool) {
	for prefix := range dirs {
		if strings.HasPrefix(p, prefix+"/") {
			return prefix, true
		}
	}
	return "", false
}

func findAsset(rel Release, name string) (string, bool) {
	for _, a := range rel.Assets {
		if a.Name == name {
			return a.URL, true
		}
	}
	return "", false
}

func allowed(prefixes []string, url string) bool {
	for _, p := range prefixes {
		if strings.HasPrefix(url, p) {
			return true
		}
	}
	return false
}

func notAllowed(url string) error { return fmt.Errorf("%s is not an allowed download address", url) }

func (a *Applier) download(url, dst, wantSHA string, wantSize int64) error {
	if !allowed(a.cfg.AllowedPrefixes, url) {
		return notAllowed(url)
	}
	resp, err := a.cfg.Client.Get(url)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return fmt.Errorf("answered %s", resp.Status)
	}
	f, err := os.Create(dst)
	if err != nil {
		return err
	}
	defer f.Close()
	h := sha256.New()
	n, err := io.Copy(io.MultiWriter(f, h), io.LimitReader(resp.Body, wantSize+1))
	if err != nil {
		return err
	}
	if n != wantSize {
		return fmt.Errorf("got %d bytes, the manifest says %d", n, wantSize)
	}
	if hex.EncodeToString(h.Sum(nil)) != strings.ToLower(wantSHA) {
		return errors.New("SHA-256 does not match the manifest")
	}
	return nil
}

// extract unpacks the tarball into dst. Only regular files named in the
// manifest are written, each checked against its hash. The top directory
// (push-hack-<version>/) is dropped.
func extract(tarPath, dst string, m Manifest) error {
	want := map[string]ManifestFile{}
	for _, f := range m.Files {
		want[f.Path] = f
	}
	f, err := os.Open(tarPath)
	if err != nil {
		return err
	}
	defer f.Close()
	gz, err := gzip.NewReader(f)
	if err != nil {
		return err
	}
	tr := tar.NewReader(gz)
	got := map[string]bool{}
	for {
		h, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return err
		}
		if h.Typeflag == tar.TypeDir {
			continue
		}
		if h.Typeflag != tar.TypeReg {
			return fmt.Errorf("%q is not a plain file", h.Name)
		}
		name := path.Clean(h.Name)
		i := strings.IndexByte(name, '/')
		if i < 0 || strings.HasPrefix(name, "/") || strings.Contains(name, "..") {
			return fmt.Errorf("bad name %q", h.Name)
		}
		rel := name[i+1:]
		if rel == "manifest.json" {
			continue // the loose copy is the one we read
		}
		mf, ok := want[rel]
		if !ok {
			return fmt.Errorf("%q is not in the manifest", rel)
		}
		if h.Size != mf.Size {
			return fmt.Errorf("%q has size %d, the manifest says %d", rel, h.Size, mf.Size)
		}
		out := filepath.Join(dst, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(out), 0o755); err != nil {
			return err
		}
		of, err := os.OpenFile(out, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o755)
		if err != nil {
			return err
		}
		hh := sha256.New()
		_, err = io.Copy(io.MultiWriter(of, hh), io.LimitReader(tr, mf.Size))
		if serr := of.Sync(); err == nil { // power cut after the swap: no empty file
			err = serr
		}
		if cerr := of.Close(); err == nil {
			err = cerr
		}
		if err != nil {
			return err
		}
		if hex.EncodeToString(hh.Sum(nil)) != strings.ToLower(mf.SHA256) {
			return fmt.Errorf("%q: SHA-256 does not match the manifest", rel)
		}
		got[rel] = true
	}
	for p := range want {
		if !got[p] {
			return fmt.Errorf("%q is missing from the tarball", p)
		}
	}
	return nil
}

// Swapped is one file put in place.
type Swapped struct {
	Dest    string `json:"dest"`
	HadPrev bool   `json:"had_prev"` // Dest.prev holds the old file
}

// Pending is what the helper reads. It is the record of a swap in progress.
type Pending struct {
	Target         string    `json:"target"`
	From           string    `json:"from"`
	StartedAt      time.Time `json:"started_at"`
	HelperPID      int       `json:"helper_pid"`
	ManagerChanged bool      `json:"manager_changed"`
	CatalogChanged bool      `json:"catalog_changed"`
	HookChanged    bool      `json:"hook_changed"`
	ScriptChanged  bool      `json:"script_changed"` // Live loads it at its next start
	Swapped        []Swapped `json:"swapped"`
	Dirs           []DirSwap `json:"dirs"`
}

// DirSwap is one directory put in place. Prev holds the old one, if any.
type DirSwap struct {
	Dest    string `json:"dest"`
	Prev    string `json:"prev"`
	HadPrev bool   `json:"had_prev"`
}

// install swaps what differs. Error or power cut in the middle: p, and
// pending.json, name all that can be changed. Caller rolls back.
func (a *Applier) install(p *Pending, m Manifest, files string) error {
	for prefix, dest := range a.cfg.Dirs {
		if !hasDirFiles(m, prefix) {
			continue // this release does not carry it: leave the installed one alone
		}
		if err := a.installDir(p, prefix, dest, files, m); err != nil {
			return err
		}
	}
	entries := map[string]ManifestFile{}
	for _, mf := range m.Files {
		entries[mf.Path] = mf
	}
	for _, name := range swapOrder { // ours, not the manifest's
		mf, ok := entries[name]
		if !ok {
			continue
		}
		if err := a.installFile(p, mf, files); err != nil {
			return err
		}
	}
	return nil
}

// record writes p before the step it tells about, so Recover knows of it.
func (a *Applier) record(p *Pending) error { return savePending(a.cfg.Dir, *p) }

// cutPoint is called where the power can go. var: tests
var cutPoint = func(what string) {}

// installFile puts one file in place. The new file is renamed to <dest>.new
// first, the old one is hard-linked to <dest>.prev, and a rename then puts the
// new one over <dest>. At no moment is <dest> missing, and a running
// guard-watch keeps its old file.
func (a *Applier) installFile(p *Pending, mf ManifestFile, files string) error {
	dest := a.cfg.Targets[mf.Path]
	if _, err := os.Stat(filepath.Dir(dest)); err != nil {
		return nil // folder is gone, but its service script is there: without it fits says no
	}
	if cur, err := fileSHA(dest); err == nil && cur == strings.ToLower(mf.SHA256) {
		return nil // already the same file
	}
	mode, uid, gid, hadOld := os.FileMode(0o755), -1, -1, false
	if st, err := os.Stat(dest); err == nil {
		hadOld = true
		mode = st.Mode().Perm()
		if sys, ok := st.Sys().(*syscall.Stat_t); ok {
			uid, gid = int(sys.Uid), int(sys.Gid)
		}
	}
	if a.cfg.ExecFiles[mf.Path] {
		mode |= 0o111
	}
	if fixed, ok := startCheck[mf.Path]; ok {
		mode = fixed
	}
	tmp, prev := dest+".new", dest+".prev"
	_ = os.Remove(tmp)
	defer os.Remove(tmp) // gone already if all went well
	if err := os.Rename(filepath.Join(files, filepath.FromSlash(mf.Path)), tmp); err != nil {
		return fmt.Errorf("move %s: %v (staging must be on the same disk as the install)", mf.Path, err)
	}
	if uid >= 0 {
		_ = os.Chown(tmp, uid, gid) // best effort: only root can
	}
	if err := os.Chmod(tmp, mode); err != nil {
		return err
	}
	if hadOld {
		_ = os.Remove(prev)
		if err := os.Link(dest, prev); err != nil {
			return fmt.Errorf("keep old %s: %v", mf.Path, err)
		}
	}
	cutPoint("before the record of " + mf.Path)
	p.Swapped = append(p.Swapped, Swapped{Dest: dest, HadPrev: hadOld})
	switch mf.Path {
	case managerFile:
		p.ManagerChanged = true
	case "push-catalog/push-catalog":
		p.CatalogChanged = true
	case "push-display/push_hook.so":
		p.HookChanged = true
	}
	if err := a.record(p); err != nil {
		return err
	}
	cutPoint("before the swap of " + mf.Path)
	if err := os.Rename(tmp, dest); err != nil {
		return fmt.Errorf("replace %s: %v", mf.Path, err)
	}
	cutPoint("after the swap of " + mf.Path)
	return nil
}

// installDir puts the staged directory at dest. The old one goes to
// Dir/remote-script.prev, not next to dest: Live lists every folder with an
// __init__.py in Remote Scripts, so a backup there would show in its menu.
// It does nothing when the User Library is not on this Push, or the installed
// copy is already the same.
func (a *Applier) installDir(p *Pending, prefix, dest, files string, m Manifest) error {
	parent := filepath.Dir(dest)
	if _, err := os.Stat(parent); err != nil {
		if _, err := os.Stat(filepath.Dir(parent)); err != nil {
			return nil // no User Library here: not ours to create
		}
		if err := os.MkdirAll(parent, 0o755); err != nil {
			return err
		}
	}
	want := map[string]string{} // path relative to the directory -> sha256
	for _, f := range m.Files {
		if strings.HasPrefix(f.Path, prefix+"/") {
			want[strings.TrimPrefix(f.Path, prefix+"/")] = strings.ToLower(f.SHA256)
		}
	}
	if dirMatches(dest, want) {
		return nil
	}
	src := filepath.Join(files, filepath.FromSlash(prefix))
	uid, gid := -1, -1
	if st, err := os.Stat(parent); err == nil {
		if sys, ok := st.Sys().(*syscall.Stat_t); ok {
			uid, gid = int(sys.Uid), int(sys.Gid)
		}
	}
	err := filepath.Walk(src, func(f string, info os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		mode := os.FileMode(0o644)
		if info.IsDir() {
			mode = 0o755
		}
		if err := os.Chmod(f, mode); err != nil {
			return err
		}
		if uid >= 0 {
			_ = os.Chown(f, uid, gid) // best effort: only root can
		}
		return nil
	})
	if err != nil {
		return err
	}
	d := DirSwap{Dest: dest, Prev: filepath.Join(a.cfg.Dir, "remote-script.prev")}
	// Older copy goes before the record: a Prev that is there is from this swap.
	if err := os.RemoveAll(d.Prev); err != nil {
		return err
	}
	if _, err := os.Stat(dest); err == nil {
		d.HadPrev = true
	}
	cutPoint("before the record of " + prefix)
	p.Dirs = append(p.Dirs, d)
	p.ScriptChanged = true
	if err := a.record(p); err != nil {
		return err
	}
	cutPoint("before the swap of " + prefix)
	if d.HadPrev {
		if err := os.Rename(dest, d.Prev); err != nil {
			return fmt.Errorf("keep old %s: %v (staging must be on the same disk as the install)", prefix, err)
		}
		cutPoint("in the swap of " + prefix)
	}
	if err := os.Rename(src, dest); err != nil {
		return fmt.Errorf("replace %s: %v", prefix, err)
	}
	cutPoint("after the swap of " + prefix)
	return nil
}

func hasDirFiles(m Manifest, prefix string) bool {
	for _, f := range m.Files {
		if strings.HasPrefix(f.Path, prefix+"/") {
			return true
		}
	}
	return false
}

// dirMatches: dir holds exactly these files with these hashes.
func dirMatches(dir string, want map[string]string) bool {
	n := 0
	ok := true
	err := filepath.Walk(dir, func(p string, info os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		if info.IsDir() {
			return nil
		}
		rel, _ := filepath.Rel(dir, p)
		sum, found := want[filepath.ToSlash(rel)]
		if !found {
			ok = false
			return nil
		}
		if got, err := fileSHA(p); err != nil || got != sum {
			ok = false
		}
		n++
		return nil
	})
	return err == nil && ok && n == len(want)
}

// rollback puts the old files back and ends the record. Used before the helper
// starts, or when it died. The helper has its own copy (finish.go). Error: the
// record stays, and the next start of push-manager goes on from it.
func (a *Applier) rollback(p Pending) error {
	if err := restoreFiles(p, a.cfg.Logf); err != nil {
		return err
	}
	_ = os.Remove(filepath.Join(a.cfg.Dir, pendingFile))
	return nil
}

// undo: rollback after err. The answer has both errors.
func (a *Applier) undo(p Pending, err error) error {
	if back := a.rollback(p); back != nil {
		return fmt.Errorf("%w%s", err, notBack(back))
	}
	return err
}

func notBack(err error) string {
	return fmt.Sprintf(". Not every old file could be put back: %v", err)
}

// restoreFiles: last file in is first out, so push-manager goes back first. Cut
// before it: new one runs, all is new. Cut after it: old one runs, and Recover
// does the rest. So running == Target or From is always true.
// Error is like a cut: stop there, all behind it stays.
//
// The record can name a swap that did not happen, and a cut-off way back is
// done again: no .prev = the old one is in place.
func restoreFiles(p Pending, logf func(string, ...any)) error {
	fail := func(dest string, err error) error {
		logf("rollback %s: %v", dest, err)
		return err // names the file
	}
	for i := len(p.Swapped) - 1; i >= 0; i-- {
		s := p.Swapped[i]
		cutPoint("before the way back of " + s.Dest)
		var err error
		if s.HadPrev {
			err = os.Rename(s.Dest+".prev", s.Dest)
		} else {
			err = os.Remove(s.Dest) // was not there before
		}
		if err != nil && !errors.Is(err, os.ErrNotExist) {
			return fail(s.Dest, err)
		}
		cutPoint("after the way back of " + s.Dest)
	}
	for _, d := range p.Dirs {
		if _, err := os.Stat(d.Prev); d.HadPrev && errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err := os.RemoveAll(d.Dest); err != nil {
			return fail(d.Dest, err)
		}
		cutPoint("in the way back of " + d.Dest)
		if d.HadPrev {
			if err := os.Rename(d.Prev, d.Dest); err != nil {
				return fail(d.Dest, err)
			}
		}
		cutPoint("after the way back of " + d.Dest)
	}
	return nil
}

func fileSHA(p string) (string, error) {
	f, err := os.Open(p)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

const (
	pendingFile = "pending.json"
	stagingDir  = "staging"
)

// syncDir makes a rename in dir last. var: tests
var syncDir = func(dir string) error {
	d, err := os.Open(dir)
	if err != nil {
		return err
	}
	defer d.Close()
	return d.Sync()
}

func savePending(dir string, p Pending) error {
	b, err := json.MarshalIndent(p, "", "  ")
	if err != nil {
		return err
	}
	if err := writeSynced(filepath.Join(dir, pendingFile), b); err != nil { // on disk before the swap it tells about
		return err
	}
	return syncDir(dir) // the name too
}

// writeSynced: after a power cut, file has all of b or all of the old text.
func writeSynced(file string, b []byte) error {
	tmp := file + ".tmp"
	f, err := os.Create(tmp)
	if err != nil {
		return err
	}
	_, err = f.Write(b)
	if serr := f.Sync(); err == nil {
		err = serr
	}
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	if err != nil {
		return err
	}
	return os.Rename(tmp, file)
}

// LoadPending reads the swap record, if one exists.
func LoadPending(dir string) (Pending, error) {
	var p Pending
	b, err := os.ReadFile(filepath.Join(dir, pendingFile))
	if err != nil {
		return p, err
	}
	return p, json.Unmarshal(b, &p)
}
