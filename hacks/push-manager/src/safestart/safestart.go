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
	"sync/atomic"
	"syscall"
	"time"
)

// State of the screen hook.
type State struct {
	Screen string `json:"screen"` // on | off: what the Push app has now
	// Reason: why the next start leaves it out, or else why it is off now.
	// "" = nothing to tell. update | crashes | version | watcher | state |
	// guard | suspended, or a word of a newer guard.
	Reason        string   `json:"reason"`
	Next          string   `json:"next"` // on | off: what the next start will do
	OS            string   `json:"os"`
	NewestPlugins []string `json:"newest_plugins"` // put in at the last Restart Live
	HacksOff      bool     `json:"hacks_off"`      // note "suspended": some or all hacks can be off
	Quiet         bool     `json:"quiet"`          // Push Manager runs its web page only
	// Prepared: may the user start the system update? "" = not prepared. Only
	// "ready" is a yes: restart | starting | unchecked | ready.
	Prepared string `json:"prepared"`
}

const (
	update  = "update"
	crashes = "crashes"
	version = "version"
	watcher = "watcher" // guard-watch missing or broken
	guard   = "guard"   // start-guard missing
	// Prepare or the way back did not end: hacks may be off. Also the name of
	// the note that says so. There while prepared too.
	suspended = "suspended"
	state     = "state" // guard could not write its answer, so no hook
)

// State.Prepared. Pages have the texts.
const (
	Restart   = "restart"   // power cycle has not come yet
	Starting  = "starting"  // it came, no Push3 yet. The next one can still have the hook
	Unchecked = "unchecked" // Push3 cannot be read
	Ready     = "ready"
)

// ErrNoGuard: an install from before the guard, or half of one.
var ErrNoGuard = errors.New("Run install.sh once from a computer.")

// ErrNoTimeout is an ErrNoGuard too, but install.sh cannot help: it leaves the
// line out on such a Push. The Push app that runs can still have an old hook.
var ErrNoTimeout error = noTimeout{}

type noTimeout struct{}

func (noTimeout) Error() string {
	return "Your Push has no 'timeout' program, so Push Hack's screen cannot be used here. Before an AbletonOS update, run uninstall.sh from a computer."
}
func (noTimeout) Unwrap() error { return ErrNoGuard }

func (g *Guard) noGuard() error {
	if !g.HasTimeout() {
		return ErrNoTimeout
	}
	return ErrNoGuard
}

// The files of the guard are damaged: nothing here can repair them.
var errDamaged = errors.New("Run install.sh from a computer.")

// Busy: not now, try again. Nothing was changed by push-catalog.
type Busy string

func (b Busy) Error() string { return string(b) }

const (
	resuming = Busy("The hacks are still being turned on. Try again in a moment.")
	locked   = Busy("Something else is running in Push Catalog.") // its own words
)

const exitBusy = 75 // push-catalog: somebody else has its lock (lock.go there)

// Guard: the push-display folder of one Push.
type Guard struct {
	dir string
	// Catalog is the push-catalog program, Limit the time for one run of it.
	// Two runs must fit in the 5 minutes that a HTTP answer may take.
	Catalog string
	Limit   time.Duration
	// Init is the script that starts the Push app. Only read.
	Init  string
	Proc  string      // /proc
	Quiet func() bool // is this a quiet start? nil = no
	// HasTimeout: does the Push have the program that the line in push3 needs?
	HasTimeout func() bool
	mu         sync.Mutex  // one Prepare or ScreenOn at a time
	running    atomic.Bool // one of them runs
	late       atomic.Bool // a -resume runs past its limit
}

// New: dir is the push-display folder.
func New(dir string) *Guard {
	g := &Guard{dir: dir, Catalog: filepath.Join(filepath.Dir(dir), "push-catalog", "push-catalog"), Limit: 2 * time.Minute, Init: "/etc/init.d/push3", Proc: "/proc"}
	g.HasTimeout = func() bool { return g.sh(nil, "-c", "timeout 3 true") == nil } // as service.initd
	return g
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

// asked: does the start script ask our guard, and does it load the hook without
// asking (old)? The scripts beside the hook prove nothing, and "planned" makes
// the state folder. By meaning, not by text: the line has changed before.
func (g *Guard) asked() (asked, old bool) {
	text, _ := os.ReadFile(g.Init)
	script := filepath.Join(g.dir, "start-guard")
	for _, l := range strings.Split(string(text), "\n") {
		l = strings.TrimSpace(l)
		switch {
		case strings.HasPrefix(l, "#"):
		case strings.Contains(l, script):
			asked = asked || !strings.Contains(l, script+" planned")
		case strings.Contains(l, "LD_PRELOAD=") && strings.Contains(l, "push_hook"):
			old = true
		}
	}
	return asked && !old, old
}

// ── state ──────────────────────────────────────────────────────────────────

// State reads the files and the running Push app. Cheap.
func (g *Guard) State() State {
	hook := HookIn(g.Proc)
	st := g.screen(hook)
	st.Quiet = g.Quiet != nil && g.Quiet()
	st.Prepared = prepared(st, hook)
	_, there := g.read(suspended)
	st.HacksOff = there && !g.Running()
	// Before why the screen is off now, when it comes back by itself: the hacks
	// do not.
	if st.HacksOff && (st.Reason == "" || st.Next == "on") {
		st.Reason = suspended
	}
	return st
}

// prepared: a wrong "ready" freezes the Push in the update. So one way only:
// off=update holds for the next start, we are quiet, and a Push3 runs that has
// no hook. Not quiet = we still have screen and MIDI open.
func prepared(st State, hook Hook) string {
	switch {
	case st.Reason != update || st.Next != "off":
		return ""
	case !st.Quiet || hook == HookYes: // yes and quiet: quiet ends in some seconds
		return Restart
	case hook == HookNo:
		return Ready
	case hook == HookGone:
		return Starting
	}
	return Unchecked
}

// screen: Push3 itself says if the hook is loaded. Not known: "last" does.
func (g *Guard) screen(hook Hook) State {
	st := State{Screen: "on", Next: "on", NewestPlugins: []string{}}
	st.OS, _ = g.read("os")
	if text, _ := g.read("newest-plugins"); text != "" {
		st.NewestPlugins = strings.Split(text, "\n")
	}
	asked, old := g.asked()
	last := g.last()
	if hook == HookNo || hook != HookYes && last != "" && !old {
		st.Screen = "off"
	}
	if old {
		return st // each start loads the hook, whatever our files say
	}
	next := g.next(last)
	if next == "" && !asked {
		next = guard // no line for the hook at all
	}
	if next != "" {
		st.Next = "off"
	}
	st.Reason = next
	if next == "" && st.Screen == "off" {
		st.Reason = last
	}
	if _, off := g.read("off"); next == crashes && !off && st.Screen == "on" {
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

// Running: hacks are being turned off or on now.
func (g *Guard) Running() bool { return g.running.Load() || g.late.Load() }

// Updating: the user prepared a system update.
func (g *Guard) Updating() bool {
	off, _ := g.read("off")
	return off == update
}

// ── changes ────────────────────────────────────────────────────────────────

// begin: one change at a time, and none over a late -resume. nil: go on, and
// call end.
func (g *Guard) begin() (end func(), err error) {
	g.mu.Lock()
	if g.late.Load() {
		g.mu.Unlock()
		return nil, resuming
	}
	g.running.Store(true)
	return func() { g.running.Store(false); g.mu.Unlock() }, nil
}

// Prepare makes the Push ready for a system update: hacks off, and no hook
// from the next start. The note goes first and "off" last: after a power cut
// in the middle, the screen is there and State offers the way back.
func (g *Guard) Prepare() error {
	end, err := g.begin()
	if err != nil {
		return err
	}
	defer end()
	if asked, _ := g.asked(); !asked || !g.has("start-guard") || !g.hasFolder() {
		return g.noGuard()
	}
	_, noted := g.read(suspended)
	early := notReady
	if g.Updating() { // prepared before, and still is
		early = func(err error) error { return err }
	}
	if err := g.write(suspended, "hacks"); err != nil {
		return early(err)
	}
	ran, err := g.catalog("-suspend")
	if !ran { // no hack was touched
		if !noted {
			err = errors.Join(err, g.remove(suspended))
		}
		return early(err)
	}
	if err != nil {
		err = fmt.Errorf("Not every hack could be turned off, so your Push is not ready for an update: %w", err)
	} else {
		syscall.Sync() // start links of the hacks, in /etc
		if err = g.write("off", update); err == nil {
			return nil
		}
		err = notReady(err)
	}
	if g.Updating() { // from an earlier Prepare: not true any more
		err = errors.Join(err, g.remove("off"))
	}
	if back := g.resume(); back != nil {
		// first: the Push screen cuts a long text at its end
		err = fmt.Errorf("Not every hack could be turned on again: %v. %w", back, err)
	}
	return err
}

func notReady(err error) error {
	return fmt.Errorf("Your Push is not ready for an update: %w", err)
}

// resume turns the hacks on, and ends the note when all went well.
func (g *Guard) resume() error {
	if _, err := g.catalog("-resume"); err != nil {
		return err
	}
	syscall.Sync()
	return g.remove(suspended)
}

// ScreenOn takes back what keeps the hook out, from the next start. Hacks go on
// last: when a file cannot be written they are still off, so a prepared Push
// stays ready. The note keeps the way back until they are on.
func (g *Guard) ScreenOn() error {
	end, err := g.begin()
	if err != nil {
		return err
	}
	defer end()
	if g.old() {
		return g.noGuard()
	}
	st := g.screen(HookIn(g.Proc))
	if st.Reason == version && st.OS == "" {
		return errors.New("The version of AbletonOS cannot be read, so the screen stays off.")
	}
	_, hacks := g.read(suspended)
	if g.Updating() && !hacks {
		if err := g.write(suspended, "hacks"); err != nil {
			return err
		}
		hacks = true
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
	if hacks {
		if err := g.resume(); err != nil {
			return fmt.Errorf("Push Hack's screen is not held back any more, but not every hack could be turned on: %w", err)
		}
		if st.Reason == guard || st.Reason == watcher {
			return nil // hacks are all that was asked for. State has the rest
		}
	}
	asked, old := g.asked()
	if old {
		return nil // hook is always loaded
	}
	if !asked {
		return g.noGuard()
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

// catalog runs push-catalog with -suspend or -resume. ran false: it did not
// start, or refused at once. Error: its lines about the hacks that gave trouble.
func (g *Guard) catalog(flag string) (ran bool, err error) {
	var out bytes.Buffer
	cmd := exec.Command(g.Catalog, flag)
	cmd.Stdout, cmd.Stderr = &out, &out
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.WaitDelay = 2 * time.Second // a hack may keep our pipe open
	if err := cmd.Start(); err != nil {
		return false, err
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	select {
	case err := <-done:
		if err == nil || errors.Is(err, exec.ErrWaitDelay) {
			return true, nil
		}
		if cmd.ProcessState.ExitCode() == exitBusy {
			return false, locked
		}
		if lines := trouble(out.String()); lines != "" {
			return true, errors.New(lines)
		}
		return true, err
	case <-time.After(g.Limit):
	}
	if flag == "-suspend" {
		// All of it goes, or it stops hacks while we turn them on.
		_ = syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL)
		<-done
	} else {
		// Hacks it started are in its group: let it end. No change until then.
		g.late.Store(true)
		go func() {
			if err := <-done; err == nil || errors.Is(err, exec.ErrWaitDelay) {
				_ = g.remove(suspended) // fails: State still offers the way back
			}
			g.late.Store(false)
		}()
	}
	return true, fmt.Errorf("push-catalog %s took too long", flag)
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
