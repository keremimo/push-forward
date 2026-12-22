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

// start tries three times. The last error is kept for the page, and the
// marker for the next start of push-manager.
func (c *Ctl) start() error {
	var err error
	for i := range 3 {
		if i > 0 {
			log.Printf("vst3: %v; trying again", err)
			time.Sleep(c.retry)
		}
		if err = c.stack("start"); err == nil {
			break
		}
	}
	msg := ""
	if err != nil {
		lines := strings.FieldsFunc(err.Error(), func(r rune) bool { return r == '\n' || r == '\r' })
		msg = "Live could not be started again: " + strings.TrimRight(strings.Join(lines, ";"), ". ") + ". Turn Push off and on."
	} else {
		c.unmark()
	}
	c.mu.Lock()
	c.startErr = msg
	c.mu.Unlock()
	return err
}

// StartError: why Live is not back, for the user. "" = nothing wrong.
func (c *Ctl) StartError() string {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.startErr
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

func (c *Ctl) unmark() {
	if c.marker == "" {
		return
	}
	if err := os.Remove(c.marker); err != nil && !os.IsNotExist(err) {
		log.Printf("vst3: marker: %v", err)
	}
}

// bootTime: until then the system itself starts Live.
const bootTime = 90 * time.Second

// Recover starts Live when push-manager died while it had Live stopped. Call
// it at start, in a goroutine. up: how long the system runs.
func (c *Ctl) Recover(running func() bool, up time.Duration) {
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
	alive := running()
	for ; !alive && up < bootTime; up += time.Second {
		time.Sleep(c.tick)
		alive = running()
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
