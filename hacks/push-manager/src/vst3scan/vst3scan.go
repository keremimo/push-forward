package vst3scan

// Package vst3scan -- VST3 scan switch on the System page. Off-device logic;
// the HTTP handler is vst3.go in package main.
//
//	GET  /api/vst3                 state: on | off | unknown, plugin count
//	POST /api/vst3 {"enabled":b}   change the flag, restart the Push stack
//
// Restart is also what the Plugins page uses: plugins go in and out while
// Live is stopped.
//
// Flag = AreSystemPathsEnabled in Live's Preferences.cfg. Live reads it only at
// start (tested on device 2026-11-09: file patched while Live ran, no scan).
// Live API has no rescan call. So change = stop push3, patch one byte, start.
// push-manager keeps running while push3 stops (tested), so goroutine is enough.
// Plan: plans/2026-11-09-vst3-scan-toggle.md

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"sync"
	"time"

	"push-manager/wholefile"
)

var marker = []byte("\x0fVst3Preferences")

// Layout after marker: field count (u32 LE), then flag byte (0 or 1).
// Live 12.3 and older: 4 fields. Live 12.4: 3 fields; then the schema
// block (first marker) must name AreSystemPathsEnabled first.
var countField = []byte{4, 0, 0, 0}
var countField124 = []byte{3, 0, 0, 0}

// firstField124: name length 21, then UTF-16LE "AreSystemPathsEnabled".
var firstField124 = func() []byte {
	s := "AreSystemPathsEnabled"
	b := []byte{byte(len(s)), 0, 0, 0}
	for _, r := range s {
		b = append(b, byte(r), 0)
	}
	return b
}()

var (
	ErrLayout = errors.New("unexpected Preferences.cfg layout")
	ErrNoFile = errors.New("no Live Preferences.cfg found")
	ErrBusy   = errors.New("a restart is already running")
)

// Flag returns the flag offset and value. Last marker wins, as in docs script.
func Flag(d []byte) (off int, on bool, err error) {
	i := lastIndex(d, marker)
	if i < 0 {
		return 0, false, ErrLayout
	}
	off = i + len(marker) + len(countField)
	if off >= len(d) || d[off] > 1 {
		return 0, false, ErrLayout
	}
	switch cnt := string(d[off-len(countField) : off]); cnt {
	case string(countField):
	case string(countField124):
		// 3 fields only trusted when schema says flag comes first.
		s := bytes.Index(d, marker)
		want := append(append([]byte{}, countField124...), firstField124...)
		if s == i || !bytes.HasPrefix(d[s+len(marker):], want) {
			return 0, false, ErrLayout
		}
	default:
		return 0, false, ErrLayout
	}
	return off, d[off] == 1, nil
}

func lastIndex(d, sub []byte) int {
	for i := len(d) - len(sub); i >= 0; i-- {
		if string(d[i:i+len(sub)]) == string(sub) {
			return i
		}
	}
	return -1
}

// WithFlag returns a copy of d with the flag set. Nothing else changes.
func WithFlag(d []byte, on bool) ([]byte, error) {
	off, _, err := Flag(d)
	if err != nil {
		return nil, err
	}
	out := append([]byte(nil), d...)
	if on {
		out[off] = 1
	} else {
		out[off] = 0
	}
	return out, nil
}

// ── Pick the Preferences.cfg of the highest Live version ───────────────────

var liveDirRe = regexp.MustCompile(`^Live (\d+)\.(\d+)(?:\.(\d+))?(?:b(\d+))?$`)

// liveVersion: "Live 12.4.25b1" -> {12,4,25,1}. "12.4b17" -> {12,4,0,17}.
// A release with no "b" sorts above its betas.
func liveVersion(name string) ([4]int, bool) {
	m := liveDirRe.FindStringSubmatch(name)
	if m == nil {
		return [4]int{}, false
	}
	var v [4]int
	for i := 0; i < 4; i++ {
		if m[i+1] != "" {
			v[i], _ = strconv.Atoi(m[i+1])
		}
	}
	if m[4] == "" {
		v[3] = 1 << 30
	}
	return v, true
}

func liveVersionLess(a, b [4]int) bool {
	for i := range a {
		if a[i] != b[i] {
			return a[i] < b[i]
		}
	}
	return false
}

// PrefsPath finds <root>/Live <highest>/Preferences.cfg.
func PrefsPath(root string) (string, error) {
	ents, err := os.ReadDir(root)
	if err != nil {
		return "", ErrNoFile
	}
	best, bestV := "", [4]int{}
	for _, e := range ents {
		v, ok := liveVersion(e.Name())
		if !ok || !e.IsDir() {
			continue
		}
		p := filepath.Join(root, e.Name(), "Preferences.cfg")
		if _, err := os.Stat(p); err != nil {
			continue
		}
		if best == "" || liveVersionLess(bestV, v) {
			best, bestV = p, v
		}
	}
	if best == "" {
		return "", ErrNoFile
	}
	return best, nil
}

// ── Change ─────────────────────────────────────────────────────────────────

type Ctl struct {
	configRoot string                    // /data/.config/Ableton
	backupPath string                    // /data/push-hack/backup/Preferences.cfg.bak
	pluginDir  string                    // /data/.vst3
	script     string                    // /etc/init.d/push3
	stack      func(action string) error // push3. Tests have their own
	pause      time.Duration
	// BeforeStop runs once the change is accepted, before Live stops. Optional.
	BeforeStop func()
	// Planned runs before each stop and start: they are ours, no failed starts.
	// Its error is logged only. Optional.
	Planned func() error
	// The processes of Live, see running.go. stackNow nil: not known.
	stackNow  func() ([]proc, error)
	lives     func(proc) bool
	kill      func(proc)
	goingDown func() bool
	below     func([]proc) []proc      // all that runs below the ones that still live
	age       func(proc) time.Duration // how long it runs
	bootID    func() string            // other after each boot. "" = not known
	old       []proc                   // seen before the stop. Never counts as "Live is back"
	endStop   func()                   // ends a run of "push3 stop" that still goes on
	late      bool                     // nobody made the pause yet: start must
	marker    string                   // file, there while we have Live stopped. "" = none
	retry     time.Duration            // before another start
	settle    time.Duration            // see Recover
	tick      time.Duration            // a second; 0 in tests
	limit     time.Duration            // one run of push3
	changes   time.Duration            // for all that changes while Live is stopped
	// The guard, see guard.go
	guardCmd  func() *exec.Cmd // nil: no guard, only in tests
	link      *link            // while a restart goes on
	answer    time.Duration    // for its answers
	frozen    time.Duration    // no answer for a start: go on without it
	silence   time.Duration    // no word from us: it takes over
	guardWork time.Duration    // it needs at most
	startErr  string
	stepErr   string // what the last restart could not do, until the next one
	mu        sync.Mutex
	busy      bool
}

// New returns the Ctl for the real Push paths.
func New() *Ctl {
	c := &Ctl{
		configRoot: "/data/.config/Ableton",
		backupPath: "/data/push-hack/backup/Preferences.cfg.bak",
		pluginDir:  "/data/.vst3",
		script:     "/etc/init.d/push3",
		stackNow:   func() ([]proc, error) { return stackIn("/proc") },
		lives:      func(p proc) bool { return p.livesIn("/proc") },
		kill:       func(p proc) { p.killIn("/proc") },
		goingDown:  func() bool { return goingDown("/proc") },
		below:      func(list []proc) []proc { return belowIn("/proc", list) },
		age:        func(p proc) time.Duration { return p.ageIn("/proc") },
		bootID:     func() string { return bootIDIn("/proc") },
		pause:      5 * time.Second,
		marker:     "/data/push-hack/plugins/live-stopped",
		retry:      3 * time.Second,
		settle:     10 * time.Second,
		tick:       time.Second,
		limit:      30 * time.Second,
		changes:    60 * time.Second,
		guardCmd:   guardCmd,
		answer:     2 * time.Second,
		frozen:     30 * time.Second,
		silence:    180 * time.Second, // more than limit + 40 s + pause + changes, and than one try to start
		guardWork:  12 * time.Minute,  // limit, 40 s, pause, 5 min for an old Live, three tries
	}
	c.stack = c.push3
	c.endStop = func() { endStopIn("/proc", c.script) }
	return c
}

type State struct {
	State   string `json:"state"` // on | off | unknown
	File    string `json:"file,omitempty"`
	Plugins int    `json:"plugins"`
	Busy    bool   `json:"busy"`
	Error   string `json:"error,omitempty"` // file not readable, or what the last restart could not do
}

func (c *Ctl) State() State {
	c.mu.Lock()
	st := State{State: "unknown", Busy: c.busy}
	c.mu.Unlock()
	if ents, err := os.ReadDir(c.pluginDir); err == nil {
		for _, e := range ents {
			if filepath.Ext(e.Name()) == ".vst3" {
				st.Plugins++
			}
		}
	}
	p, err := PrefsPath(c.configRoot)
	if err != nil {
		st.Error = err.Error()
		return st
	}
	st.File = p
	d, err := os.ReadFile(p)
	if err != nil {
		st.Error = err.Error()
		return st
	}
	if _, on, err := Flag(d); err != nil {
		st.Error = err.Error()
		return st
	} else if on {
		st.State = "on"
	} else {
		st.State = "off"
	}
	st.Error = c.StartError()
	return st
}

// prepare runs every check that must pass before Live stops. changed=false
// means the flag already has the wanted value.
func (c *Ctl) prepare(want bool) (path string, data []byte, changed bool, err error) {
	path, err = PrefsPath(c.configRoot)
	if err != nil {
		return
	}
	if data, err = os.ReadFile(path); err != nil {
		return
	}
	var on bool
	if _, on, err = Flag(data); err != nil {
		return
	}
	if on == want {
		return path, data, false, nil
	}
	if _, err = WithFlag(data, want); err != nil {
		return
	}
	if err = os.MkdirAll(filepath.Dir(c.backupPath), 0o755); err != nil {
		return
	}
	// here data has a flag that can be read: never a bad file over a good backup
	if err = wholefile.Write(c.backupPath, data, 0o644, nil); err != nil {
		return
	}
	return path, data, true, nil
}

// apply: what Set does, with no goroutine. Tests use it.
func (c *Ctl) apply(want bool) error { return c.restart(c.flagStep(want)) }

// step is done while Live is stopped. ctx ended: no change any more, Live may be
// started by somebody else.
type step func(ctx context.Context) error

// flagStep reads the file only now: Live saves it while it runs, and that must
// not be lost. So all checks are done again.
func (c *Ctl) flagStep(want bool) step {
	return func(ctx context.Context) error {
		path, data, changed, err := c.prepare(want)
		if err == nil && changed {
			if ctx.Err() != nil {
				err = errors.New("there was not enough time")
			} else {
				err = writeFlag(path, data, want)
			}
		}
		if err != nil {
			log.Printf("vst3: %v", err)
			to := "off"
			if want {
				to = "on"
			}
			c.trouble("Plugin scanning could not be switched " + to + ": " + sentence(err))
		}
		return err
	}
}

// restart: stop, all steps, start. Start always runs, also after an error or
// a panic, so Push never stays without Live. Steps run only when nothing of the
// old Live is there. No marker or no guard: Live is not stopped at all.
func (c *Ctl) restart(steps ...step) error {
	c.trouble("")
	if err := c.protect(); err != nil {
		c.trouble(notSafe)
		return err
	}
	defer c.release()
	if c.BeforeStop != nil {
		c.BeforeStop()
	}
	c.planned()
	err := c.stack("stop")
	if errors.Is(err, errNoGuard) { // it did not run
		c.trouble(notSafe)
		return errors.Join(err, c.notStopped())
	}
	if err != nil {
		log.Printf("vst3: %v", err)
	}
	if c.awaitGone(err == nil) {
		err = nil
		ctx, cancel := context.WithTimeout(context.Background(), c.changes)
		defer cancel()
		time.Sleep(c.pause)
		for _, step := range steps {
			err = errors.Join(err, caught(func() error { return step(ctx) }))
		}
	} else {
		c.trouble("Live could not be stopped, so no plugin changed.")
		if err == nil {
			err = errors.New("the old Live does not end")
		}
	}
	return errors.Join(err, c.start())
}

// planned: a restart is never held back for the note.
func (c *Ctl) planned() {
	if c.Planned == nil {
		return
	}
	if err := caught(c.Planned); err != nil {
		log.Printf("vst3: note of a planned restart: %v", err)
	}
}

// caught: a panic is an error.
func caught(step func() error) (err error) {
	defer func() {
		if r := recover(); r != nil {
			err = fmt.Errorf("panic: %v", r)
		}
	}()
	return step()
}

// writeFlag patches and checks. Not what we wrote: old content goes back.
func writeFlag(path string, data []byte, want bool) error {
	nd, err := WithFlag(data, want)
	if err != nil {
		return err
	}
	st, err := os.Stat(path) // new file keeps owner and mode
	if err != nil {
		return err
	}
	if err := wholefile.Write(path, nd, st.Mode(), st); err != nil {
		return err
	}
	if back, err := os.ReadFile(path); err != nil || !bytes.Equal(back, nd) {
		return errors.Join(errors.New("flag check after write failed"), err, wholefile.Write(path, data, st.Mode(), st))
	}
	return nil
}

// Set runs the checks, then the restart in a goroutine. The checks run again when
// Live is stopped.
func (c *Ctl) Set(want bool) (restarting bool, err error) {
	return c.begin(func() ([]step, error) {
		_, _, changed, err := c.prepare(want)
		if err != nil || !changed {
			return nil, err
		}
		return []step{c.flagStep(want)}, nil
	})
}

// Restart restarts Live in a goroutine. scan: also turns the flag on, in the
// same stop. whileStopped runs last, also when the flag could not be changed.
// Its error is logged. When its ctx has ended, it must not change anything that
// Live reads. Flag not readable: with scan an error, and no restart.
func (c *Ctl) Restart(scan bool, whileStopped func(ctx context.Context) error) error {
	_, err := c.begin(func() ([]step, error) {
		steps := []step{} // not nil: restart also with no step
		if scan {
			_, _, changed, err := c.prepare(true)
			if err != nil {
				return nil, err
			}
			if changed {
				steps = append(steps, c.flagStep(true))
			}
		}
		if whileStopped != nil {
			steps = append(steps, whileStopped)
		}
		return steps, nil
	})
	return err
}

// Busy: a restart is going on.
func (c *Ctl) Busy() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.busy
}

// begin claims busy and restarts in a goroutine. The HTTP answer goes out
// first, because the stack restart takes the session down. check gives the
// steps, nil = nothing to do.
func (c *Ctl) begin(check func() ([]step, error)) (restarting bool, err error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.busy {
		return false, ErrBusy
	}
	steps, err := check()
	if err != nil || steps == nil {
		return false, err
	}
	c.busy = true
	go func() {
		time.Sleep(500 * time.Millisecond)
		if err := c.restart(steps...); err != nil {
			log.Printf("vst3: restart: %v", err)
		}
		c.mu.Lock()
		c.busy = false
		c.mu.Unlock()
	}()
	return true, nil
}

// Prompt is the two-press confirm of a hardware button: the first press arms
// it, a second press within TTL confirms. Not safe for concurrent use; the
// caller holds its own lock.
type Prompt struct {
	TTL     time.Duration
	armedAt time.Time
}

// Press returns true when this press confirms. Otherwise it arms the prompt.
func (p *Prompt) Press(now time.Time) bool {
	if p.Active(now) {
		p.armedAt = time.Time{}
		return true
	}
	p.armedAt = now
	return false
}

// Active reports whether the prompt waits for the second press.
func (p *Prompt) Active(now time.Time) bool {
	return !p.armedAt.IsZero() && now.Sub(p.armedAt) < p.TTL
}

// Cancel disarms the prompt.
func (p *Prompt) Cancel() { p.armedAt = time.Time{} }
