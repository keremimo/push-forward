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
)

// Parts of the stack that push3 starts.
const (
	partLive     = "Live"
	partPush     = "Push3"
	partLauncher = "launcher" // starts the two others, and starts them again
)

// proc is one process. start: field 22 of its stat. Number alone is not enough,
// it is used again.
type proc struct {
	pid   int
	start uint64
	part  string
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
	raw, err := os.ReadFile(filepath.Join(root, strconv.Itoa(pid), "stat"))
	if err != nil {
		return 0, false
	}
	// name can have spaces and brackets in it: count from the last ")"
	f := strings.Fields(string(raw)[strings.LastIndexByte(string(raw), ')')+1:])
	if len(f) < 20 {
		return 0, false
	}
	threads, _ := strconv.Atoi(f[17]) // field 20
	if f[0] == "X" || f[0] == "Z" && threads <= 1 {
		return 0, false
	}
	start, err := strconv.ParseUint(f[19], 10, 64) // field 22
	return start, err == nil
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

func (p proc) livesIn(root string) bool {
	start, ok := startOf(root, p.pid)
	return ok && start == p.start
}

func (p proc) killIn(root string) {
	if !p.livesIn(root) {
		return
	}
	log.Printf("vst3: %s (%d) does not end: kill", p.part, p.pid)
	_ = syscall.Kill(p.pid, syscall.SIGKILL)
}

// ── the old ones ───────────────────────────────────────────────────────────

// Marker has one line for each process seen before the stop: "812 2345 Live".
// Guard and next push-manager read them there.

func oldText(old []proc) string {
	text := ""
	for _, p := range old {
		text += fmt.Sprintln(p.pid, p.start, p.part)
	}
	return text
}

// readOld: a line that is not understood is left out.
func (c *Ctl) readOld() (old []proc) {
	raw, _ := os.ReadFile(c.marker)
	for _, line := range strings.Split(string(raw), "\n") {
		var p proc
		if n, _ := fmt.Sscan(line, &p.pid, &p.start, &p.part); n == 3 && p.pid > 1 {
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

// oldLeft: old ones that still live.
func (c *Ctl) oldLeft() (left []proc) {
	for _, p := range c.old {
		if c.lives(p) {
			left = append(left, p)
		}
	}
	return left
}

// goingDown: system is shutting down. sysvinit writes its runlevel into its own
// command line, before it runs the first stop script: 0 power off, 6 reboot.
func goingDown(root string) bool {
	raw, _ := os.ReadFile(filepath.Join(root, "1", "cmdline"))
	line := strings.TrimSpace(strings.ReplaceAll(string(raw), "\x00", " "))
	return line == "init [0]" || line == "init [6]"
}
