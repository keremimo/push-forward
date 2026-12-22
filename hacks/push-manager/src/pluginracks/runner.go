package pluginracks

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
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
	Dir  string // helper folder; default helperDir
	User string // default "ableton"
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

func (r ExecRunner) run(args ...string) ([]byte, error) {
	script, err := r.script()
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(context.Background(), runTimeout)
	defer cancel()
	argv := append([]string{"-n", "19", "python3", script}, args...)
	cmd := exec.CommandContext(ctx, "nice", argv...)
	name := r.User
	if name == "" {
		name = "ableton"
	}
	u, err := user.Lookup(name)
	if err != nil {
		return nil, err
	}
	uid, _ := strconv.Atoi(u.Uid)
	gid, _ := strconv.Atoi(u.Gid)
	if uid != os.Geteuid() {
		cmd.SysProcAttr = &syscall.SysProcAttr{Credential: &syscall.Credential{Uid: uint32(uid), Gid: uint32(gid)}}
	}
	var out, errb bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errb
	if err := cmd.Run(); err != nil {
		if ctx.Err() != nil {
			return nil, fmt.Errorf("timeout after %s", runTimeout)
		}
		msg := strings.TrimSpace(errb.String())
		if len(msg) > 300 {
			msg = msg[:300]
		}
		return nil, fmt.Errorf("%v: %s", err, msg)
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
