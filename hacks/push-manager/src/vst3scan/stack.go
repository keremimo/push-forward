package vst3scan

// stack.go: one run of /etc/init.d/push3. It has a limit, and no child of it can
// hold us.

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"syscall"
	"time"
)

// gate: script begins only when we write a line. Before that the guard learns
// its number. We die before that: end of input, script never runs. So no
// script runs that the guard does not know. exec keeps the number.
// While it waits it also gets what a boot gives (boot.go).
const gate = `umask 022; read -r go && exec "$0" "$1"`

// push3 runs the script with "stop" or "start". Error also when it takes longer
// than c.limit.
func (c *Ctl) push3(action string) error {
	cmd := exec.Command("sh", "-c", gate, c.script, action)
	// Session and group of its own: signal to our group does not cut it in the middle.
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	cmd.Env, cmd.Dir = bootEnv(os.Environ()), "/"
	defaultSignals()
	// Output into a file with no name, not a pipe: Wait would wait for each child
	// that keeps the pipe open. No file: no text, but Live is more important.
	out, err := os.CreateTemp("", "push3-*")
	if err == nil {
		defer out.Close()
		_ = os.Remove(out.Name())
		cmd.Stdout, cmd.Stderr = out, out
	}
	begin, err := cmd.StdinPipe()
	if err != nil {
		return fmt.Errorf("push3 %s: %w", action, err)
	}
	if err := cmd.Start(); err != nil {
		return fmt.Errorf("push3 %s: %w", action, err)
	}
	ended := make(chan error, 1)
	go func() { ended <- cmd.Wait() }()

	asBoot(cmd.Process.Pid)
	if err := c.tell(action, cmd.Process.Pid); err != nil {
		_ = begin.Close()
		if errors.Is(err, errRuns) {
			return nil
		}
		return err
	}
	_, _ = io.WriteString(begin, "\n")
	_ = begin.Close()

	select {
	case err = <-ended:
		if err == nil {
			return nil
		}
	case <-time.After(c.limit):
		kill(action, cmd.Process.Pid)
		select { // stuck in the kernel: do not wait for it
		case <-ended:
		case <-time.After(c.answer):
		}
		err = fmt.Errorf("no end after %v", c.limit)
	}
	return fmt.Errorf("push3 %s: %v: %s", action, err, tail(out))
}

// kill ends a script that takes too long. Stop: all of its group, else a late
// kill of it hits the new Live. Start: only the script itself, the launcher of
// Live may be in its group.
func kill(action string, pid int) {
	if action == "stop" {
		_ = syscall.Kill(-pid, syscall.SIGKILL)
	}
	_ = syscall.Kill(pid, syscall.SIGKILL)
}

// tail: the last part of what the script said.
func tail(f *os.File) string {
	if f == nil {
		return ""
	}
	const most = 2000
	from := int64(0)
	if fi, err := f.Stat(); err == nil {
		from = max(fi.Size()-most, 0)
	}
	b := make([]byte, most)
	n, _ := f.ReadAt(b, from)
	return strings.TrimSpace(string(b[:n]))
}
