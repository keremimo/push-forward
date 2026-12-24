package vst3scan

// guard.go: a second process of this program that starts Live when Push Manager
// dies while Live is stopped. Nothing else starts Push Manager again, and /etc
// may not change for this. The same rules are built again in Rust, so:
//
//  1. No marker or no guard: Live is not stopped.
//  2. Guard is this program again, from /proc/self/exe: right also when an update
//     has replaced the file. Name pm-live, session of its own. It holds a lock
//     (flock) on the marker as long as it lives.
//  3. Lines on its input:  "stop N", "start N"  script with number N comes next.
//                          "done"               all is well, end.
//     Lines on its output: "ready" once, "ok" after each script line.
//  4. A script runs only after "ok". It waits at a gate for that (stack.go).
//     No "ok" for a stop: no stop. For a start: wait until "ok" or until the
//     guard is gone, then look for Live again. So never two starts at once.
//  5. Input closed, or no line for 120 s after the first script: guard takes
//     over. It waits until the last script is gone (30 s, then kills it), after a
//     stop also for the pause, and does "start Live" (start.go). From then on it
//     says no "ok".
//  6. No plugin and no setting changes later than 60 s after the stop. So the
//     guard never starts Live in the middle of a change.
//  7. Next Push Manager with a marker waits until the lock is free, then looks.

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"log"
	"os"
	"os/exec"
	"os/signal"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// GuardFlag makes this program the guard. main reads it.
const GuardFlag = "live-guard"

var (
	errNoGuard = errors.New("the guard for Live does not answer")
	errRuns    = errors.New("Live runs")
)

const notSafe = "Live could not be restarted safely, so nothing was changed. Try again."

func guardCmd() *exec.Cmd {
	cmd := exec.Command("/proc/self/exe", "-"+GuardFlag)
	cmd.Args[0] = "pm-live" // never "push-manager": scripts look for that
	return cmd
}

// ── our side ───────────────────────────────────────────────────────────────

// link to the guard.
type link struct {
	cmd   *exec.Cmd
	to    *os.File
	from  *os.File
	lines *bufio.Reader
}

// protect: marker on disk, guard ready. Only then Live may be stopped.
func (c *Ctl) protect() error {
	_, err := os.Lstat(c.marker)
	fresh := err != nil // else Live is off since a restart before: marker must stay
	if err = c.mark(); err == nil {
		err = c.startGuard()
	}
	if err != nil && fresh {
		c.unmark()
	}
	return err
}

func (c *Ctl) startGuard() error {
	if c.guardCmd == nil {
		return nil
	}
	in, to, err := os.Pipe()
	if err != nil {
		return err
	}
	defer in.Close() // else we never see that the guard is gone
	from, out, err := os.Pipe()
	if err != nil {
		to.Close()
		return err
	}
	defer out.Close()
	l := &link{cmd: c.guardCmd(), to: to, from: from, lines: bufio.NewReader(from)}
	l.cmd.Stdin, l.cmd.Stdout, l.cmd.Stderr = in, out, os.Stderr
	// Session of its own: signal to our group must not end it.
	l.cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := l.cmd.Start(); err != nil {
		to.Close()
		from.Close()
		return err
	}
	if err := l.hear("ready", c.answer); err != nil {
		_ = l.cmd.Process.Kill()
		l.end()
		return err
	}
	c.link = l
	return nil
}

// release tells the guard that all is well.
func (c *Ctl) release() {
	if l := c.link; l != nil {
		_, _ = io.WriteString(l.to, "done\n")
		l.end()
		c.link = nil
	}
}

func (l *link) end() {
	_ = l.to.Close()
	_ = l.from.Close()
	go func() { _ = l.cmd.Wait() }() // reap. Frozen guard must not hold us
}

func (l *link) hear(word string, limit time.Duration) error {
	_ = l.from.SetReadDeadline(time.Now().Add(limit))
	got, err := l.lines.ReadString('\n')
	if err != nil || strings.TrimSpace(got) != word {
		return fmt.Errorf("%w: %q %v", errNoGuard, got, err)
	}
	return nil
}

// tell gives the guard the number of the script that waits at the gate. Error:
// script must not run.
func (c *Ctl) tell(action string, pid int) error {
	l := c.link
	if l == nil {
		return nil
	}
	limit := c.answer
	if action == "start" { // it may be at work itself
		limit = c.guardWork
	}
	_, err := fmt.Fprintf(l.to, "%s %d\n", action, pid)
	if err == nil {
		err = l.hear("ok", limit)
	} else {
		err = fmt.Errorf("%w: %v", errNoGuard, err)
	}
	if err == nil || action != "start" {
		return err
	}
	// Live must come back, also with no guard. But guard may have done it
	log.Printf("vst3: %v", err)
	if c.running() {
		return errRuns
	}
	return nil
}

// ── the guard ──────────────────────────────────────────────────────────────

// Guard is all that the second process does. Gives its exit code.
func (c *Ctl) Guard(in io.Reader, out io.Writer) int {
	_ = os.WriteFile("/proc/self/comm", []byte("pm-live"), 0)
	// PIPE: answer to a Push Manager that just died would end us. TERM: killall
	// finds us by our file. Notify, not Ignore: Live would inherit that.
	signal.Notify(make(chan os.Signal, 1), syscall.SIGPIPE, syscall.SIGTERM)
	log.SetPrefix("guard: ")

	lock, err := c.lock()
	if err != nil {
		log.Printf("vst3: marker: %v", err)
		return 1
	}
	defer lock.Close()

	words := make(chan string)
	go func() {
		for s := bufio.NewScanner(in); s.Scan(); {
			words <- s.Text()
		}
		close(words)
	}()
	fmt.Fprintln(out, "ready")

	action, pid := "", 0
	var silent <-chan time.Time
	for {
		var word string
		more := false
		select {
		case word, more = <-words:
		case <-silent:
			select { // we were frozen, not Push Manager
			case word, more = <-words:
			default:
			}
		}
		if word == "done" {
			return 0
		}
		if !more {
			break
		}
		a, n, _ := strings.Cut(word, " ")
		if num, err := strconv.Atoi(n); err == nil && num > 1 && (a == "stop" || a == "start") {
			action, pid = a, num
			silent = time.After(c.silence)
			fmt.Fprintln(out, "ok")
		}
	}

	log.Printf("vst3: Push Manager is gone or hangs while it restarts Live")
	if pid > 0 {
		c.awaitScript(action, pid)
	}
	if action == "stop" {
		time.Sleep(c.pause) // killed Live needs a moment, it would count as "runs"
	}
	if err := c.start(); err != nil {
		log.Printf("vst3: %v", err)
		return 1
	}
	log.Printf("vst3: Live runs")
	return 0
}

// awaitScript waits until the last script is gone, c.limit at most.
func (c *Ctl) awaitScript(action string, pid int) {
	for end := time.Now().Add(c.limit); time.Now().Before(end); time.Sleep(c.limit / 300) {
		// its path too: number may belong to somebody else by now
		if !slices.Contains(cmdline("/proc", strconv.Itoa(pid)), c.script) {
			return
		}
	}
	log.Printf("vst3: push3 %s hangs", action)
	kill(action, pid)
}

// lock takes the marker. Error: another guard has it.
func (c *Ctl) lock() (*os.File, error) {
	f, err := os.Open(c.marker)
	if err != nil {
		return nil, err
	}
	if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		f.Close()
		return nil, err
	}
	return f, nil
}

// awaitGuard: guard of a Push Manager that died may be at work. Until it is
// gone, c.guardWork at most.
func (c *Ctl) awaitGuard() {
	for end := time.Now().Add(c.guardWork); time.Now().Before(end); time.Sleep(c.guardWork / 1800) {
		f, err := c.lock()
		if err == nil {
			f.Close()
			return
		}
		if !errors.Is(err, syscall.EWOULDBLOCK) { // marker gone too: guard did it
			return
		}
	}
	log.Printf("vst3: the guard hangs")
}
