package safestart

// hook.go -- is Push Hack's screen loaded in the Push app that runs now? Read
// from the process itself: a file only says what a start wanted.

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
)

// Hook: does the running Push app have push_hook.so?
type Hook int

const (
	HookUnknown Hook = iota // cannot be read, or Push3 starts just now
	HookGone                // no Push3 runs
	HookNo
	HookYes
)

// HookIn looks at every Push3 in proc. One with the hook: yes. One that cannot
// be read: unknown.
func HookIn(proc string) Hook {
	dirs, err := os.ReadDir(proc)
	if err != nil {
		return HookUnknown
	}
	all := HookGone
	for _, d := range dirs {
		if _, err := strconv.Atoi(d.Name()); err != nil {
			continue
		}
		switch h := hookOf(filepath.Join(proc, d.Name())); {
		case h == HookYes:
			return h
		case h == HookUnknown, all == HookUnknown:
			all = HookUnknown
		case h == HookNo:
			all = h
		}
	}
	return all
}

// hookOf: one process. HookGone: not Push3, or it ended meanwhile.
func hookOf(p string) Hook {
	comm, err1 := os.ReadFile(filepath.Join(p, "comm"))
	cmd, err2 := os.ReadFile(filepath.Join(p, "cmdline"))
	if strings.TrimSpace(string(comm)) != "Push3" && !strings.HasPrefix(string(cmd), "/opt/push3/Push3") {
		if ended(err1) || ended(err2) || err1 == nil && err2 == nil {
			return HookGone
		}
		return HookUnknown
	}
	// maps before environ. Push3 just started: hook is not mapped yet, but
	// LD_PRELOAD is there, or both are still empty.
	maps, err1 := os.ReadFile(filepath.Join(p, "maps"))
	env, err2 := os.ReadFile(filepath.Join(p, "environ"))
	switch {
	case strings.Contains(string(maps), "/push_hook.so"), strings.Contains(string(env), "/push_hook.so"):
		return HookYes
	case ended(err1) || ended(err2):
		return HookGone
	case err1 != nil || err2 != nil || len(maps) == 0 || len(env) == 0:
		return HookUnknown
	}
	return HookNo
}

func ended(err error) bool {
	return errors.Is(err, fs.ErrNotExist) || errors.Is(err, syscall.ESRCH)
}
