package vst3scan

// boot.go: Live gets what a boot gives it, not what we have. Else all of Live
// stays at nice 19 until the next boot, and at SIGINT ignored: our service script
// starts us with "nice -n 19 ... &". Seen on a Push 3, 2026-12-24.

import (
	"fmt"
	"log"
	"os"
	"os/signal"
	"slices"
	"strings"
	"syscall"
)

// bootEnv: our own environment is from the boot when RUNLEVEL is in it, init gives
// that. Else somebody started us from a login: then what init itself has.
func bootEnv(ours []string) []string {
	if slices.ContainsFunc(ours, func(s string) bool { return strings.HasPrefix(s, "RUNLEVEL=") }) {
		return ours
	}
	return []string{"PATH=/sbin:/usr/sbin:/bin:/usr/bin", "HOME=/", "SHELL=/bin/sh", "TERM=linux"}
}

var ignoredNow = make(chan os.Signal, 1)

// defaultSignals: a signal that is ignored stays ignored in all children. One that
// is caught is a default one in them. So catch them, and do nothing.
func defaultSignals() {
	for n := syscall.Signal(1); n < 65; n++ {
		if signal.Ignored(n) {
			signal.Notify(ignoredNow, n)
		}
	}
}

// asBoot sets nice, out-of-memory value and limits of a script that waits at the
// gate. Trouble: only told, Live is more important.
func asBoot(pid int) {
	if err := syscall.Setpriority(syscall.PRIO_PROCESS, pid, 0); err != nil {
		log.Printf("vst3: Live stays at low priority: %v", err)
	}
	_ = os.WriteFile(fmt.Sprintf("/proc/%d/oom_score_adj", pid), []byte("0"), 0)
	limitsOfInit(pid)
}
