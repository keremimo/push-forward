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
	"errors"
	"fmt"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"sync"
	"syscall"
	"time"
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
	configRoot string // /data/.config/Ableton
	backupPath string // /data/push-hack/backup/Preferences.cfg.bak
	pluginDir  string // /data/.vst3
	stack      func(action string) error
	pause      time.Duration
	// BeforeStop runs once the change is accepted, before Live stops. Optional.
	BeforeStop func()
	// Planned runs before each stop and start: they are ours, no failed starts.
	// Its error is logged only. Optional.
	Planned func() error
	// Running: does Live run, or what starts it? Set it before use. nil: not known.
	Running  func() bool
	marker   string        // file, there while we have Live stopped. "" = none
	retry    time.Duration // before another start
	settle   time.Duration // see Recover
	tick     time.Duration // a second; 0 in tests
	startErr string
	stepErr  string // what the last restart could not do, until the next one
	mu       sync.Mutex
	busy     bool
}

// New returns the Ctl for the real Push paths.
func New() *Ctl {
	return &Ctl{
		configRoot: "/data/.config/Ableton",
		backupPath: "/data/push-hack/backup/Preferences.cfg.bak",
		pluginDir:  "/data/.vst3",
		stack: func(action string) error {
			out, err := exec.Command("/etc/init.d/push3", action).CombinedOutput()
			if err != nil {
				return fmt.Errorf("push3 %s: %v: %s", action, err, out)
			}
			return nil
		},
		pause:  5 * time.Second,
		marker: "/data/push-hack/plugins/live-stopped",
		retry:  3 * time.Second,
		settle: 10 * time.Second,
		tick:   time.Second,
	}
}

type State struct {
	State   string `json:"state"` // on | off | unknown
	File    string `json:"file,omitempty"`
	Plugins int    `json:"plugins"`
	Busy    bool   `json:"busy"`
	Error   string `json:"error,omitempty"`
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
	} else if on {
		st.State = "on"
	} else {
		st.State = "off"
	}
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
	if err = os.WriteFile(c.backupPath, data, 0o644); err != nil {
		return
	}
	return path, data, true, nil
}

// apply: what Set does, with no goroutine. Tests use it.
func (c *Ctl) apply(path string, data []byte, want bool) error {
	return c.restart(c.flagStep(path, data, want))
}

// flagStep patches and checks. A bad write is rolled back from data.
func (c *Ctl) flagStep(path string, data []byte, want bool) func() error {
	return func() error {
		err := writeFlag(path, data, want)
		if err != nil {
			log.Printf("vst3: %v; restoring backup", err)
			_ = replaceFile(path, data)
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
// a panic, so Push never stays without Live. Stop failed: no steps, unless
// Live is known to be gone.
func (c *Ctl) restart(steps ...func() error) error {
	c.trouble("")
	if c.BeforeStop != nil {
		c.BeforeStop()
	}
	if err := c.mark(); err != nil {
		log.Printf("vst3: marker: %v", err) // no reason to refuse
	}
	c.planned()
	err := c.stack("stop")
	stopped := err == nil
	if !stopped {
		if stopped = c.gone(); stopped {
			log.Printf("vst3: %v; Live is gone all the same", err)
			err = nil
		} else {
			c.trouble("Live could not be stopped, so no plugin changed.")
		}
	}
	if stopped {
		time.Sleep(c.pause)
		for _, step := range steps {
			err = errors.Join(err, guard(step))
		}
	}
	return errors.Join(err, c.start())
}

// planned: a restart is never held back for the note.
func (c *Ctl) planned() {
	if c.Planned == nil {
		return
	}
	if err := guard(c.Planned); err != nil {
		log.Printf("vst3: note of a planned restart: %v", err)
	}
}

func guard(step func() error) (err error) {
	defer func() {
		if r := recover(); r != nil {
			err = fmt.Errorf("panic: %v", r)
		}
	}()
	return step()
}

func writeFlag(path string, data []byte, want bool) error {
	nd, err := WithFlag(data, want)
	if err != nil {
		return err
	}
	if err := replaceFile(path, nd); err != nil {
		return err
	}
	back, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	if _, on, err := Flag(back); err != nil || on != want {
		return fmt.Errorf("flag check after write failed")
	}
	return nil
}

// replaceFile writes a temp file next to path, keeps owner and mode, renames.
func replaceFile(path string, data []byte) error {
	st, err := os.Stat(path)
	if err != nil {
		return err
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".Preferences.cfg.*")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := os.Chmod(tmp.Name(), st.Mode().Perm()); err != nil {
		return err
	}
	copyOwner(tmp.Name(), st)
	return os.Rename(tmp.Name(), path)
}

// copyOwner gives path the owner of st. Best effort: off Push we are not root.
func copyOwner(path string, st os.FileInfo) {
	if s, ok := st.Sys().(*syscall.Stat_t); ok {
		_ = os.Chown(path, int(s.Uid), int(s.Gid))
	}
}

// Set runs the checks, then the restart in a goroutine.
func (c *Ctl) Set(want bool) (restarting bool, err error) {
	return c.begin(func() ([]func() error, error) {
		path, data, changed, err := c.prepare(want)
		if err != nil || !changed {
			return nil, err
		}
		return []func() error{c.flagStep(path, data, want)}, nil
	})
}

// Restart restarts Live in a goroutine. scan: also turns the flag on, in the
// same stop. whileStopped runs last, also when the flag could not be changed.
// Its error is logged. Flag not readable: with scan an error, and no restart.
func (c *Ctl) Restart(scan bool, whileStopped func() error) error {
	_, err := c.begin(func() ([]func() error, error) {
		steps := []func() error{} // not nil: restart also with no step
		if scan {
			path, data, changed, err := c.prepare(true)
			if err != nil {
				return nil, err
			}
			if changed {
				steps = append(steps, c.flagStep(path, data, true))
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
func (c *Ctl) begin(check func() ([]func() error, error)) (restarting bool, err error) {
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
