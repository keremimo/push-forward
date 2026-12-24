package vst3scan

// running.go: which processes are Live, or belong to it? By command line, not by
// the name of the process: that is "MainThread".

import (
	"errors"
	"fmt"
	"log"
	"os"
	"path"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// Parts of the stack that push3 starts.
const (
	partLive     = "Live"
	partPush     = "Push3"
	partLauncher = "launcher" // starts the two others, and starts them again
	partChild    = "child "   // another one below the launcher, like "child /opt/push3/Ableton Index"
)

// proc is one process. start: field 22 of its stat. Number alone is not enough,
// it is used again.
type proc struct {
	pid   int
	start uint64
	part  string // one of the three, or partChild and the first word of its command line
}

// partOf a command line. Exact: a look at one of these files with tail, vi or
// ls is not Live. "" = none of them.
func partOf(args []string) string {
	if len(args) == 0 {
		return ""
	}
	switch args[0] {
	case "/opt/push3/Live":
		return partLive
	case "/opt/push3/Push3":
		return partPush
	}
	if len(args) < 2 || !strings.Contains(strings.ToLower(path.Base(args[0])), "python") {
		return ""
	}
	switch path.Base(args[1]) {
	case "push3-launcher.pyc", "push3-launcher.py":
		return partLauncher
	}
	return ""
}

// nameOf gives the part, also for a child. "" = it has no command line.
func nameOf(args []string) string {
	if part := partOf(args); part != "" || len(args) == 0 {
		return part
	}
	return partChild + args[0]
}

func (p proc) child() bool { return strings.HasPrefix(p.part, partChild) }

// ours: may we end this child? Only programs of Ableton itself: they come again with
// the new Live. Never a server of Wine or a helper of a plugin: a good stop can leave
// them too, and wineserver can lose its registry when it is killed.
func (p proc) ours() bool { return strings.HasPrefix(p.part, partChild+"/opt/push3/") }

func has(list []proc, part string) bool {
	return slices.ContainsFunc(list, func(p proc) bool { return p.part == part })
}

// cmdline of a process. None: it is gone, or dead and not yet reaped.
func cmdline(root string, pid string) []string {
	raw, err := os.ReadFile(filepath.Join(root, pid, "cmdline"))
	if err != nil || len(raw) == 0 {
		return nil
	}
	return strings.Split(strings.TrimSuffix(string(raw), "\x00"), "\x00")
}

// startOf gives the start time of a process. false: it is gone. Dead and not yet
// reaped is gone too, but not while a thread of it still lives.
func startOf(root string, pid int) (uint64, bool) {
	start, _, ok := statOf(root, pid)
	return start, ok
}

func statOf(root string, pid int) (start uint64, parent int, ok bool) {
	raw, err := os.ReadFile(filepath.Join(root, strconv.Itoa(pid), "stat"))
	if err != nil {
		return 0, 0, false
	}
	// name can have spaces and brackets in it: count from the last ")"
	f := strings.Fields(string(raw)[strings.LastIndexByte(string(raw), ')')+1:])
	if len(f) < 20 {
		return 0, 0, false
	}
	threads, _ := strconv.Atoi(f[17]) // field 20
	if f[0] == "X" || f[0] == "Z" && threads <= 1 {
		return 0, 0, false
	}
	parent, _ = strconv.Atoi(f[1])                // field 4
	start, err = strconv.ParseUint(f[19], 10, 64) // field 22
	return start, parent, err == nil
}

// stackIn looks at all processes. Error: a look is not possible. Then nobody
// knows, and the caller must take the safe side.
func stackIn(root string) (list []proc, err error) {
	dirs, err := os.ReadDir(root)
	if err != nil {
		return nil, err
	}
	seen := false
	for _, e := range dirs {
		pid, err := strconv.Atoi(e.Name())
		if err != nil {
			continue
		}
		args := cmdline(root, e.Name())
		seen = seen || args != nil
		if part := partOf(args); part != "" {
			if start, ok := startOf(root, pid); ok {
				list = append(list, proc{pid, start, part})
			}
		}
	}
	if !seen { // we run, so there is one at least
		return nil, errors.New("no process can be seen")
	}
	return list, nil
}

// belowIn: the stack and the programs of Ableton (ours) below those of the list that still live, also children of
// children. The parent must live: else nobody knows whose child it was.
func belowIn(root string, list []proc) (below []proc) {
	dirs, _ := os.ReadDir(root)
	children := map[int][]proc{}
	for _, e := range dirs {
		pid, err := strconv.Atoi(e.Name())
		if err != nil {
			continue
		}
		if start, parent, ok := statOf(root, pid); ok {
			children[parent] = append(children[parent], proc{pid, start, nameOf(cmdline(root, e.Name()))})
		}
	}
	todo := slices.DeleteFunc(slices.Clone(list), func(p proc) bool { return !p.livesIn(root) })
	for ; len(todo) > 0; todo = todo[1:] {
		for _, p := range children[todo[0].pid] {
			todo = append(todo, p)
			// new line in it would break the marker
			if p.ours() && !strings.Contains(p.part, "\n") || p.part != "" && !p.child() {
				below = append(below, p)
			}
		}
		delete(children, todo[0].pid)
	}
	return below
}

// ageIn: how long it runs. Start time is in hundredths of a second since the boot.
func (p proc) ageIn(root string) time.Duration {
	raw, _ := os.ReadFile(filepath.Join(root, "uptime"))
	up, _, _ := strings.Cut(string(raw), " ")
	sec, err := strconv.ParseFloat(up, 64)
	if err != nil {
		return 0
	}
	return time.Duration(sec*float64(time.Second)) - time.Duration(p.start)*(time.Second/100)
}

// bootIDIn: the kernel makes a new one at each boot.
func bootIDIn(root string) string {
	raw, _ := os.ReadFile(filepath.Join(root, "sys", "kernel", "random", "boot_id"))
	return strings.TrimSpace(string(raw))
}

// livesIn: number, start time and, as long as it has one, the command line are the
// noted ones. Only for a proc that was noted in this boot.
func (p proc) livesIn(root string) bool {
	if start, ok := startOf(root, p.pid); !ok || start != p.start {
		return false
	}
	name := nameOf(cmdline(root, strconv.Itoa(p.pid)))
	return name == "" || name == p.part
}

func (p proc) killIn(root string) {
	if !p.livesIn(root) {
		return
	}
	log.Printf("vst3: %s (%d) does not end: kill", p.part, p.pid)
	_ = syscall.Kill(p.pid, syscall.SIGKILL)
}

// ── the old ones ───────────────────────────────────────────────────────────

// Marker: "boot <boot id>" first, then one line for each process that was there
// before the stop: "812 2345 Live", "830 2391 child /opt/push3/Ableton Index".
// Guard and next push-manager read them there.

const bootWord = "boot "

func markText(boot string, old []proc) string {
	text := bootWord + boot + "\n"
	for _, p := range old {
		text += fmt.Sprintln(p.pid, p.start, p.part)
	}
	return text
}

// readMark: the marker of this boot. false: of another boot, or nobody knows. Then
// its numbers are of somebody else now: never use them.
func (c *Ctl) readMark() (lines []string, ok bool) {
	raw, _ := os.ReadFile(c.marker)
	lines = strings.Split(string(raw), "\n")
	boot := c.bootID()
	return lines[1:], boot != "" && lines[0] == bootWord+boot
}

// readOld: a line that is not understood is left out.
func (c *Ctl) readOld() (old []proc) {
	lines, ok := c.readMark()
	if !ok {
		return nil
	}
	for _, line := range lines {
		f := strings.SplitN(line, " ", 3)
		if len(f) < 3 {
			continue
		}
		pid, err := strconv.Atoi(f[0])
		start, err2 := strconv.ParseUint(f[1], 10, 64)
		p := proc{pid, start, f[2]}
		if err == nil && err2 == nil && pid > 1 && (p.ours() || slices.Contains([]string{partLive, partPush, partLauncher}, p.part)) {
			old = append(old, p)
		}
	}
	return old
}

// look: the stack now. Error: not known.
func (c *Ctl) look() ([]proc, error) {
	if c.stackNow == nil {
		return nil, errors.New("no way to look")
	}
	return c.stackNow()
}

// lookNew: without the old ones.
func (c *Ctl) lookNew() ([]proc, error) {
	list, err := c.look()
	return slices.DeleteFunc(list, func(p proc) bool { return slices.Contains(c.old, p) }), err
}

// oldLeft: old ones of the stack that still live. Not the children.
func (c *Ctl) oldLeft() []proc { return c.left(false) }

func (c *Ctl) left(child bool) (left []proc) {
	for _, p := range c.old {
		if p.child() == child && c.lives(p) {
			left = append(left, p)
		}
	}
	return left
}

// noteBelow adds what is below the old ones to them. Only while they live: later
// nobody knows whose child it was.
func (c *Ctl) noteBelow() {
	for _, p := range c.below(c.old) {
		if !slices.Contains(c.old, p) {
			c.old = append(c.old, p)
		}
	}
}

// goingDown: system is shutting down. sysvinit writes its runlevel into its own
// command line, before it runs the first stop script: 0 power off, 6 reboot.
func goingDown(root string) bool {
	raw, _ := os.ReadFile(filepath.Join(root, "1", "cmdline"))
	line := strings.TrimSpace(strings.ReplaceAll(string(raw), "\x00", " "))
	return line == "init [0]" || line == "init [6]"
}
