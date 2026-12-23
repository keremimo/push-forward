// One changing action at a time: Push Manager runs `push-catalog -suspend`
// beside the daemon, and two runs at once lose updates of enabled-hacks.
package main

import (
	"errors"
	"fmt"
	"io"
	"log"
	"os"
	"path/filepath"
	"syscall"
	"time"
)

var errBusy = errors.New("Something else is running in Push Catalog.")

// How long an action waits for another one. Var for tests.
var lockWait = 5 * time.Second

// exitBusy: exit code of a one-shot flag that found the lock taken
// (EX_TEMPFAIL), so Push Manager can tell it from a failure.
const exitBusy = 75

// Commands of push-catalog.sh that change something. The rest only read.
var changes = map[string]bool{
	"install": true, "remove": true, "disable": true, "enable": true,
	"repair": true, "suspend": true, "resume": true, "remember": true,
}

// lockStore takes the lock, waiting up to wait. flock: gone with the process.
// Go opens files close-on-exec, so no hack the script starts keeps it.
func lockStore(wait time.Duration) (unlock func(), err error) {
	dir := os.Getenv("PUSH_HACK_DIR") // as in push-catalog.sh
	if dir == "" {
		dir = "/data/push-hack"
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, err
	}
	path := filepath.Join(dir, "push-catalog.lock")
	f, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR, 0o644)
	if err != nil {
		// read-only /data: flock works on a read-only file too, so -resume
		// and -repair still run.
		ro, roErr := os.Open(path)
		if roErr != nil {
			return nil, err
		}
		f = ro
	}
	for end := time.Now().Add(wait); ; time.Sleep(50 * time.Millisecond) {
		err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
		if err == nil {
			return func() { f.Close() }, nil
		}
		if err != syscall.EWOULDBLOCK && err != syscall.EINTR {
			f.Close()
			return nil, fmt.Errorf("lock %s: %w", f.Name(), err)
		}
		if !time.Now().Before(end) {
			f.Close()
			return nil, errBusy
		}
	}
}

// runOnce: a one-shot flag (-repair, -suspend, -resume). Returns the exit code.
func runOnce(verb string, stdout, stderr io.Writer) int {
	out, err := runStore("", verb)
	fmt.Fprint(stdout, out)
	switch {
	case errors.Is(err, errBusy):
		fmt.Fprintln(stderr, err)
		return exitBusy
	case err != nil:
		log.Printf("%s: %v", verb, err)
		return 1
	}
	return 0
}

// remember at daemon start: no list of hacks that are on yet: make it now,
// before a system update can. Lock taken: skip, the next start does it.
func remember(registry string, logf func(string, ...any)) {
	unlock, err := lockStore(0)
	if errors.Is(err, errBusy) {
		return
	}
	if err != nil {
		logf("remember: %v", err)
		return
	}
	defer unlock()
	if out, err := runScript(registry, "remember"); err != nil {
		logf("remember: %v: %s", err, out)
	}
}
