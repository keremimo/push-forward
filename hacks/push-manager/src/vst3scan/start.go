package vst3scan

// start.go: Live must come back. Start is tried again when it fails, and a
// marker file tells the next push-manager when this one dies while Live is stopped.

import (
	"errors"
	"log"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// start tries three times. A failed start looks for Live before anything else:
// it fails also when Live runs, and no Set may be lost for that. The last error is kept for the page, and the
// marker for the next start of push-manager.
func (c *Ctl) start() error {
	var err error
	for range 3 {
		c.planned() // each start uses the note up
		if err = c.stack("start"); err == nil {
			break
		}
		log.Printf("vst3: %v", err)
		time.Sleep(c.retry)
		if c.running() {
			log.Printf("vst3: Live runs all the same")
			err = nil
			break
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

const lookEvery, lookTimes = 5, 15 // per tick, in all: 3 s

// gone: no Live, for sure. Looks for 3 s: a kill leaves processes for a
// moment. Not known = false.
func (c *Ctl) gone() bool {
	if c.Running == nil {
		return false
	}
	for n := range lookTimes + 1 {
		if n > 0 {
			time.Sleep(c.tick / lookEvery)
		}
		if !c.Running() {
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

func (c *Ctl) running() bool { return c.Running != nil && c.Running() }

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

// Recover starts Live when push-manager died while it had Live stopped. Call
// it at start, in a goroutine. up: how long the system runs.
func (c *Ctl) Recover(up time.Duration) {
	if c.marker == "" {
		return
	}
	if _, err := os.Stat(c.marker); err != nil {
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
		time.Sleep(c.settle) // the stop of the old process may still go on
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
