package main

import (
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
	"time"

	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"
	"push-manager/rustpart"
)

func TestPINOnTheScreen(t *testing.T) {
	buf := filepath.Join(t.TempDir(), "framebuf")
	if err := os.WriteFile(buf, append([]byte("\x48\x53\x55\x50"), make([]byte, 16+dispBytes)...), 0o600); err != nil {
		t.Fatal(err)
	}
	old := shm
	shm = &coredisplay.Shm{Path: buf}
	defer func() { shm = old }()
	if shm.Ensure(); !shm.Connected() {
		t.Fatal("no screen")
	}
	go osdWorker()
	picture := func() int {
		w := httptest.NewRecorder()
		hidesPIN(func(http.ResponseWriter, *http.Request) {})(w, httptest.NewRequest("GET", "/", nil))
		return w.Code
	}
	until := func(what string, ok func() bool) {
		t.Helper()
		for end := time.Now().Add(3 * time.Second); !ok(); time.Sleep(10 * time.Millisecond) {
			if time.Now().After(end) {
				t.Fatal(what)
			}
		}
	}
	showPIN([]rustpart.Line{{Text: "123 456", Scale: 5}}, time.Minute)
	if picture() != http.StatusConflict {
		t.Error("the PIN can be read at once")
	}
	until("not shown", func() bool { return shmGetMode() == ModeTakeover })
	seq := shm.FrameSeq()
	shmSetMode(0) // something else took the screen
	until("not shown again", func() bool { return shm.FrameSeq() > seq && shmGetMode() == ModeTakeover })
	showPIN(nil, 0)
	until("not gone", func() bool { return shmGetMode() == 0 && picture() == http.StatusOK })
	seq = shm.FrameSeq()
	time.Sleep(1200 * time.Millisecond)
	if shm.FrameSeq() != seq || shmGetMode() != 0 {
		t.Error("it came back")
	}
}
