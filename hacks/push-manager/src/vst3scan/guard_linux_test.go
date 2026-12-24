package vst3scan

// Real processes: a Push Manager that gets killed, the guard, and scripts that
// hang. Only what this test started itself gets a signal, by its number. On a
// Mac: make -C hacks/push-manager test-live (Docker).

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

const dirEnv = "PUSH_TEST_LIVE"

// Made-up /etc/init.d/push3. Live is the file "live" with the number of its start
// script. The test puts files there that make the script hold, fail once, or leave a
// child with the output open. late-stop: seconds that Live needs to end.
const push3Script = `#!/bin/sh
was="$(pwd)"
cd "$(dirname "$0")" || exit 9
echo "$1" >>calls
[ ! -e "child-$1" ] || sleep 4 &
while [ -e "hold-$1" ]; do sleep 0.02; done
[ ! -e "look-$1" ] || {
    env | sort | grep -v '^_='; echo "folder $was"; echo "umask $(umask)"; echo "nice $(nice)"
    echo "oom $(cat /proc/$$/oom_score_adj)"; [ "$(cut -d' ' -f6 /proc/$$/stat)" != $$ ] || echo "own session"
    grep -E '^Sig(Ign|Blk)' /proc/self/status; ls /proc/$$/fd | wc -l; cat /proc/$$/limits; } >"look-$1"
[ ! -e "fail-$1" ] || { rm "fail-$1"; echo "no way"; exit 1; }
case $1 in
    stop) if [ -e late-stop ]; then { sleep "$(cat late-stop)"; rm -f live; } & else rm -f live; fi ;;
    start) [ ! -e live ] || { echo two >>twice; exit 1; }; echo $$ >live
        [ ! -e linger-start ] || { sleep 5 & echo $! >livepid; while sleep 0.05; do :; done; } ;;
esac
`

func pushCtl(dir string) *Ctl {
	c := New()
	c.configRoot, c.backupPath, c.pluginDir = dir+"/config", dir+"/backup/bak", dir
	c.marker, c.script = dir+"/plugins/live-stopped", dir+"/push3"
	live := func() (p proc) {
		raw, _ := os.ReadFile(dir + "/live")
		if n, _ := strconv.Atoi(strings.TrimSpace(string(raw))); n > 0 {
			p = proc{n, 1, partLive}
		}
		return p
	}
	c.stackNow = func() ([]proc, error) {
		if p := live(); p.pid > 0 {
			return []proc{p}, nil
		}
		return nil, nil
	}
	c.lives = func(p proc) bool { return live() == p }
	c.kill = func(p proc) {
		if live() == p {
			_ = os.WriteFile(dir+"/killed", nil, 0o644)
			_ = os.Remove(dir + "/live")
		}
	}
	c.pause, c.retry, c.settle, c.tick = 200*time.Millisecond, 100*time.Millisecond, 50*time.Millisecond, 100*time.Millisecond
	c.limit, c.changes, c.frozen, c.silence, c.guardWork = time.Second, 1500*time.Millisecond, 400*time.Millisecond, 7*time.Second, 20*time.Second
	return c
}

func TestMain(m *testing.M) {
	dir := os.Getenv(dirEnv)
	switch {
	case len(os.Args) > 1 && os.Args[1] == "-"+GuardFlag:
		os.Exit(pushCtl(dir).Guard(os.Stdin, os.Stdout))
	case len(os.Args) > 1 && os.Args[1] == "manager": // Push Manager, for one restart
		err := pushCtl(dir).restart(func(context.Context) error {
			p := made(dir)
			p.put("working", "")
			for exists(dir + "/hold-work") {
				time.Sleep(10 * time.Millisecond)
			}
			return nil
		})
		made(dir).put("ended", fmt.Sprint(err))
		os.Exit(0)
	}
	os.Exit(m.Run())
}

type madePush struct {
	t   *testing.T
	dir string
}

func made(dir string) *madePush { return &madePush{dir: dir} }

func (p *madePush) path(name string) string { return filepath.Join(p.dir, name) }
func (p *madePush) has(name string) bool    { return exists(p.path(name)) }
func (p *madePush) put(name, text string)   { _ = os.WriteFile(p.path(name), []byte(text), 0o644) }
func (p *madePush) drop(name string)        { _ = os.Remove(p.path(name)) }
func (p *madePush) calls() []string {
	data, _ := os.ReadFile(p.path("calls"))
	return strings.Fields(string(data))
}

func newMadePush(t *testing.T) *madePush {
	p := &madePush{t, t.TempDir()}
	p.put("push3", push3Script)
	if err := os.Chmod(p.path("push3"), 0o755); err != nil {
		t.Fatal(err)
	}
	p.put("live", "4999999") // no real number: a script of the test can get a small one
	t.Setenv(dirEnv, p.dir)
	t.Cleanup(func() { // scripts that hold
		for _, a := range []string{"stop", "start", "work"} {
			p.drop("hold-" + a)
		}
	})
	return p
}

// manager starts a Push Manager that restarts Live at once.
func (p *madePush) manager() *exec.Cmd {
	cmd := exec.Command("/proc/self/exe", "manager")
	cmd.Stderr = os.Stderr
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	if err := cmd.Start(); err != nil {
		p.t.Fatal(err)
	}
	p.t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	return cmd
}

func (p *madePush) until(what string, limit time.Duration, ok func() bool) time.Duration {
	p.t.Helper()
	begin := time.Now()
	for !ok() {
		if time.Since(begin) > limit {
			p.t.Fatalf("not in %v: %s. Calls %v, marker %v, Live %v", limit, what, p.calls(), p.has("plugins/live-stopped"), p.has("live"))
		}
		time.Sleep(5 * time.Millisecond)
	}
	return time.Since(begin)
}

// guards of this Push, by our folder in their environment.
func (p *madePush) guards() (pids []int) {
	files, _ := filepath.Glob("/proc/[0-9]*/environ")
	for _, f := range files {
		env, _ := os.ReadFile(f)
		pid := strings.Split(f, "/")[2]
		if slices.Contains(strings.Split(string(env), "\x00"), dirEnv+"="+p.dir) && slices.Contains(cmdline("/proc", pid), "-"+GuardFlag) {
			n, _ := strconv.Atoi(pid)
			pids = append(pids, n)
		}
	}
	return pids
}

func (p *madePush) signal(pid int, sig syscall.Signal) {
	p.t.Helper()
	if err := syscall.Kill(pid, sig); err != nil {
		p.t.Fatalf("%d: %v", pid, err)
	}
}

// back: Live runs, marker and guard are gone, and Live was never started twice.
func (p *madePush) back(starts int) {
	p.t.Helper()
	p.until("Live is back", 15*time.Second, func() bool {
		return p.has("live") && !p.has("plugins/live-stopped") && len(p.guards()) == 0
	})
	time.Sleep(300 * time.Millisecond)
	n := 0
	for _, a := range p.calls() {
		if a == "start" {
			n++
		}
	}
	if n != starts || p.has("twice") || !p.has("live") {
		p.t.Errorf("calls %v, twice %v", p.calls(), p.has("twice"))
	}
}

// Push Manager is killed at each point of a restart.
func TestGuardStartsLive(t *testing.T) {
	for name, c := range map[string]struct {
		files  []string // before the restart
		when   string   // file or "calls start": moment of the kill
		drop   string   // after the kill, a bit later
		starts int
	}{
		"in the stop script":     {[]string{"hold-stop"}, "calls stop", "hold-stop", 1},
		"stop script hangs":      {[]string{"hold-stop"}, "calls stop", "", 1},
		"while plugins change":   {[]string{"hold-work"}, "working", "", 1},
		"in the start script":    {[]string{"hold-start"}, "calls start", "hold-start", 1},
		"Live dies slowly":       {[]string{"late-stop 1.5", "hold-stop"}, "calls stop", "hold-stop", 1},
		"Live does not die":      {[]string{"late-stop 60", "hold-stop"}, "calls stop", "hold-stop", 1},
		"between two tries":      {[]string{"fail-start"}, "calls start", "", 2},
		"two kills of the group": {[]string{"hold-work"}, "working", "", 1},
	} {
		t.Run(name, func(t *testing.T) {
			p := newMadePush(t)
			for _, f := range c.files {
				f, text, _ := strings.Cut(f, " ")
				p.put(f, text)
			}
			m := p.manager()
			p.until(c.when, 10*time.Second, func() bool {
				if a, ok := strings.CutPrefix(c.when, "calls "); ok {
					return slices.Contains(p.calls(), a)
				}
				return p.has(c.when)
			})
			if !p.has("plugins/live-stopped") || len(p.guards()) != 1 {
				t.Fatalf("marker %v, guards %v", p.has("plugins/live-stopped"), p.guards())
			}
			if name == "two kills of the group" {
				p.signal(-m.Process.Pid, syscall.SIGTERM)
				_ = syscall.Kill(-m.Process.Pid, syscall.SIGKILL)
			}
			_ = m.Process.Kill()
			_ = m.Wait()
			if c.drop != "" {
				time.Sleep(300 * time.Millisecond)
				p.drop(c.drop)
			}
			p.back(c.starts)
			if p.has("killed") != (name == "stop script hangs" || name == "Live does not die") {
				t.Errorf("killed %v", p.has("killed"))
			}
		})
	}
}

// All went well: guard goes at once and starts nothing.
func TestGuardIsDone(t *testing.T) {
	p := newMadePush(t)
	c := pushCtl(p.dir)
	if err := c.protect(); err != nil {
		t.Fatal(err)
	}
	pid := c.link.cmd.Process.Pid
	if name, _ := os.ReadFile(fmt.Sprintf("/proc/%d/comm", pid)); strings.TrimSpace(string(name)) != "pm-live" {
		t.Errorf("name %q", name)
	}
	if args := cmdline("/proc", strconv.Itoa(pid)); strings.Contains(strings.Join(args, " "), "push-manager") || args[0] != "pm-live" {
		t.Errorf("%q", args)
	}
	c.release()
	if d := p.until("guard is gone", time.Second, func() bool { return len(p.guards()) == 0 }); d > 100*time.Millisecond {
		t.Errorf("after %v", d)
	}
	if err := c.restart(); err != nil {
		t.Fatal(err)
	}
	p.back(1)
	if c := p.calls(); !slices.Equal(c, []string{"stop", "start"}) {
		t.Errorf("%v", c)
	}
}

func TestNoGuardNoStop(t *testing.T) {
	for name, cmd := range map[string]func() *exec.Cmd{
		"no program":     func() *exec.Cmd { return exec.Command("/no/such/program") },
		"ends at once":   func() *exec.Cmd { return exec.Command("true") },
		"says nothing":   func() *exec.Cmd { return exec.Command("sleep", "20") },
		"says nonsense":  func() *exec.Cmd { return exec.Command("echo", "hello") },
		"goes after yes": func() *exec.Cmd { return exec.Command("echo", "ready") },
		"no more words":  func() *exec.Cmd { return exec.Command("sh", "-c", "echo ready; exec sleep 20") },
	} {
		p := newMadePush(t)
		c := pushCtl(p.dir)
		c.guardCmd, c.answer = cmd, 300*time.Millisecond
		if err := c.restart(func(context.Context) error { t.Errorf("%s: work done", name); return nil }); err == nil {
			t.Errorf("%s: no error", name)
		}
		if len(p.calls()) != 0 || c.StartError() != notSafe || p.has("plugins/live-stopped") || c.link != nil {
			t.Errorf("%s: calls %v, page %q, marker %v", name, p.calls(), c.StartError(), p.has("plugins/live-stopped"))
		}
	}
	// another guard is there
	p := newMadePush(t)
	c := pushCtl(p.dir)
	if err := c.mark(); err != nil {
		t.Fatal(err)
	}
	f, err := c.lock()
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	if err := c.restart(); err == nil || len(p.calls()) != 0 || !p.has("plugins/live-stopped") {
		t.Errorf("%v, calls %v", err, p.calls())
	}
}

// Guard is killed: Push Manager starts Live itself. Nobody else does.
func TestGuardIsKilled(t *testing.T) {
	p := newMadePush(t)
	p.put("hold-work", "")
	p.manager()
	p.until("work", 10*time.Second, func() bool { return p.has("working") })
	p.signal(p.guards()[0], syscall.SIGTERM) // killall finds it by its file
	time.Sleep(200 * time.Millisecond)
	if len(p.guards()) != 1 {
		t.Fatal("TERM ends the guard")
	}
	p.signal(p.guards()[0], syscall.SIGKILL)
	p.drop("hold-work")
	p.back(1)
	p.until("end", 5*time.Second, func() bool { return p.has("ended") })
}

// Push Manager hangs: guard starts Live. Push Manager wakes up and starts no second one.
func TestManagerHangs(t *testing.T) {
	p := newMadePush(t)
	p.put("hold-work", "")
	m := p.manager()
	p.until("work", 10*time.Second, func() bool { return p.has("working") })
	p.signal(m.Process.Pid, syscall.SIGSTOP)
	p.back(1)
	p.signal(m.Process.Pid, syscall.SIGCONT)
	p.drop("hold-work")
	p.until("end", 5*time.Second, func() bool { return p.has("ended") })
	p.back(1)
}

// It wakes up while the guard starts Live: it must wait for the guard.
func TestNeverTwoStarters(t *testing.T) {
	p := newMadePush(t)
	p.put("hold-work", "")
	p.put("hold-start", "")
	m := p.manager()
	p.until("work", 10*time.Second, func() bool { return p.has("working") })
	p.signal(m.Process.Pid, syscall.SIGSTOP)
	p.until("guard starts Live", 10*time.Second, func() bool { return slices.Contains(p.calls(), "start") })
	p.drop("hold-work")
	p.signal(m.Process.Pid, syscall.SIGCONT)
	time.Sleep(700 * time.Millisecond) // longer than for a frozen guard: this one says that it is at work
	if n := len(p.calls()); n != 2 {
		t.Fatalf("calls %v", p.calls())
	}
	p.drop("hold-start")
	p.back(1)
	p.until("end", 5*time.Second, func() bool { return p.has("ended") })
}

// Push Manager dies before the first script: Live was not stopped, so it is left
// alone. It was off since before: it is started.
func TestDiesBeforeStop(t *testing.T) {
	for name, starts := range map[string]int{"runs": 0, "off": 1} {
		p := newMadePush(t)
		if name == "off" {
			p.drop("live")
		}
		c := pushCtl(p.dir)
		if err := c.protect(); err != nil {
			t.Fatal(err)
		}
		_ = c.link.to.Close()
		p.until("end", 5*time.Second, func() bool { return len(p.guards()) == 0 })
		_ = c.link.cmd.Wait()
		p.back(starts)
		if p.has("killed") || len(p.calls()) != starts {
			t.Errorf("Live %s: calls %v, killed %v", name, p.calls(), p.has("killed"))
		}
	}
}

// Push Manager dies before it hears the answer: writing that must not end the guard.
func TestGuardAnswersNobody(t *testing.T) {
	p := newMadePush(t)
	c := pushCtl(p.dir)
	if err := c.mark(); err != nil {
		t.Fatal(err)
	}
	c.old, _ = c.look()
	if err := errors.Join(c.mark(), c.startGuard()); err != nil {
		t.Fatal(err)
	}
	l := c.link
	_ = l.from.Close()
	p.drop("live")
	fmt.Fprintln(l.to, "stop 4000000")
	time.Sleep(50 * time.Millisecond)
	_ = l.to.Close()
	defer l.cmd.Wait()
	p.back(1)
}

// The next Push Manager waits for a guard that is still at work.
func TestGuardFromBefore(t *testing.T) {
	p := newMadePush(t)
	p.put("hold-start", "")
	m := p.manager()
	p.until("start", 10*time.Second, func() bool { return slices.Contains(p.calls(), "start") })
	_ = m.Process.Kill()
	_ = m.Wait()
	c := pushCtl(p.dir)
	done := make(chan bool)
	go func() { c.Recover(time.Hour); close(done) }()
	time.Sleep(200 * time.Millisecond)
	if !c.Busy() {
		t.Error("does not wait")
	}
	p.drop("hold-start")
	<-done
	p.back(1)
}

// Script hangs, or leaves a child that keeps the output open.
func TestStackHangs(t *testing.T) {
	for name, c := range map[string]struct {
		file, drop, page string
		calls            []string
	}{
		"stop hangs":        {"hold-stop", "", "", []string{"stop", "start"}},
		"start hangs once":  {"hold-start", "start", "", []string{"stop", "start", "start"}},
		"child of stop":     {"child-stop", "", "", []string{"stop", "start"}},
		"child of start":    {"child-start", "", "", []string{"stop", "start"}},
		"start says no":     {"fail-start", "", "", []string{"stop", "start", "start"}},
		"nothing of it all": {"nothing", "", "", []string{"stop", "start"}},
	} {
		t.Run(name, func(t *testing.T) {
			p := newMadePush(t)
			p.put(c.file, "")
			ctl := pushCtl(p.dir)
			if c.drop != "" { // the first one is killed by then
				go func() { time.Sleep(1700 * time.Millisecond); p.drop(c.file) }()
			}
			begin := time.Now()
			_ = ctl.restart()
			most := 3500 * time.Millisecond
			if c.file == "hold-stop" { // and the time until the old one is killed
				most += 3 * time.Second
			}
			if strings.HasPrefix(name, "child") { // nobody waits for it, not even until the limit
				most = ctl.limit + 500*time.Millisecond
			}
			if d := time.Since(begin); d > most {
				t.Errorf("took %v", d)
			}
			p.back(len(c.calls) - 1)
			if !slices.Equal(p.calls(), c.calls) || ctl.StartError() != c.page {
				t.Errorf("calls %v, page %q", p.calls(), ctl.StartError())
			}
		})
	}
	// start hangs, but Live runs, from its group: only the script is ended
	p := newMadePush(t)
	p.put("linger-start", "")
	ctl := pushCtl(p.dir)
	if err := ctl.restart(); err != nil {
		t.Error(err)
	}
	p.back(1)
	pid, _ := os.ReadFile(p.path("livepid"))
	if args := cmdline("/proc", strings.TrimSpace(string(pid))); len(pid) == 0 || args == nil {
		t.Errorf("Live was ended with the script: %q", args)
	}
	// all starts hang: said, and the marker stays for the next start of ours
	p = newMadePush(t)
	p.put("hold-start", "")
	ctl = pushCtl(p.dir)
	_ = ctl.restart()
	if !strings.HasPrefix(ctl.StartError(), "Live could not be started again: push3 start: no end after 1s") || len(p.calls()) != 4 || !p.has("plugins/live-stopped") {
		t.Errorf("page %q, calls %v", ctl.StartError(), p.calls())
	}
	p.until("no guard", time.Second, func() bool { return len(p.guards()) == 0 })
}

// The next Push Manager reads in the marker who was there: a Live that dies slowly
// is not "Live runs". The one before died, and so did its guard.
func TestBothKilled(t *testing.T) {
	p := newMadePush(t)
	p.put("late-stop", "2")
	p.put("hold-stop", "")
	m := p.manager()
	p.until("stop", 10*time.Second, func() bool { return slices.Contains(p.calls(), "stop") })
	p.signal(p.guards()[0], syscall.SIGKILL)
	_ = m.Process.Kill()
	_ = m.Wait()
	p.drop("hold-stop")
	pushCtl(p.dir).Recover(time.Hour)
	p.back(1)
}

// Both die while the stop script hangs. It must not end Live after the next Push
// Manager has said that all is well.
func TestBothKilledStopHangs(t *testing.T) {
	p := newMadePush(t)
	p.put("hold-stop", "")
	m := p.manager()
	p.until("stop", 10*time.Second, func() bool { return slices.Contains(p.calls(), "stop") })
	p.signal(p.guards()[0], syscall.SIGKILL)
	_ = m.Process.Kill()
	_ = m.Wait()
	pushCtl(p.dir).Recover(time.Hour)
	p.drop("hold-stop")
	time.Sleep(500 * time.Millisecond)
	if !p.has("live") || p.has("plugins/live-stopped") || !slices.Equal(p.calls(), []string{"stop"}) {
		t.Errorf("live %v, marker %v, calls %v", p.has("live"), p.has("plugins/live-stopped"), p.calls())
	}
}

// Live must find what a boot gives, whoever starts it. Push Manager itself runs at
// nice 19 with SIGINT ignored, as its service script starts it.
func TestSameSurroundings(t *testing.T) {
	root := os.Getenv("PUSH_TEST_ROOT") != "" // only root can go back from nice 19
	look := func(kill bool, env ...string) string {
		p := newMadePush(t)
		p.put("look-start", "")
		p.put("hold-work", "")
		me, _ := os.Executable()
		cmd := exec.Command("sh", "-c", `trap "" INT; umask 077; ulimit -c 7; echo 300 >/proc/self/oom_score_adj; exec nice -n 19 "$0" manager`, me)
		cmd.Env = append([]string{dirEnv + "=" + p.dir, "PATH=" + os.Getenv("PATH"), "HOME=/root", "SSH_TTY=x"}, env...)
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		p.until("work", 10*time.Second, func() bool { return p.has("working") })
		if nice, _ := syscall.Getpriority(syscall.PRIO_PROCESS, cmd.Process.Pid); nice != 1 { // the call says 20 - nice
			t.Errorf("Push Manager is at %d", 20-nice)
		}
		if kill {
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
		} else {
			defer cmd.Wait()
		}
		p.drop("hold-work")
		p.back(1)
		data, _ := os.ReadFile(p.path("look-start"))
		return strings.ReplaceAll(string(data), p.dir, "DIR")
	}
	ours, guards := look(false), look(true)
	if ours != guards {
		t.Errorf("from us:\n%s\nfrom the guard:\n%s", ours, guards)
	}
	want := []string{"HOME=/", "TERM=linux", "folder /", "umask 0022", "own session"}
	if root {
		init, _ := os.ReadFile("/proc/1/limits")
		want = append(want, "nice 0", "oom 0")
		if !strings.Contains(ours, string(init)) {
			t.Errorf("not the limits of init:\n%s", init)
		}
	}
	for _, w := range want {
		if !strings.Contains("\n"+ours, "\n"+w+"\n") {
			t.Errorf("no %q in\n%s", w, ours)
		}
	}
	for _, line := range strings.Split(ours, "\n") {
		if hex, ok := strings.CutPrefix(line, "SigIgn:"); ok {
			if n, err := strconv.ParseUint(strings.TrimSpace(hex), 16, 64); err != nil || n&^(1<<33) != 0 { // 34: Docker itself ignores it
				t.Errorf("ignored: %s", hex)
			}
		}
	}
	if strings.Contains(ours, "SSH_TTY") {
		t.Error("environment of a login")
	}
	if boot := look(false, "RUNLEVEL=5", "LANG=x"); !strings.Contains(boot, "LANG=x") || !strings.Contains(boot, "RUNLEVEL=5") {
		t.Errorf("environment of the boot is lost:\n%s", boot)
	}
}
