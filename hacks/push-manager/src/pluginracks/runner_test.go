package pluginracks

import (
	"os"
	"os/user"
	"reflect"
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
