package main

import (
	"encoding/binary"
	"os"
	"path/filepath"
	"testing"
	"time"

	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"
)

func TestFilterFollowsANewFile(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "push-display")
	anew := func(files map[string][]byte) {
		t.Helper()
		if err := os.RemoveAll(dir); err != nil {
			t.Fatal(err)
		}
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
		for name, data := range files {
			if err := os.WriteFile(filepath.Join(dir, name), data, 0o644); err != nil {
				t.Fatal(err)
			}
		}
	}
	anew(nil)
	open := useFiltFiles(t, dir)
	if recheckMidiFiles() {
		t.Error("nothing mapped, but changed")
	}
	if _, err := os.Stat(midiFiltFile); err == nil {
		t.Error("recheck made a file: that is the work of ensure")
	}
	filt, pass := open[midiFiltFile](), open[midiPassFile()]()
	filt[4], pass[midiPassPads] = 1, 1
	if recheckMidiFiles() {
		t.Error("same files, but changed")
	}

	// uninstalled: keep, and make nothing
	if err := os.RemoveAll(dir); err != nil {
		t.Fatal(err)
	}
	if recheckMidiFiles() || &ensureMidiFilt()[0] != &filt[0] || &ensureMidiPass()[0] != &pass[0] {
		t.Error("no folder: old mapping gone")
	}
	anew(nil) // folder there, Push app has not started
	if recheckMidiFiles() {
		t.Error("empty folder: changed")
	}
	if list, _ := os.ReadDir(dir); len(list) != 0 {
		t.Errorf("made %v before the hook", list)
	}

	// the hook has made midiflt. midipass is ours to make
	hook := make([]byte, midiFiltSize)
	binary.LittleEndian.PutUint32(hook, midiFiltMagic)
	anew(map[string][]byte{"midiflt": hook})
	if !recheckMidiFiles() || recheckMidiFiles() {
		t.Error("new files not taken once")
	}
	if ensureMidiFilt()[4] != 0 || ensureMidiPass()[midiPassPads] != 0 {
		t.Error("old state in the new files")
	}
	ensureMidiFilt()[4] = 1
	setMidiPass([]int{passPads})
	a, err1 := os.ReadFile(midiFiltFile)
	b, err2 := os.ReadFile(midiPassFile())
	if err1 != nil || err2 != nil || a[4] != 1 || len(b) != midiPassSize || b[midiPassPads] != 1 {
		t.Errorf("writes do not reach the files: %v %v %v %v", a, b, err1, err2)
	}
	filt[4], pass[midiPassPads] = 0, 0 // somebody still has the old ones: no crash
}

// push-manager runs, Push Display is installed later.
func TestWatchConnectsLater(t *testing.T) {
	dir := t.TempDir()
	useFiltFiles(t, dir)
	oldShm := shm
	t.Cleanup(func() { shm = oldShm; quietStart.Store(false) })
	path := filepath.Join(dir, "framebuf")
	gave := func() { t.Error("gave the surface back: nobody had these files") }

	shm = &coredisplay.Shm{Path: path}
	if recheckSharedFiles(gave); shm.Connected() {
		t.Fatal("connected to nothing")
	}
	if _, err := os.Stat(path); err == nil {
		t.Error("made framebuf: that is the hook's work")
	}

	fb := make([]byte, 16+dispBytes)
	copy(fb, "HSUP\x01")
	if err := os.WriteFile(path, fb, 0o644); err != nil {
		t.Fatal(err)
	}
	shm = &coredisplay.Shm{Path: path} // the 5 s of the first try are over
	quietStart.Store(true)
	if recheckSharedFiles(gave); shm.Connected() {
		t.Error("connected in a quiet start")
	}
	quietStart.Store(false)
	if recheckSharedFiles(gave); !shm.Connected() {
		t.Error("not connected")
	}
}

// All files, and the surface goes back to Live once.
func TestWatchSharedFiles(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "push-display")
	install := func() {
		t.Helper()
		fb := make([]byte, 16+dispBytes)
		copy(fb, "HSUP\x01")
		if err := os.RemoveAll(dir); err != nil {
			t.Fatal(err)
		}
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
		for name, data := range map[string][]byte{"framebuf": fb, "midiflt": append([]byte("TLFM"), make([]byte, 12)...)} {
			if err := os.WriteFile(filepath.Join(dir, name), data, 0o644); err != nil {
				t.Fatal(err)
			}
		}
	}
	install()
	open := useFiltFiles(t, dir)
	oldShm := shm
	shm = &coredisplay.Shm{Path: filepath.Join(dir, "framebuf")}
	t.Cleanup(func() { shm = oldShm })
	shm.Ensure()
	open[midiFiltFile]()[4] = 1
	if err := shmSetMode(ModeTakeover); err != nil {
		t.Fatal(err)
	}
	gave := 0
	give := func() { gave++ }
	if recheckSharedFiles(give); gave != 0 || shmGetMode() != ModeTakeover {
		t.Error("same files: gave the surface back")
	}
	install()
	if recheckSharedFiles(give); gave != 1 || shmGetMode() != ModePassthrough || interceptOn() {
		t.Errorf("gave %d, mode %d, intercept %v", gave, shmGetMode(), interceptOn())
	}
	if recheckSharedFiles(give); gave != 1 {
		t.Error("gave twice")
	}
	start := time.Now()
	for range 100 {
		recheckSharedFiles(give)
	}
	if d := time.Since(start); d > 200*time.Millisecond {
		t.Errorf("100 looks take %v", d)
	}
}
