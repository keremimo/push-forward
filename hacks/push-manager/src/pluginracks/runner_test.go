package pluginracks

import (
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestRunCommandTimeoutKillsGroup(t *testing.T) {
	if _, err := os.Stat("/bin/sh"); err != nil {
		t.Skip("no sh")
	}
	start := time.Now()
	_, err := runCommand(time.Second, []string{"/bin/sh", "-c", "sleep 30 & sleep 30"}, nil, nil)
	if err == nil {
		t.Fatal("want error")
	}
	if d := time.Since(start); d > 4*time.Second {
		t.Fatalf("took %s", d)
	}
}

func TestHelperEnvMinimal(t *testing.T) {
	got := helperEnv(&user.User{Username: "ableton", HomeDir: "/home/ableton"})
	want := []string{"HOME=/home/ableton", "USER=ableton", "LOGNAME=ableton", "PATH=/usr/local/bin:/usr/bin:/bin"}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("%v", got)
	}
}

func TestRunCommandKeepsStdoutOnFailure(t *testing.T) {
	out, err := runCommand(10*time.Second, []string{"/bin/sh", "-c", "echo said; echo why >&2; exit 1"}, nil, nil)
	if string(out) != "said\n" || err == nil || err.Error() != "exit status 1: why" {
		t.Fatalf("%q %v", out, err)
	}
}

// A plugin may print without end. Drained, not kept.
func TestRunCommandDrainsStderr(t *testing.T) {
	out, err := runCommand(20*time.Second, []string{"/bin/sh", "-c", "head -c 5000000 /dev/zero | tr '\\0' e >&2; echo ok; exit 3"}, nil, nil)
	if string(out) != "ok\n" || err == nil || len(err.Error()) > 400 {
		t.Fatalf("%q %d", out, len(err.Error()))
	}
	var h head
	for range 100 {
		if n, err := h.Write(make([]byte, 1000)); n != 1000 || err != nil {
			t.Fatal(n, err)
		}
	}
	if len(h.b) > headMax {
		t.Fatalf("kept %d", len(h.b))
	}
}

func TestRunAsNice(t *testing.T) {
	u, err := user.Current()
	if err != nil {
		t.Skip(err)
	}
	out, err := runAs(u.Username, 10*time.Second, []string{"/bin/sh", "-c", "echo $(ps -o nice= -p $$) $USER; exit 1"})
	if err == nil || string(out) != "19 "+u.Username+"\n" {
		t.Fatalf("%q %v", out, err)
	}
	if _, err := runAs("no-such-user", time.Second, []string{"true"}); err == nil {
		t.Fatal("want error")
	}
}

// Push-manager can die first. The helper must know when to end.
func TestRunAsTellsLimit(t *testing.T) {
	u, err := user.Current()
	if err != nil {
		t.Skip(err)
	}
	out, err := runAs(u.Username, 1500*time.Millisecond, []string{"/bin/sh", "-c", "echo $PUSH_HACK_LIMIT"})
	if err != nil || string(out) != "12\n" { // 1.5 s, rounded up, and 10 more
		t.Fatalf("%q %v", out, err)
	}
}

// All of it: a helper hangs in C, and who started it is killed.
func TestHelperEndsAlone(t *testing.T) {
	u, err := user.Current()
	if err != nil {
		t.Skip(err)
	}
	if _, err := exec.LookPath("python3"); err != nil {
		t.Skip("no python3")
	}
	if dir := os.Getenv("TEST_HELPER_HANGS"); dir != "" {
		_, _ = runAs(u.Username, time.Minute, []string{"/bin/sh", "-c",
			`echo $$ > "$0/pid"; PUSH_HACK_LIMIT=2 exec python3 -c 'import ctypes, sys; sys.path.insert(0, "."); import plugin_info as p
p.plugin_info = lambda path: ctypes.CDLL(None).sleep(60)
p.main(["", "info", "x"])'`, dir})
		return
	}
	dir := t.TempDir()
	cmd := exec.Command(os.Args[0], "-test.run=^TestHelperEndsAlone$")
	cmd.Env = append(os.Environ(), "TEST_HELPER_HANGS="+dir)
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	pid := 0
	for i := 0; pid == 0; i++ {
		if i > 500 {
			t.Fatal("no helper")
		}
		time.Sleep(10 * time.Millisecond)
		b, _ := os.ReadFile(filepath.Join(dir, "pid"))
		pid, _ = strconv.Atoi(strings.TrimSpace(string(b)))
	}
	defer syscall.Kill(pid, syscall.SIGKILL)
	time.Sleep(300 * time.Millisecond)
	_ = cmd.Process.Kill()
	_ = cmd.Wait()
	if syscall.Kill(pid, 0) != nil {
		t.Fatal("died with its parent: this test shows nothing")
	}
	for range 80 {
		time.Sleep(100 * time.Millisecond)
		// no init in a container: a dead one stays as a zombie
		stat, _ := exec.Command("ps", "-o", "stat=", "-p", strconv.Itoa(pid)).Output()
		if s := strings.TrimSpace(string(stat)); s == "" || strings.HasPrefix(s, "Z") {
			return
		}
	}
	t.Fatal("the helper runs on")
}
