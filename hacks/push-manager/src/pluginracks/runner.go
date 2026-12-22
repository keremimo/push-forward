package pluginracks

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
)

const (
	helperDir  = "/data/push-hack/pluginracks"
	runTimeout = 20 * time.Second
)

// ExecRunner runs the embedded helper as user ableton at nice 19. Device only.
type ExecRunner struct {
	Dir     string        // helper folder; default helperDir
	User    string        // default "ableton"
	Timeout time.Duration // default 20 s
}

func (r ExecRunner) dir() string {
	if r.Dir != "" {
		return r.Dir
	}
	return helperDir
}

// script writes the helper once (again only when it differs).
func (r ExecRunner) script() (string, error) {
	p := filepath.Join(r.dir(), "plugin_info.py")
	if cur, err := os.ReadFile(p); err == nil && bytes.Equal(cur, helperPy) {
		return p, nil
	}
	if err := os.MkdirAll(r.dir(), 0o755); err != nil {
		return "", err
	}
	if err := writeAtomic(p, helperPy, 0o644); err != nil {
		return "", err
	}
	return p, nil
}

func (r ExecRunner) timeout() time.Duration {
	if r.Timeout > 0 {
		return r.Timeout
	}
	return runTimeout
}

func (r ExecRunner) run(args ...string) ([]byte, error) {
	script, err := r.script()
	if err != nil {
		return nil, err
	}
	name := r.User
	if name == "" {
		name = "ableton"
	}
	out, err := runAs(name, r.timeout(), append([]string{"python3", script}, args...))
	if err != nil {
		return nil, err
	}
	return out, nil
}

// RunAs runs argv as user ableton, nice 19, own process group. Stdout comes
// back also when argv fails: helper may say why there. Not on timeout.
func RunAs(timeout time.Duration, argv []string) ([]byte, error) {
	return runAs("ableton", timeout, argv)
}

func runAs(name string, timeout time.Duration, argv []string) ([]byte, error) {
	u, err := user.Lookup(name)
	if err != nil {
		return nil, err
	}
	uid, err := strconv.ParseUint(u.Uid, 10, 32)
	if err != nil {
		return nil, fmt.Errorf("bad uid %q", u.Uid)
	}
	gid, err := strconv.ParseUint(u.Gid, 10, 32)
	if err != nil {
		return nil, fmt.Errorf("bad gid %q", u.Gid)
	}
	var cred *syscall.Credential
	if int(uid) != os.Geteuid() {
		cred = &syscall.Credential{Uid: uint32(uid), Gid: uint32(gid)}
	}
	return runCommand(timeout, append([]string{"nice", "-n", "19"}, argv...), cred, append(helperEnv(u), limitEnv(timeout)))
}

// limitEnv: seconds after which a helper ends itself (signal.alarm). For when
// we are killed first: own process group, so it would run on. Later than our limit.
func limitEnv(timeout time.Duration) string {
	return fmt.Sprintf("PUSH_HACK_LIMIT=%d", int(math.Ceil(timeout.Seconds()))+10)
}

// helperEnv: minimal env for the helper, so root's env does not leak to it.
func helperEnv(u *user.User) []string {
	return []string{
		"HOME=" + u.HomeDir,
		"USER=" + u.Username,
		"LOGNAME=" + u.Username,
		"PATH=/usr/local/bin:/usr/bin:/bin",
	}
}

const headMax = 4096

// head keeps the start, takes all. Plugins may print without end.
type head struct{ b []byte }

func (h *head) Write(p []byte) (int, error) {
	h.b = append(h.b, p[:min(len(p), headMax-len(h.b))]...)
	return len(p), nil
}

// runCommand runs argv in its own process group. On timeout the whole group
// dies, and WaitDelay stops a child that kept the pipes from holding us.
func runCommand(timeout time.Duration, argv []string, cred *syscall.Credential, env []string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, argv[0], argv[1:]...)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true, Credential: cred}
	cmd.Cancel = func() error { return syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL) }
	cmd.Env = env
	cmd.WaitDelay = 2 * time.Second
	var out bytes.Buffer
	var errb head
	cmd.Stdout, cmd.Stderr = &out, &errb
	if err := cmd.Run(); err != nil {
		if ctx.Err() != nil {
			return nil, fmt.Errorf("timeout after %s", timeout)
		}
		msg := strings.TrimSpace(string(errb.b))
		if len(msg) > 300 {
			msg = msg[:300]
		}
		return out.Bytes(), fmt.Errorf("%v: %s", err, msg)
	}
	return out.Bytes(), nil
}

// List reads Live's plugin DB.
func (r ExecRunner) List(db string) ([]Plugin, error) {
	out, err := r.run("db", db)
	if err != nil {
		return nil, err
	}
	var ps []Plugin
	if err := json.Unmarshal(out, &ps); err != nil {
		return nil, fmt.Errorf("bad helper output: %v", err)
	}
	return ps, nil
}

// Info reads one bundle.
func (r ExecRunner) Info(bundle string) (Info, error) {
	out, err := r.run("info", bundle)
	if err != nil {
		return Info{}, err
	}
	var in Info
	if err := json.Unmarshal(out, &in); err != nil {
		return Info{}, fmt.Errorf("bad helper output: %v", err)
	}
	return in, nil
}
