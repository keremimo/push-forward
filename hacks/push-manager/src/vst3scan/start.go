package vst3scan

// start.go: Live must come back. Start is tried again when Live does not run, and
// a marker file tells the guard (guard.go) and the next push-manager when this one
// dies while Live is stopped.

import (
	"errors"
	"log"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// start tries three times. It looks for Live before each try: no Set may be lost
// for that, and somebody else may have started it. What the script says does not
// count, only that Live runs. The last error is kept for the page, and the marker
// for the next start of push-manager. The guard uses this too.
func (c *Ctl) start() error {
	var err error
	for n := range 3 {
		if n > 0 {
			time.Sleep(c.retry)
		}
		if c.running() {
			err = nil
			break
		}
		c.planned() // each start uses the note up
		err = c.stack("start")
		if err != nil {
			log.Printf("vst3: %v", err)
		}
		if c.comesUp(err == nil) {
			err = nil
			break
		}
		if err == nil {
			err = errors.New("Live did not come up")
			log.Printf("vst3: push3 start said yes, but %v", err)
		}
	}
	msg := ""
	if err != nil {
		msg = "Live could not be started again: " + sentence(err) + " Turn Push off and on."
	} else {
		c.unmark()
	}
	c.mu.Lock()
	c.startErr = msg
	c.mu.Unlock()
	return err
}

// sentence: err on one line, with a full stop.
func sentence(err error) string {
	lines := strings.FieldsFunc(err.Error(), func(r rune) bool { return r == '\n' || r == '\r' })
	return strings.TrimRight(strings.Join(lines, ";"), ". ") + "."
}

// StartError: what the last restart could not do, or why Live is not back, for
// the user. "" = nothing wrong.
func (c *Ctl) StartError() string {
	c.mu.Lock()
	defer c.mu.Unlock()
	return strings.TrimSpace(c.stepErr + " " + c.startErr)
}

func (c *Ctl) trouble(msg string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.stepErr = msg
}

const lookEvery, lookTimes, upTimes = 5, 15, 25 // per tick, in all: 3 s, 5 s

// gone: no Live, for sure. Looks for 3 s: a kill leaves processes for a
// moment. Not known = false.
func (c *Ctl) gone() bool {
	for n := range lookTimes + 1 {
		if n > 0 {
			time.Sleep(c.tick / lookEvery)
		}
		if runs, err := c.look(); err == nil && !runs {
			return true
		}
	}
	return false
}

// comesUp looks for Live for 5 s after a start. said: script said yes. Counts
// only when no look is possible.
func (c *Ctl) comesUp(said bool) bool {
	for n := range upTimes + 1 {
		if n > 0 {
			time.Sleep(c.tick / lookEvery)
		}
		runs, err := c.look()
		if err != nil {
			return said
		}
		if runs {
			return true
		}
	}
	return false
}

// mark writes the marker, safe over a power cut.
func (c *Ctl) mark() error {
	if c.marker == "" {
		return nil
	}
	dir := filepath.Dir(c.marker)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	f, err := os.Create(c.marker)
	if err != nil {
		return err
	}
	if err := errors.Join(f.Sync(), f.Close()); err != nil {
		return err
	}
	d, err := os.Open(dir)
	if err != nil {
		return err
	}
	defer d.Close()
	return d.Sync()
}

// look: does Live run, or what starts it? Error: not known.
func (c *Ctl) look() (bool, error) {
	if c.Running == nil {
		return false, errors.New("no way to look")
	}
	return c.Running()
}

// running: for sure. Not known = false, so that Live is started.
func (c *Ctl) running() bool {
	runs, err := c.look()
	return err == nil && runs
}

func (c *Ctl) unmark() {
	if c.marker == "" {
		return
	}
	if err := os.Remove(c.marker); err != nil && !os.IsNotExist(err) {
		log.Printf("vst3: marker: %v", err)
	}
}

// bootTime: until then the system itself starts Live. At boot we come first
// (S20, push3 is S21), so "not running" means nothing yet.
const bootTime = 90 * time.Second

func (c *Ctl) marked() bool {
	if c.marker == "" {
		return false
	}
	_, err := os.Stat(c.marker)
	return err == nil
}

// LiveFirst: we left Live stopped, and the system does not start it. So nothing
// may come before Recover.
func (c *Ctl) LiveFirst(up time.Duration) bool { return c.marked() && up >= bootTime }

// Recover starts Live when push-manager died while it had Live stopped, and the
// guard could not. Call it at start, in a goroutine. up: how long the system runs.
func (c *Ctl) Recover(up time.Duration) {
	if !c.marked() {
		return
	}
	c.mu.Lock()
	if c.busy {
		c.mu.Unlock()
		return
	}
	c.busy = true
	c.mu.Unlock()
	defer func() {
		c.mu.Lock()
		c.busy = false
		c.mu.Unlock()
	}()
	if up >= bootTime {
		c.awaitGuard()
		if !c.marked() {
			return // guard started Live
		}
		time.Sleep(c.settle) // old version has no guard: its stop may still go on
	}
	alive := c.running()
	for ; !alive && up < bootTime; up += time.Second {
		time.Sleep(c.tick)
		alive = c.running()
	}
	if alive {
		c.unmark()
		return
	}
	log.Printf("vst3: Live was stopped and not started again; starting it")
	if err := c.start(); err != nil {
		log.Printf("vst3: %v", err)
	}
}
