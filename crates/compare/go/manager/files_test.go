// midiflt and midipass, and the steps with more than one shared file.
package main

import (
	"encoding/binary"
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"testing/synctest"
	"time"

	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/rec"
	"github.com/federico-pepe/ableton-push-hack/core/rec/seq"
)

// recFiles: the shared files are in dir, and none is open.
func recFiles(t *testing.T, dir string) {
	midiFiltFile = filepath.Join(dir, "midiflt")
	midiFiltData, midiFiltInfo, midiFiltLastAttempt = nil, nil, time.Time{}
	midiPassData, midiPassInfo, midiPassLast = nil, nil, time.Time{}
	shm = &coredisplay.Shm{Path: filepath.Join(dir, "framebuf")}
	mirrorSrc = &coredisplay.Mirror{Path: filepath.Join(dir, "mirror")}
	t.Cleanup(func() { // the test after this one must not write to a mapping of this one
		midiFiltData, midiFiltInfo, midiPassData, midiPassInfo = nil, nil, nil, nil
	})
}

func recFile(t *testing.T, path string) {
	st, err := os.Stat(path)
	if err != nil {
		rec.Line("file", filepath.Base(path), nil)
		return
	}
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	sys := st.Sys().(*syscall.Stat_t)
	rec.Line("file", filepath.Base(path), len(b), uint32(st.Mode().Perm()), sys.Uid, sys.Gid, rec.Hex(b[:min(len(b), 64)]))
}

func writeFramebuf(t *testing.T, dir string) {
	b := make([]byte, 16+coredisplay.TotalBytes)
	binary.LittleEndian.PutUint32(b, 0x50555348)
	binary.LittleEndian.PutUint32(b[4:], 1)
	binary.LittleEndian.PutUint32(b[12:], 7)
	recReplace(t, filepath.Join(dir, "framebuf"), b)
}

// recReplace makes a new file with a new inode number.
func recReplace(t *testing.T, path string, b []byte) {
	rec.Put(filepath.Base(path), b)
	if err := errors.Join(os.WriteFile(path+".new", b, 0o644), os.Rename(path+".new", path)); err != nil {
		t.Fatal(err)
	}
}

func TestManagerFiles(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("manager_files.txt")()
	real := fallocate
	small := os.Getenv("REC_SMALL") // a disk of 64 KB

	type step = func(name string, ret ...any)
	files := func(name, dir string, f func(t *testing.T, dir string, step step)) {
		rec.Case(name)
		synctest.Test(t, func(t *testing.T) {
			quietly(t)
			seq.Reset()
			if dir == "" {
				dir = t.TempDir()
			}
			if err := errors.Join(os.Chmod(dir, 0o755), os.Chown(dir, 1000, 1001)); err != nil {
				t.Fatal(err)
			}
			rec.Line("folder", 0o755, 1000, 1001)
			recFiles(t, dir)
			fallocate = func(fd int, mode uint32, off, n int64) error {
				err := real(fd, mode, off, n)
				e, _ := err.(syscall.Errno)
				rec.Line("fallocate", mode, off, n, int(e))
				return err
			}
			defer func() { fallocate = real; recRefused = 0 }()
			f(t, dir, func(name string, ret ...any) {
				rec.Line(append([]any{"step", name}, ret...)...)
				recFile(t, midiFiltFile)
				recFile(t, midiPassFile())
			})
		})
	}
	intercept := func(d *deviceIO, on bool, pass ...int) { recDo("intercept", on, pass); d.intercept(on, pass) }
	both := func() (bool, bool) {
		recDo("ensure")
		a, b := ensureMidiFilt(), ensureMidiPass()
		return a != nil, b != nil
	}
	flt := func(size int, magic uint32, fill byte) []byte {
		b := make([]byte, size)
		for i := range b {
			b[i] = fill
		}
		if size >= 4 {
			binary.LittleEndian.PutUint32(b, magic)
		}
		return b
	}

	files("make", "", func(t *testing.T, dir string, step step) {
		a, b := both()
		step("ensure", a, b)
		d := &deviceIO{}
		intercept(d, true)
		step("intercept on")
		intercept(d, true, 0, 7, 8, 85, 86, 87, 88, 95, 96, 127, 128, -1, 999, passPads)
		step("pass list", midiFiltPassList(midiFiltData), padsToLive())
		intercept(d, true, 85, 118)
		step("other pass list", midiFiltPassList(midiFiltData), padsToLive())
		intercept(d, false, 85, 118)
		step("intercept off")
		intercept(d, true, 44, 100)
		step("intercept on")
		recDo("releaseSurface")
		rec.Line("releaseSurface", releaseSurface())
		step("release")
		recDo("releaseSurface")
		rec.Line("releaseSurface", releaseSurface())
		recDo("intercept byte is 1", "clearStaleSurface")
		midiFiltData[4] = 1
		clearStaleSurface()
		step("start after a power loss", restoreLEDsAtStart)
		restoreLEDsAtStart = false
	})
	for _, c := range []struct {
		name  string
		bytes []byte
	}{
		{"short", flt(3, 0, 0xEE)}, {"empty", nil}, {"half", flt(8, midiFiltMagic, 1)}, {"wrong magic", flt(16, 0x12345678, 0xEE)},
		{"in use", flt(16, midiFiltMagic, 1)}, {"longer", flt(40, midiFiltMagic, 0xEE)},
	} {
		files("midiflt is there, "+c.name, "", func(t *testing.T, dir string, step step) {
			recReplace(t, midiFiltFile, c.bytes)
			a, _ := both()
			step("ensure", a)
		})
		files("midipass is there, "+c.name, "", func(t *testing.T, dir string, step step) {
			b := append([]byte(nil), c.bytes...)
			if len(b) >= 4 && binary.LittleEndian.Uint32(b) == midiFiltMagic {
				binary.LittleEndian.PutUint32(b, midiPassMagic)
			}
			recReplace(t, midiPassFile(), b)
			_, ok := both()
			step("ensure", ok)
		})
	}
	files("no folder", "", func(t *testing.T, dir string, step step) {
		recDo("the folder is not there")
		recFiles(t, filepath.Join(dir, "later"))
		a, b := both()
		step("ensure", a, b)
		recDo("the folder is there")
		if err := os.Mkdir(filepath.Join(dir, "later"), 0o755); err != nil {
			t.Fatal(err)
		}
		rec.Line("folder", 0o755, 0, 0)
		recWait(4999 * time.Millisecond)
		a, b = both()
		step("after 4999 ms", a, b)
		recWait(time.Millisecond)
		a, b = both()
		step("after 5000 ms", a, b)
	})
	files("quiet start, bytes in files that are there", "", func(t *testing.T, dir string, step step) {
		for _, m := range []uint32{midiFiltMagic, 5} {
			recReplace(t, midiFiltFile, flt(16, m, 0xEE))
			recDo("clearStale")
			clearStale(midiFiltFile, midiFiltMagic, 4, midiFiltSize-4)
			step("clear")
		}
	})
	files("quiet start", "", func(t *testing.T, dir string, step step) {
		recDo("quiet start")
		quietStart.Store(true)
		defer quietStart.Store(false)
		a, b := both()
		intercept(&deviceIO{}, true)
		step("ensure", a, b)
	})
	files("full disk", small, func(t *testing.T, dir string, step step) {
		fill := filepath.Join(dir, "fill")
		for _, f := range []string{midiFiltFile, midiPassFile()} {
			recReplace(t, f, nil)
		}
		recDo("the disk is full")
		if err := os.WriteFile(fill, make([]byte, 1<<20), 0o644); !errors.Is(err, syscall.ENOSPC) {
			t.Fatalf("disk is not full: %v", err)
		}
		a, b := both()
		step("ensure", a, b)
		recDo("the disk has space")
		if err := os.Remove(fill); err != nil {
			t.Fatal(err)
		}
		recWait(5 * time.Second)
		a, b = both()
		step("space again", a, b)
	})
	files("fallocate is interrupted, then not supported", "", func(t *testing.T, dir string, step step) {
		seq.Plan("fallocate", syscall.EINTR, syscall.EOPNOTSUPP, syscall.ENOSYS) // the last one also later
		n := 0
		fallocate = func(int, uint32, int64, int64) error {
			n++
			return []error{syscall.EINTR, syscall.EOPNOTSUPP, syscall.ENOSYS}[min(n, 3)-1]
		}
		a, b := both()
		step("ensure", a, b, n)
	})
	files("mapping refused", "", func(t *testing.T, dir string, step step) {
		recDo("mmap fails", int(syscall.ENOMEM))
		recRefused = syscall.ENOMEM
		a, b := both()
		step("ensure", a, b)
	})
	files("new files", "", func(t *testing.T, dir string, step step) {
		look := func(name string) {
			recDo("recheckSharedFiles")
			live := 0
			recheckSharedFiles(func() { live++ })
			step(name, live, shm.Connected())
		}
		look("nothing there")
		writeFramebuf(t, dir)
		both()
		recWait(5 * time.Second)
		look("connects")
		intercept(&deviceIO{}, true, 85, 100)
		recReplace(t, midiFiltFile, flt(16, 0, 0))
		look("midiflt is new, not ready")
		recReplace(t, midiFiltFile, flt(16, midiFiltMagic, 0))
		look("midiflt is new")
		look("again")
		recReplace(t, midiPassFile(), flt(16, midiPassMagic, 0))
		look("midipass is new")
		recDo("remove", filepath.Base(midiPassFile()))
		os.Remove(midiPassFile())
		look("midipass is gone")
		recReplace(t, midiFiltFile, flt(16, midiFiltMagic, 0))
		look("midiflt is new, midipass is gone")
		writeFramebuf(t, dir)
		look("framebuf is new")
		recDo("remove", filepath.Base(midiFiltFile))
		os.Remove(midiFiltFile)
		recDo("remove", filepath.Base(midiPassFile()))
		os.Remove(midiPassFile())
		look("all gone")
	})
	files("messages and modes", "", func(t *testing.T, dir string, step step) {
		writeFramebuf(t, dir)
		osdCh = make(chan OSDRequest, 8)
		startOSD()
		say := func(name string, r OSDRequest) {
			recDo("message", r.Text, r.Lines, r.Duration.Milliseconds())
			osdCh <- r
			synctest.Wait()
			step(name, shm.Mode(), shm.FrameSeq())
		}
		say("message", OSDRequest{Text: "One", Duration: time.Second, OnComplete: func() { rec.Line("complete") }})
		recWait(500 * time.Millisecond)
		say("second message", OSDRequest{Lines: []OSDLine{{"Two", 1}}, Duration: time.Second, OnComplete: func() { rec.Line("complete") }})
		recWait(600 * time.Millisecond)
		step("first would be over", shm.Mode(), shm.FrameSeq())
		recWait(time.Second)
		step("over", shm.Mode(), shm.FrameSeq())
		recDo("takeDisplay")
		takeDisplay()
		step("take the screen", shm.Mode(), shm.FrameSeq())
		recDo("takeDisplay")
		takeDisplay()
		step("take it again", shm.Mode(), shm.FrameSeq())
		// The first messages came over mode 0, this one over Home's: mode 2 must stay
		say("late message", OSDRequest{Text: "Three", Duration: time.Second, OnComplete: func() { rec.Line("complete") }})
		recWait(1100 * time.Millisecond)
		step("late message is over", shm.Mode(), shm.FrameSeq())
		close(osdCh)
	})
	rec.Stop()
}
