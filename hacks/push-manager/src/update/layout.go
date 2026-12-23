package update

// layout.go -- number for what install.sh puts in /etc. It writes the number into
// each of our service scripts. An update cannot write /etc, so a release that needs
// a higher number needs install.sh. A system update takes scripts and number away
// together, so the number cannot be left over.
// Plan: plans/2026-12-23-own-identity.md, "When needs_reinstall can become false".

import (
	"os"
	"strconv"
	"strings"
	"time"
)

const (
	layoutMark = "# push-hack-layout:"
	layoutKeep = 2 * time.Second // screen asks every frame
)

// InstalledLayout returns the lowest number of these scripts. Script missing, no
// line, two lines, line damaged: 0.
func InstalledLayout(scripts ...string) int {
	lowest := 0
	for i, p := range scripts {
		n := scriptLayout(p)
		if n == 0 {
			return 0
		}
		if i == 0 || n < lowest {
			lowest = n
		}
	}
	return lowest
}

func scriptLayout(file string) int {
	b, err := os.ReadFile(file)
	if err != nil {
		return 0
	}
	n := 0
	for _, line := range strings.Split(string(b), "\n") {
		text, ok := strings.CutPrefix(line, layoutMark)
		if !ok {
			continue
		}
		v, err := strconv.ParseUint(strings.TrimPrefix(text, " "), 10, 31) // takes no sign
		if err != nil || n != 0 {
			return 0
		}
		n = int(v)
	}
	return n
}

func layoutNow(f func() int) int {
	if f == nil {
		return 0
	}
	return f()
}

// layoutLocked is for what we show. Applier reads the scripts again.
func (c *Checker) layoutLocked() int {
	now := c.cfg.Now()
	if age := now.Sub(c.layoutAt); c.layoutAt.IsZero() || age < 0 || age >= layoutKeep {
		c.layout, c.layoutAt = layoutNow(c.cfg.Layout), now
	}
	return c.layout
}

// NeedsInstaller returns the version the bar names, if it cannot go in without
// install.sh and the user has not dismissed it. Cheap, like Pending.
func (c *Checker) NeedsInstaller() (version string, ok bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	r := c.pick(c.st.Releases)
	if _, why := c.offerLocked(r); why != ErrNeedsInstaller.Error() || r.Version == c.st.Dismissed {
		return "", false
	}
	return r.Version, true
}
