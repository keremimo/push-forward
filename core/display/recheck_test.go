//go:build linux

package display

import (
	"bytes"
	"encoding/binary"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"
)

// hookFile is a framebuf or mirror as the hook makes it, in a new folder.
func hookFile(t *testing.T, path string, head []uint32, size int) {
	t.Helper()
	file := make([]byte, size)
	for i, v := range head {
		binary.LittleEndian.PutUint32(file[4*i:], v)
	}
	if err := os.RemoveAll(filepath.Dir(path)); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, file, 0o644); err != nil {
		t.Fatal(err)
	}
}

// Push Display was installed anew: the folder is new, we have the deleted file.
func TestShmFollowsANewFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push-display", "framebuf")
	fresh := func() { hookFile(t, path, []uint32{magic, 1, 0, 0}, totalSize) }
	connects := 0
	s := &Shm{Path: path, OnConnect: func(uint32) { connects++ }}
	if s.Recheck() || s.Connected() {
		t.Error("recheck connects: that is Ensure's work")
	}
	fresh()
	s.Ensure()
	if s.Recheck() || s.SetMode(ModeTakeover) != nil {
		t.Fatal("same file")
	}
	// gone, then back but not ready: old mapping stays
	if err := os.RemoveAll(filepath.Dir(path)); err != nil {
		t.Fatal(err)
	}
	if s.Recheck() || !s.Connected() || s.Mode() != ModeTakeover {
		t.Error("missing file: old mapping gone")
	}
	for name, head := range map[string][]uint32{"no magic": {0}, "short": {magic}} {
		size := map[string]int{"no magic": totalSize, "short": totalSize - 1}[name]
		hookFile(t, path, head, size)
		if s.Recheck() || !s.Connected() || s.Mode() != ModeTakeover {
			t.Errorf("%s: old mapping gone", name)
		}
	}
	fresh()
	if !s.Recheck() || s.Mode() != ModePassthrough || s.Recheck() {
		t.Errorf("new file not taken, mode %d", s.Mode())
	}
	if connects != 1 {
		t.Errorf("OnConnect ran %d times: splash over an app", connects)
	}
	frame := bytes.Repeat([]byte{7}, FrameBytes)
	if err := s.WriteFrame(frame); err != nil {
		t.Fatal(err)
	}
	if got, err := os.ReadFile(path); err != nil || !bytes.Equal(got[offPixels:offPixels+FrameBytes], frame) {
		t.Errorf("frame is not in the file: %v", err)
	}
}

func TestMirrorFollowsANewFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "push-display", "mirror")
	m := &Mirror{Path: path}
	hookFile(t, path, []uint32{mirrorMagic, mirrorVersion, 8}, mirrorSize)
	m.Ensure()
	if m.Seq() != 8 || m.Recheck() {
		t.Fatal("not connected")
	}
	os.RemoveAll(filepath.Dir(path))
	if m.Recheck() || m.Seq() != 8 {
		t.Error("missing file: old mapping gone")
	}
	hookFile(t, path, []uint32{mirrorMagic, mirrorVersion, 2}, mirrorSize-1)
	if m.Recheck() || m.Seq() != 8 {
		t.Error("short file taken")
	}
	hookFile(t, path, []uint32{mirrorMagic, mirrorVersion, 2}, mirrorSize)
	if !m.Recheck() || m.Seq() != 2 {
		t.Errorf("seq %d", m.Seq())
	}
}

// The old mapping is unmapped. A use after that ends the program.
func TestRecheckWhileInUse(t *testing.T) {
	dir := t.TempDir()
	fb, mi := filepath.Join(dir, "a", "framebuf"), filepath.Join(dir, "b", "mirror")
	s, m := &Shm{Path: fb}, &Mirror{Path: mi}
	hookFile(t, fb, []uint32{magic, 1}, totalSize)
	hookFile(t, mi, []uint32{mirrorMagic, mirrorVersion}, mirrorSize)
	s.Ensure()
	m.Ensure()
	stop := make(chan struct{})
	var wg sync.WaitGroup
	for range 4 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			px := make([]byte, FrameBytes)
			for {
				select {
				case <-stop:
					return
				default:
				}
				_ = s.WriteFrame(px)
				s.ReadFrame()
				s.CompareAndSetMode(0, 2)
				m.Read(px)
				m.Seq()
			}
		}()
	}
	for i := range 60 {
		hookFile(t, fb, []uint32{magic, 1}, totalSize)
		hookFile(t, mi, []uint32{mirrorMagic, mirrorVersion}, mirrorSize)
		if !s.Recheck() || !m.Recheck() {
			t.Fatalf("%d: new files not taken", i)
		}
		time.Sleep(time.Millisecond)
	}
	close(stop)
	wg.Wait()
}
