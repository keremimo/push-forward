package vst3scan

// start.go: Live must come back. We wait until the old one is gone, start is tried
// again when no new Live comes, and a marker file tells the guard (guard.go) and the next push-manager when this one
// dies while Live is stopped.

import (
	"errors"
	"log"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

// start brings Live back. The last error is kept for the page, and the marker for
// the next start of push-manager. The guard uses this too.
func (c *Ctl) start() error {
	err := c.tryStart()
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

var (
	errNotUp = errors.New("Live did not come up")
	errDown  = errors.New("the system goes down")
)

// tryStart: three tries, but only when nothing of the old Live is there: push3
// does not start over it. A new stack that is on its way is waited for: no Set may
// be lost for that, and somebody else may have started it. What the script says does
// not count, only that a new Live runs.
func (c *Ctl) tryStart() (err error) {
	if !c.oldGone(lateLooks) {
		return errors.New("the old Live does not end")
	}
	if c.late {
		time.Sleep(c.pause)
		c.late = false
	}
	for n := range 3 {
		if n > 0 {
			time.Sleep(c.retry)
		}
		there, _ := c.lookNew()
		comes, said := has(there, partLive) || has(there, partLauncher), false
		if !comes {
			if len(there) > 0 { // Push3 alone, from the try before: there would be two
				c.end(append(there, c.below(there)...))
			}
			if c.goingDown != nil && c.goingDown() {
				return errDown
			}
			c.planned() // each start uses the note up
			if err = c.stack("start"); err != nil {
				log.Printf("vst3: %v", err)
			}
			said = err == nil
		}
		up, wait := c.comesUp(said)
		if up {
			return nil
		}
		if err == nil {
			err = errNotUp
		}
		if wait { // launcher is there: push3 would not start another one
			return errNotUp
		}
		log.Printf("vst3: Live did not come up")
	}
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
	if c.startErr != "" && !c.busy && c.cameLate() {
		log.Printf("vst3: Live came after all")
		c.startErr = ""
		c.unmark()
	}
	return strings.TrimSpace(c.stepErr + " " + c.startErr)
}

// cameLate: we gave up, but a new Live is there now, for 3 s at least.
func (c *Ctl) cameLate() bool {
	list, _ := c.lookNew()
	return slices.ContainsFunc(list, func(p proc) bool { return p.part == partLive && c.age(p) >= stayLooks*time.Second/lookEvery })
}

func (c *Ctl) trouble(msg string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.stepErr = msg
}

// How often we look, 5 times per tick (a second).
const (
	lookEvery  = 5
	goneLooks  = 30 * lookEvery  // old ones after a stop, then we kill them
	killLooks  = 5 * lookEvery   // for the kill, and once more until all is gone
	lateLooks  = 300 * lookEvery // before a start: old ones that no kill ends
	upLooks    = 60 * lookEvery  // launcher is there, Live not yet
	aloneLooks = 5 * lookEvery   // no launcher, no Live: this try failed
	stayLooks  = 3 * lookEvery   // Live is there: does it stay?
)

// looks asks ok up to n times more, until it is true.
func (c *Ctl) looks(n int, ok func() bool) bool {
	for ; !ok(); n-- {
		if n <= 0 {
			return false
		}
		time.Sleep(c.tick / lookEvery)
	}
	return true
}

func (c *Ctl) oldGone(n int) bool {
	if !c.looks(n, func() bool { return len(c.oldLeft()) == 0 }) {
		return false
	}
	c.endChildren()
	return true
}

// endChildren: a good stop has ended them too. The noted ones that are still there
// would run beside the new ones. Nobody waits for them: they do not hold Live.
func (c *Ctl) endChildren() {
	for _, p := range c.left(true) {
		c.kill(p)
	}
}

// endOld kills the old ones, with all that is below them now.
func (c *Ctl) endOld() {
	c.noteBelow()
	c.end(append(c.oldLeft(), c.left(true)...))
}

// awaitGone: after a stop, whatever it said, until nothing of the stack is there.
// Old ones that stay are killed once, and only those that we saw before the stop.
// false: something is there. said: the stop said yes. Counts only when no look is
// possible.
func (c *Ctl) awaitGone(said bool) bool {
	if _, err := c.look(); err != nil {
		return said
	}
	gone := func() bool {
		list, err := c.look()
		return err == nil && len(list) == 0 && len(c.oldLeft()) == 0
	}
	if !c.looks(goneLooks, gone) {
		if c.endOld(); !c.looks(killLooks, gone) {
			c.late = true
			return false
		}
	}
	c.endChildren()
	return true
}

// end kills them, and waits a moment. Launcher first: it would start the others
// again.
func (c *Ctl) end(list []proc) {
	first := func(p proc) bool { return p.part == partLauncher }
	for _, p := range list {
		if first(p) {
			c.kill(p)
		}
	}
	for _, p := range list {
		if !first(p) {
			c.kill(p)
		}
	}
	c.looks(killLooks, func() bool {
		return !slices.ContainsFunc(list, func(p proc) bool { return !p.child() && c.lives(p) })
	})
}

// comesUp waits for a new Live that stays for 3 s. wait: launcher is still there,
// but no Live after 60 s. said: script said yes. Counts only when no look is
// possible.
func (c *Ctl) comesUp(said bool) (up, wait bool) {
	last, stays, alone := proc{}, 0, 0
	for n := 0; n <= upLooks || last.pid != 0; n++ {
		if n > 0 {
			time.Sleep(c.tick / lookEvery)
		}
		list, err := c.lookNew()
		if err != nil {
			return said, false
		}
		i := slices.IndexFunc(list, func(p proc) bool { return p.part == partLive })
		switch {
		case i >= 0 && list[i] == last:
			if stays++; stays >= stayLooks {
				return true, false
			}
		case i >= 0:
			last, stays, alone = list[i], 0, 0
		case has(list, partLauncher):
			last, alone = proc{}, 0
		default:
			last = proc{}
			if alone++; alone > aloneLooks {
				return false, false
			}
		}
	}
	return false, true
}

// notStopped: a restart ended before the stop script ran. Live runs: all is well.
// Nothing runs, so it was off before: start it.
func (c *Ctl) notStopped() error {
	switch {
	case c.stillUp():
		c.unmark()
	case len(c.oldLeft()) == 0:
		return c.start()
	}
	return nil
}

// stillUp: the old stack runs, nobody stopped it. Its launcher and any Live: when
// Live crashes, launcher brings a new one. Launcher gone, Live not: a stop began.
// No launcher noted: the old Live is enough.
func (c *Ctl) stillUp() bool {
	left := c.oldLeft()
	if !has(c.old, partLauncher) {
		return has(left, partLive)
	}
	now, _ := c.look()
	return has(left, partLauncher) && (has(left, partLive) || has(now, partLive))
}

// mark writes the marker with the old ones in it, safe over a power cut.
func (c *Ctl) mark() error {
	if c.marker == "" {
		return nil
	}
	boot := c.bootID() // without it nobody could use the numbers later
	if boot == "" {
		return errors.New("the boot has no number")
	}
	dir := filepath.Dir(c.marker)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	f, err := os.Create(c.marker)
	if err != nil {
		return err
	}
	_, err = f.WriteString(markText(boot, c.old))
	if err := errors.Join(err, f.Sync(), f.Close()); err != nil {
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
func (c *Ctl) LiveFirst(up time.Duration) bool { return c.marked() && c.leftOff(up) }

// leftOff: marker is there. Can Live be off because of us, in this boot?
func (c *Ctl) leftOff(up time.Duration) bool {
	_, ours := c.readMark()
	return ours || up >= bootTime
}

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
	if c.leftOff(up) {
		c.awaitGuard()
		if !c.marked() {
			return // guard started Live
		}
		c.old = c.readOld()  // none if the marker is from another boot
		time.Sleep(c.settle) // old version has no guard: its stop may still go on
		gone := c.oldGone(goneLooks)
		c.endStop() // may hang since Push Manager died, and end Live later
		// its last kill may still work
		if !gone && !c.oldGone(killLooks) {
			if c.stillUp() { // died before the stop
				c.unmark()
				return
			}
			c.endOld()
		}
		c.late = true
	} else { // another boot, and the system starts Live now
		c.old = nil
		seen := func() bool { list, _ := c.look(); return len(list) > 0 }
		for ; up < bootTime && !seen(); up += time.Second {
			time.Sleep(c.tick)
		}
	}
	log.Printf("vst3: Live was stopped and not started again")
	if err := c.start(); err != nil {
		log.Printf("vst3: %v", err)
	}
}
