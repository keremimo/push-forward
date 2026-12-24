package main

import (
	"bytes"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"
	"push-manager/rustpart"
)

// Two would take each other's requests.
var oneOSD sync.Once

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
	oneOSD.Do(startOSD)
	picture := func() int {
		w := httptest.NewRecorder()
		hidesPIN(func(http.ResponseWriter, *http.Request) {})(w, httptest.NewRequest("GET", "/", nil))
		return w.Code
	}
	oldMirror := mirrorSrc
	mirrorSrc = &coredisplay.Mirror{Path: filepath.Join(t.TempDir(), "mirror")}
	defer func() { mirrorSrc = oldMirror }()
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

// A request that waits for the next picture, and one that is half sent, when the PIN comes.
func TestPINWhileAPictureIsOnItsWay(t *testing.T) {
	defer pinUntil.Store(0)
	begun, goOn := make(chan bool), make(chan bool)
	ask := func(h http.HandlerFunc) *httptest.ResponseRecorder {
		w := httptest.NewRecorder()
		w.Header().Set("Access-Control-Allow-Origin", "*")
		hidesPIN(h)(w, httptest.NewRequest("GET", "/", nil))
		return w
	}
	during := func(what func()) { <-begun; what(); goOn <- true }
	put := func() { pinCount.Add(1); pinUntil.Store(time.Now().Add(time.Minute).UnixMilli()) }

	go during(put)
	w := ask(func(w http.ResponseWriter, r *http.Request) {
		begun <- true
		<-goOn
		w.Header().Set("X-Mirror-Seq", "7")
		w.Write([]byte("PIN"))
		w.Write([]byte("PIN"))
	})
	if w.Code != http.StatusConflict || strings.Contains(w.Body.String(), "PIN\"") || strings.HasPrefix(w.Body.String(), "PIN") ||
		w.Header().Get("X-Mirror-Seq") != "" || w.Header().Get("Access-Control-Allow-Origin") != "*" {
		t.Errorf("%d %v %s", w.Code, w.Header(), w.Body)
	}

	// the PIN came and went: the picture can still be of then
	pinUntil.Store(0)
	go during(func() { put(); pinUntil.Store(0) })
	if w = ask(func(w http.ResponseWriter, r *http.Request) { begun <- true; <-goOn; w.WriteHeader(200) }); w.Code != http.StatusConflict {
		t.Error("PIN that is gone: ", w.Code)
	}

	go during(put)
	w = ask(func(w http.ResponseWriter, r *http.Request) {
		w.Write([]byte("old "))
		begun <- true
		<-goOn
		if _, err := w.Write([]byte("PIN")); err == nil {
			t.Error("the rest goes on")
		}
	})
	if w.Body.String() != "old " {
		t.Error(w.Body)
	}
}

// The PIN is in the mirror until the hook sends another picture, and in framebuf until we write one.
func TestPINStaysHiddenUntilANewPicture(t *testing.T) {
	folder := t.TempDir()
	buf, mirror := filepath.Join(folder, "framebuf"), filepath.Join(folder, "mirror")
	put := func(path, head string, size int) {
		if err := os.WriteFile(path, append([]byte(head), make([]byte, size)...), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	put(buf, "\x48\x53\x55\x50", 16+dispBytes)
	sent := func(seq byte) string {
		return "\x52\x52\x49\x4d\x01\x00\x00\x00" + string([]byte{seq}) + "\x00\x00\x00\x00\x00\x00\x00"
	}
	put(mirror, sent(2), dispFrameB)
	oldShm, oldMirror := shm, mirrorSrc
	shm, mirrorSrc = &coredisplay.Shm{Path: buf}, &coredisplay.Mirror{Path: mirror}
	defer func() { shm, mirrorSrc = oldShm, oldMirror }()
	if shm.Ensure(); !shm.Connected() {
		t.Fatal("no screen")
	}
	mine := make([]byte, dispFrameB)
	mine[5] = 9
	shmWriteFrame(mine)
	oneOSD.Do(startOSD)
	until := func(what string, ok func() bool) {
		t.Helper()
		for end := time.Now().Add(900 * time.Millisecond); !ok(); time.Sleep(5 * time.Millisecond) {
			if time.Now().After(end) {
				t.Fatal(what)
			}
		}
	}
	showPIN([]rustpart.Line{{Text: "123 456", Scale: 5}}, time.Minute)
	until("not shown", func() bool { return shmGetMode() == ModeTakeover })
	giveScreenBack()
	if px, mode, _ := shmReadFrame(); mode != 0 || !bytes.Equal(px, mine) {
		t.Error("the old picture is not back")
	}
	time.Sleep(50 * time.Millisecond)
	if pinUntil.Load() == 0 {
		t.Error("the mirror still has the PIN")
	}
	hook, err := os.OpenFile(mirror, os.O_WRONLY, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer hook.Close()
	for seq := byte(4); seq < 9; seq += 2 {
		hook.WriteAt([]byte{seq}, 8)
		time.Sleep(20 * time.Millisecond)
	}
	until("hidden for ever", func() bool { return pinUntil.Load() == 0 })
}
