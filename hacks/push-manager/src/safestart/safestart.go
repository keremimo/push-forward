// Package safestart tells if Push Hack's screen is on, why not, and turns it
// off and on around a system update. The one that decides at each start of the
// Push app is hacks/push-display/start-guard; it and guard-watch write most of
// the files read here. Nothing here restarts anything.
package safestart

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"sync"
	"syscall"
	"time"
)

// State of the screen hook.
type State struct {
	Screen string `json:"screen"` // on | off: what the last start did
	// Reason: why the next start leaves it out, or else why it is off now.
	// "" = nothing to tell. update | crashes | version | watcher | state |
	// guard, or a word of a newer guard.
	Reason        string   `json:"reason"`
	Next          string   `json:"next"` // on | off: what the next start will do
	OS            string   `json:"os"`
	NewestPlugins []string `json:"newest_plugins"` // put in at the last Restart Live
}

const (
	update  = "update"
	crashes = "crashes"
	version = "version"
	watcher = "watcher" // guard-watch missing or broken
	guard   = "guard"   // start-guard missing
	state   = "state"   // guard could not write its answer, so no hook
)

// ErrNoGuard: an install from before the guard, or half of one.
var ErrNoGuard = errors.New("Run install.sh once from a computer.")

// The files of the guard are damaged: nothing here can repair them.
var errDamaged = errors.New("Run install.sh from a computer.")

// Guard: the push-display folder of one Push.
type Guard struct {
	dir string
	// Catalog is the push-catalog program, Limit the time for one run of it.
	// Two runs must fit in the 5 minutes that a HTTP answer may take.
	Catalog string
	Limit   time.Duration
	mu      sync.Mutex // one Prepare or ScreenOn at a time
}

// New: dir is the push-display folder.
func New(dir string) *Guard {
	return &Guard{dir: dir, Catalog: filepath.Join(filepath.Dir(dir), "push-catalog", "push-catalog"), Limit: 2 * time.Minute}
}

// ── files ──────────────────────────────────────────────────────────────────

// open gives the state folder. os.Root: no link leads out of push-display.
func (g *Guard) open() (*os.Root, error) {
	top, err := os.OpenRoot(g.dir)
	if err != nil {
		return nil, err
	}
	defer top.Close()
	return top.OpenRoot("guard")
}

// read gives a state file without the line break. there: also when it cannot
// be read. Nothing big, and no pipe to hang on.
func (g *Guard) read(name string) (text string, there bool) {
	r, err := g.open()
	if err != nil {
		return "", false
	}
	defer r.Close()
	if _, err := r.Lstat(name); err != nil {
		return "", false
	}
	if st, err := r.Stat(name); err != nil || !st.Mode().IsRegular() {
		return "", true
	}
	f, err := r.Open(name)
	if err != nil {
		return "", true
	}
	defer f.Close()
	data, _ := io.ReadAll(io.LimitReader(f, 4096))
	return strings.TrimRight(string(data), "\n"), true
}

// write: new file, then rename, on disk before it returns: the user cuts the
// power next. A link at name is replaced, not followed.
func (g *Guard) write(name, text string) error {
	r, err := g.open()
	if err != nil {
		return err
	}
	defer r.Close()
	tmp := name + ".manager" // guard and watcher have their own
	if err := r.Remove(tmp); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	f, err := r.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
	if err != nil {
		return err
	}
	_, err = f.WriteString(text + "\n")
	err = errors.Join(err, f.Chmod(0o644), f.Sync(), f.Close()) // umask
	if err == nil {
		err = r.Rename(tmp, name)
	}
	if err != nil {
		_ = r.Remove(tmp)
		return err
	}
	return syncDir(r)
}

func syncDir(r *os.Root) error {
	d, err := r.Open(".")
	if err != nil {
		return err
	}
	defer d.Close()
	return d.Sync()
}

// has: script of the guard is there and not empty.
func (g *Guard) has(script string) bool {
	st, err := os.Stat(filepath.Join(g.dir, script))
	return err == nil && st.Mode().IsRegular() && st.Size() > 0
}

func (g *Guard) hasFolder() bool {
	r, err := g.open()
	if err != nil {
		return false
	}
	r.Close()
	return true
}

// old: from before the guard. The hook is always loaded.
func (g *Guard) old() bool { return !g.has("start-guard") && !g.hasFolder() }

// ── state ──────────────────────────────────────────────────────────────────

// State reads the files. Cheap.
func (g *Guard) State() State {
	st := State{Screen: "on", Next: "on", NewestPlugins: []string{}}
	if g.old() {
		return st
	}
	st.OS, _ = g.read("os")
	if text, _ := g.read("newest-plugins"); text != "" {
		st.NewestPlugins = strings.Split(text, "\n")
	}
	last := g.last()
	next := g.next(last)
	if last != "" {
		st.Screen = "off"
	}
	if next != "" {
		st.Next = "off"
	}
	st.Reason = next
	if next == "" {
		st.Reason = last
	}
	if _, off := g.read("off"); next == crashes && !off && last == "" {
		st.Reason = "" // first minute of a third start: the watcher will tell
	}
	return st
}

// last: why the last start left the hook out, "" = it did not. The guard
// writes "on", a reason, or "off <reason>". Unknown words pass.
func (g *Guard) last() string {
	text, _ := g.read("last")
	words := strings.Fields(text)
	if len(words) > 1 && words[0] == "off" {
		words = words[1:]
	}
	switch {
	case len(words) == 0 || words[0] == "off":
		return state
	case words[0] == "on":
		return ""
	}
	return words[0]
}

// A number the shell of the guard takes. Else it counts as 0.
var number = regexp.MustCompile(`^(0|[1-9][0-9]{0,17})$`)

// next: why the next start leaves the hook out, "" = it does not. Same order
// as start-guard, step 4; a test runs both.
func (g *Guard) next(last string) string {
	if !g.has("start-guard") {
		return guard
	}
	off, there := g.read("off")
	starts, _ := g.read("starts")
	switch {
	case off == update:
		return update
	case off == crashes || number.MatchString(starts) && (len(starts) > 1 || starts >= "3"):
		return crashes
	case !g.known():
		return version
	case there:
		return crashes
	case !g.has("guard-watch"), last == watcher && !g.parses("guard-watch"):
		return watcher
	}
	switch last {
	case "", update, crashes, version, watcher, state:
		return ""
	}
	return last // we do not know what ends it
}

func (g *Guard) known() bool {
	osv, there := g.read("os")
	if !there {
		return true // guard did not run yet: nothing to say
	}
	if osv == "" {
		return false
	}
	if allowed, _ := g.read("allowed-os"); allowed == osv {
		return true
	}
	list, _ := os.ReadFile(filepath.Join(g.dir, "known-os"))
	return slices.Contains(strings.Split(string(list), "\n"), osv)
}

func (g *Guard) parses(script string) bool {
	return g.sh(nil, "-n", filepath.Join(g.dir, script)) == nil
}

// sh runs a short script, 3 s at most.
func (g *Guard) sh(env []string, args ...string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "sh", args...)
	cmd.Env = append(os.Environ(), env...)
	return cmd.Run()
}

// Updating: the user prepared a system update.
func (g *Guard) Updating() bool {
	off, _ := g.read("off")
	return off == update
}

// ── changes ────────────────────────────────────────────────────────────────

// Prepare makes the Push ready for a system update: hacks off, and no hook
// from the next start. Reason last: after a power cut in the middle, the
// screen is there and the user presses again.
func (g *Guard) Prepare() error {
	g.mu.Lock()
	defer g.mu.Unlock()
	// no folder: the guard never ran, so nobody would read "off"
	if !g.has("start-guard") || !g.hasFolder() {
		return ErrNoGuard
	}
	err := g.catalog("-suspend")
	if err != nil {
		err = fmt.Errorf("Not every hack could be turned off, so your Push is not ready for an update: %w", err)
	} else {
		syscall.Sync() // start links of the hacks, in /etc
		if err = g.write("off", update); err == nil {
			return nil
		}
		err = fmt.Errorf("Your Push is not ready for an update: %w", err)
	}
	if back := g.catalog("-resume"); back != nil {
		err = fmt.Errorf("%w. Not every hack could be turned on again: %w", err, back)
	}
	return err
}

// ScreenOn takes back what keeps the hook out, from the next start. "off" goes
// last: until then the user can press again.
func (g *Guard) ScreenOn() error {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.old() {
		return ErrNoGuard
	}
	st := g.State()
	if st.Reason == version && st.OS == "" {
		return errors.New("The version of AbletonOS cannot be read, so the screen stays off.")
	}
	var hacks error
	if g.Updating() { // only Prepare turns hacks off
		hacks = g.catalog("-resume")
		syscall.Sync()
	}
	if err := g.write("starts", "0"); err != nil {
		return err
	}
	if st.Reason == version {
		if err := g.write("allowed-os", st.OS); err != nil {
			return err
		}
	}
	if err := g.remove("off"); err != nil {
		return err
	}
	if hacks != nil {
		return fmt.Errorf("Push Hack's screen comes back at the next start, but not every hack could be turned on: %w", hacks)
	}
	switch g.next(g.last()) {
	case "", update, crashes, version: // a new question, State has it
		return nil
	}
	return errDamaged
}

func (g *Guard) remove(name string) error {
	r, err := g.open()
	if err != nil {
		return err
	}
	defer r.Close()
	if err := r.Remove(name); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return syncDir(r)
}

// Planned notes that we restart the Push app ourselves, so that it does not
// count as a failed start. The script knows the format. Old install: nothing.
// An error is no reason not to restart.
func (g *Guard) Planned() error {
	if !g.has("start-guard") {
		return nil
	}
	return g.sh([]string{"GUARD_DIR=" + g.dir}, filepath.Join(g.dir, "start-guard"), "planned")
}

// SetNewest keeps the names of the plugins that a Live restart put in: when
// Live then crashes, they are the first to look at. Old install: nothing.
func (g *Guard) SetNewest(names []string) error {
	if !g.hasFolder() {
		return nil
	}
	var lines []string
	for _, n := range names {
		lines = append(lines, strings.Join(strings.Fields(n), " "))
	}
	return g.write("newest-plugins", strings.Join(lines, "\n"))
}

// ── push-catalog ───────────────────────────────────────────────────────────

// catalog runs push-catalog with -suspend or -resume. Error: its lines about
// the hacks that gave trouble.
func (g *Guard) catalog(flag string) error {
	var out bytes.Buffer
	cmd := exec.Command(g.Catalog, flag)
	cmd.Stdout, cmd.Stderr = &out, &out
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.WaitDelay = 2 * time.Second // a hack may keep our pipe open
	if err := cmd.Start(); err != nil {
		return err
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	select {
	case err := <-done:
		if err == nil || errors.Is(err, exec.ErrWaitDelay) {
			return nil
		}
		if lines := trouble(out.String()); lines != "" {
			return errors.New(lines)
		}
		return err
	case <-time.After(g.Limit):
	}
	// All of it goes, or it stops hacks while we turn them on. Not for
	// -resume: hacks it started are in its group.
	if flag == "-suspend" {
		_ = syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL)
		<-done
	}
	return fmt.Errorf("push-catalog %s took too long", flag)
}

// Lines of a run that went well, or that tell nothing.
var quiet = regexp.MustCompile(`: (on|off)$|^(start|stop|restart|starting|stopping|restarting) |(suspend|resume): exit status`)

// trouble: what the user must know, on one line.
func trouble(out string) string {
	var lines []string
	for _, l := range strings.Split(out, "\n") {
		l = strings.TrimSpace(strings.TrimPrefix(strings.TrimPrefix(l, ">> "), "error: "))
		if l != "" && !quiet.MatchString(l) {
			lines = append(lines, l)
		}
	}
	return strings.Join(lines, "; ")
}
