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
