package main

// sharedfiles.go -- uninstall.sh and install.sh make push-display's folder new.
// Then we have the deleted files mapped, and the hook reads the new ones: no
// screen, no button filter. Look at the paths now and then, and change over.

import (
	"encoding/binary"
	"log"
	"os"
	"time"
)

const sharedFilesTick = 5 * time.Second

func watchSharedFiles() {
	for range time.Tick(sharedFilesTick) {
		recheckSharedFiles(surface.NewHook)
	}
}

// recheckSharedFiles calls toLive if the hook has new files: Home or an app had
// the old ones, and the new Push app never heard of it.
// Never connected (Push Display installed later): connect, nobody had anything.
func recheckSharedFiles(toLive func()) {
	ensureShm()
	screen, midi := shm.Recheck(), recheckMidiFiles()
	mirrorSrc.Recheck()
	if screen || midi {
		toLive()
	}
}

// recheckMidiFiles: midiflt and midipass. The old mappings stay, two pages lost:
// others write to them without the lock, and a use after munmap is a crash.
func recheckMidiFiles() bool {
	midiFiltMu.Lock()
	was := midiFiltInfo
	midiFiltMu.Unlock()
	filt := false
	if there, other := lookAgain(midiFiltFile, was); there && other && filtReady() {
		if data, st := openMidiFilt(); data != nil {
			midiFiltMu.Lock()
			midiFiltData, midiFiltInfo = data, st
			midiFiltMu.Unlock()
			filt = true
		}
	}

	midiPassMu.Lock()
	was = midiPassInfo
	midiPassMu.Unlock()
	// midipass is ours to make, but only next to a hook's new midiflt
	there, other := lookAgain(midiPassFile(), was)
	if was == nil || there && !other || !there && !filt {
		return filt
	}
	data, st := openMidiPass()
	if data == nil {
		return filt
	}
	midiPassMu.Lock()
	midiPassData, midiPassInfo = data, st
	midiPassMu.Unlock()
	log.Printf("midi_pass: new file, mapped again")
	return true
}

// lookAgain: is a file at path, and is it another one than was? A mapped file
// keeps its inode number, so a new file cannot have the same.
func lookAgain(path string, was os.FileInfo) (there, other bool) {
	now, err := os.Stat(path)
	return err == nil, err == nil && was != nil && !os.SameFile(was, now)
}

// filtReady: the hook has finished midiflt. Until then the file is not ours.
func filtReady() bool {
	data, err := os.ReadFile(midiFiltFile)
	return err == nil && len(data) >= midiFiltSize && binary.LittleEndian.Uint32(data) == midiFiltMagic
}
