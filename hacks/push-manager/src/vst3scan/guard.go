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
//     Lines on its output: "ready" once, "ok" after each script line, "mine"
//     when it takes over.
//  4. A script runs only after "ok". It waits at a gate for that (stack.go).
//     No "ok" for a stop in 2 s: no stop. For a start: "mine" = wait until the
//     guard is gone, then look for Live again. So never two starts at once.
//     No answer in 30 s = it is frozen, go on without it.
//  5. Input closed, or no line for 180 s after the first script: guard takes
//     over. From then on it says no "ok".
//     No script yet: nobody stopped Live. The old stack runs (16 a.): marker goes,
//     end. None of the ones we wrote down lives: start (9). Else: leave all as it is,
//     with the marker.
//     A script was told: wait until the last one is gone (30 s, then kill it), do 8
//     and the pause after a stop, then start (9).
//  6. Changes begin after 8 and end 60 s later. So the guard never starts Live in
//     the middle of a change.
//  7. Next Push Manager with a marker waits until the lock is free, then looks.
//
// Stop and start (start.go), the same for Push Manager and guard:
//
//  8. What the stop script says does not count. Before the stop we write down all
//     processes of the old stack (Live, Push3, launcher), and their children (12).
//     After it we look 5 times a second until none of the stack is there, 30 s at
//     most. Then we kill (13) the ones we wrote down that still live, once: 5 s for
//     them to end, and 5 s more until none of the stack is there, so 10 s at most.
//     Still something: no change at all, the marker stays, and we look for 5 min more
//     before the start. Pause: 5 s between the end of the last old one and
//     the start, whoever does it and however long the end took. We gave up waiting:
//     always make the pause right before the start, also when nobody is left by then.
//  9. Start only when the old ones are gone. Three tries. Done = a new Live (not
//     the launcher, not an old one) is there, and the same one 3 s later. Launcher
//     there but no Live: wait, 60 s at most, then give up: push3 starts no second
//     one. No launcher and no Live for 5 s: next try, and before it a Push3 that is
//     left alone is killed, with its children.
// 10. Live gets what a boot gives (boot.go): nice 0, no ignored signal, limits of
//     init, umask 022, folder /, a session of its own, environment of the boot.
// 11. System goes down (init is "init [0]" or "init [6]"): no start. The marker
//     stays, the next boot starts Live.
//
// Who is an old one, and who may be killed (running.go). Never a kill on a guess:
//
// 12. Marker, written before the stop:
//         boot 0f1e...-...                          /proc/sys/kernel/random/boot_id
//         812 2345 Live                             number, start time (field 22 of
//         830 2391 child /opt/push3/Ableton Index   stat), what it is
//     What it is: Live, Push3, launcher, or "child " and the first word of its
//     command line. A child has one of the old ones above it (parent of parent...)
//     while that one lives, and is a program in /opt/push3/. All others below them are
//     not written down and never killed by us: wineserver, helpers of plugins. Never
//     one that only has the same name.
//     We look for children twice: before the stop, and right before a kill (13). A new
//     Live or Push3 below an old one that lives is an old one from the second look on,
//     as "Live" or "Push3": the old launcher made it.
//     Boot id cannot be read: no marker, so no stop (1). The marker has no boot id,
//     or the one of another boot: it still says "Live was stopped", but its other
//     lines do not count. Nobody is an old one then, nobody is killed for it.
// 13. An old one lives = the number is there, with the same start time, and its
//     command line, if it still has one, is what we wrote down. Look at that right
//     before each kill -9 too. Order: look for children once more, launcher first (it
//     would start Live again), then the others, then the children.
// 14. Children do not count for "Live is gone" and nobody waits for them. When the
//     old stack is gone, by itself or by us, those we wrote down that still live get
//     the kill -9: a good push3 stop ends them too.
// 15. We gave up (9), and Live comes later: each time somebody asks for the state, and
//     no restart runs, look again. A new Live that runs for 3 s or more: message and
//     marker go.
// 16. Next Push Manager with a marker (7).
//     Marker of this boot, or the system runs for 90 s: wait 10 s (an old version has
//     no guard, its stop may still run). Then look until those we WROTE DOWN are gone
//     (Live, Push3, launcher), 30 s at most. Not "none of the stack" as in 8: a new
//     one may run already, and must stay.
//     Then, gone or not: a stop script may still hang since Push Manager died, and
//     would end Live later. Kill each process whose arguments are exactly a shell
//     (sh, bash, dash, ash), its options, /etc/init.d/push3, stop. With its group, if
//     it leads one. No other program, no "start", no "restart".
//     Gone: pause, then start (9), and that starts nothing if a new Live or launcher is
//     there. Not gone: look 5 s more, the last kill of the script may still work. Then:
//       a. The launcher we wrote down lives, and any Live runs, the old one or a new
//          one (Live crashed, the launcher made another): never stopped. Marker goes,
//          nothing else. No launcher written down: the old Live must live.
//       b. Launcher gone, old Live there: a stop began. Launcher there, no Live at all:
//          there is nothing to lose. Both, and all else: kill (13), pause, start.
//     Not solved: launcher and Live got a kill from the script, the script is gone, and
//     both need more than 45 s to end. That looks like a.
//     Marker of another boot and less than 90 s: the system starts Live itself. Wait
//     for the first of its processes, 90 s of uptime at most, then 9.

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
	errMine    = fmt.Errorf("%w: it starts Live itself", errNoGuard)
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
	if c.old, err = c.look(); err != nil {
		log.Printf("vst3: %v", err)
	} else {
		c.noteBelow()
	}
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
	if got == "mine\n" {
		return errMine
	}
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
	if action == "start" {
		limit = c.frozen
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
	log.Printf("vst3: %v", err)
	if errors.Is(err, errMine) { // until it is gone
		_ = l.from.SetReadDeadline(time.Now().Add(c.guardWork))
		_, _ = io.Copy(io.Discard, l.lines)
	}
	// Live must come back, also with no guard. But guard may have done it
	if there, _ := c.lookNew(); has(there, partLive) || has(there, partLauncher) {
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
	c.old = c.readOld()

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
	fmt.Fprintln(out, "mine")
	begin := c.start
	if pid == 0 {
		begin = c.notStopped
	} else {
		c.awaitScript(action, pid)
	}
	if action == "stop" && c.awaitGone(true) {
		time.Sleep(c.pause)
	}
	if err := begin(); err != nil {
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

// Guarded: somebody who had Live stopped is gone, and its guard may be at work: the marker is
// younger than this, or a guard has it. Only looks. Not while a restart runs: a new guard could
// meet our look at the lock.
func (c *Ctl) Guarded(young time.Duration) bool {
	st, err := os.Stat(c.marker)
	if err != nil {
		return false
	}
	if age := time.Since(st.ModTime()); age >= 0 && age < young { // below 0: the clock was changed
		return true
	}
	f, err := c.lock()
	if err == nil {
		f.Close()
	}
	return errors.Is(err, syscall.EWOULDBLOCK)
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
