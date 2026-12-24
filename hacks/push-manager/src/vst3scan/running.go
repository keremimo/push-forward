package vst3scan

// running.go: does Live run? By its command line, not by the name of the
// process: that is "MainThread".

import (
	"errors"
	"os"
	"path"
	"path/filepath"
	"strconv"
	"strings"
)

// isLive: Live, or what starts it: the Push app and its launcher. Exact. A
// look at one of these files with tail, vi or ls is not Live.
func isLive(args []string) bool {
	if len(args) == 0 {
		return false
	}
	switch args[0] {
	case "/opt/push3/Live", "/opt/push3/Push3":
		return true
	}
	if len(args) < 2 || !strings.Contains(strings.ToLower(path.Base(args[0])), "python") {
		return false
	}
	name := path.Base(args[1])
	return name == "push3-launcher.pyc" || name == "push3-launcher.py"
}

// cmdline of a process. None: it is gone, or dead and not yet reaped.
func cmdline(proc string, pid string) []string {
	raw, err := os.ReadFile(filepath.Join(proc, pid, "cmdline"))
	if err != nil || len(raw) == 0 {
		return nil
	}
	return strings.Split(strings.TrimSuffix(string(raw), "\x00"), "\x00")
}

// liveRuns looks at all processes. Error: a look is not possible. Then nobody
// knows, and the caller must take the safe side.
func liveRuns(proc string) (bool, error) {
	list, err := os.ReadDir(proc)
	if err != nil {
		return false, err
	}
	seen := false
	for _, e := range list {
		if _, err := strconv.Atoi(e.Name()); err != nil {
			continue
		}
		args := cmdline(proc, e.Name())
		if isLive(args) {
			return true, nil
		}
		seen = seen || args != nil
	}
	if !seen { // we run, so there is one at least
		return false, errors.New("no process can be seen")
	}
	return false, nil
}
