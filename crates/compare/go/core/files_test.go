// Files shared with the screen hook: framebuf and mirror. midiflt and midipass
// are in manager/files_test.go.
package cases

import (
	"encoding/binary"
	"log"
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"testing/synctest"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/rec"
)

// Not from core/display: a wrong number there must show.
const (
	shmMagic    = 0x50555348
	mirrorMagic = 0x4D495252
)

// hookFile is a file as the hook makes it: four numbers, then bytes.
func hookFile(size int, head [4]uint32, fill byte) []byte {
	b := make([]byte, size)
	for i := 16; i < size; i++ {
		b[i] = byte(i*3) + fill
	}
	for i, v := range head {
		binary.LittleEndian.PutUint32(b[i*4:], v)
	}
	return b
}

func state(t *testing.T, path string) {
	st, err := os.Stat(path)
	if err != nil {
		rec.Line("file", nil)
		return
	}
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	rec.Line("file", len(b), uint32(st.Mode().Perm()), rec.Hex(b[:min(16, len(b))]), rec.Hash(b))
}

func frame(n int) []byte {
	f := make([]byte, n)
	for i := range f {
		f[i] = byte(i*11 + i/256)
	}
	return f
}

func do(v ...any) { rec.Line(append([]any{"do"}, v...)...) }

func wait(d time.Duration) {
	do("wait", d.Milliseconds())
	time.Sleep(d)
}

// screenShm and mirrorShm say what they are asked to do.
type screenShm struct{ *display.Shm }

func (s screenShm) Ensure()                { do("Ensure"); s.Shm.Ensure() }
func (s screenShm) KeepMode()              { do("KeepMode"); s.Shm.KeepMode() }
func (s screenShm) SetMode(m uint32) error { do("SetMode", m); return s.Shm.SetMode(m) }
func (s screenShm) WriteFrame(b []byte) error {
	do("WriteFrame", len(b))
	return s.Shm.WriteFrame(b)
}
func (s screenShm) WritePixels(b []byte) error {
	do("WritePixels", len(b))
	return s.Shm.WritePixels(b)
}
func (s screenShm) CompareAndSetMode(from, to uint32) bool {
	do("CompareAndSetMode", from, to)
	return s.Shm.CompareAndSetMode(from, to)
}
func (s screenShm) ReadFrame() ([]byte, uint32, bool) { do("ReadFrame"); return s.Shm.ReadFrame() }
func (s screenShm) Recheck() bool                     { do("Recheck"); return s.Shm.Recheck() }

type mirrorShm struct{ *display.Mirror }

func (m mirrorShm) Ensure()       { do("Ensure"); m.Mirror.Ensure() }
func (m mirrorShm) Recheck() bool { do("Recheck"); return m.Mirror.Recheck() }

// refused: mmap answers with an error.
func refused(f func()) {
	do("mmap fails", int(syscall.ENOMEM))
	display.RecMmap(syscall.ENOMEM)
	f()
	display.RecMmap(0)
	do("mmap works")
}

func TestFiles(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("files.txt")()
	log.SetOutput(quiet{})
	const size, one = 16 + display.TotalBytes, display.FrameBytes

	put := func(path string, b []byte) { // new file with a new inode number, as an install makes it
		rec.Put(filepath.Base(path), b)
		if err := os.WriteFile(path+".new", b, 0o664); err != nil {
			t.Fatal(err)
		}
		if err := os.Rename(path+".new", path); err != nil {
			t.Fatal(err)
		}
	}
	// Time is made up: it only goes on in a wait.
	screen := func(name string, f func(s screenShm, path string, step func(string, ...any))) {
		rec.Case("framebuf/" + name)
		synctest.Test(t, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "framebuf")
			s := screenShm{&display.Shm{Path: path}}
			s.OnConnect = func(seq uint32) { rec.Line("connected", seq) }
			f(s, path, func(name string, ret ...any) {
				rec.Line(append([]any{"step", name}, ret...)...)
				rec.Line("now", s.Connected(), s.Mode(), s.FrameSeq())
				state(t, path)
			})
		})
	}
	good := func(mode, seq uint32) []byte { return hookFile(size, [4]uint32{shmMagic, 1, mode, seq}, 0) }
	yes := func(err error) bool { return err == nil }

	screen("no file", func(s screenShm, path string, step func(string, ...any)) {
		s.Ensure()
		step("ensure")
		step("mode 2", yes(s.SetMode(2)))
		step("write", yes(s.WriteFrame(frame(one))), yes(s.WritePixels(frame(2*one))))
		step("swap 0 1", s.CompareAndSetMode(0, 1))
		_, m, ok := s.ReadFrame()
		step("read", m, ok)
		step("recheck", s.Recheck())
		put(path, good(0, 0))
		s.Ensure()
		step("file is there, ensure at once") // a try each 5 s
		wait(4999 * time.Millisecond)
		s.Ensure()
		step("ensure after 4999 ms")
		wait(time.Millisecond)
		s.Ensure()
		step("ensure after 5000 ms")
		s.Ensure()
		step("ensure again")
	})
	screen("frames and modes", func(s screenShm, path string, step func(string, ...any)) {
		put(path, good(0, 0xFFFFFFFE))
		s.Ensure()
		step("ensure")
		step("mode 2", yes(s.SetMode(2)))
		step("write one frame", yes(s.WriteFrame(frame(one))))
		px, m, ok := s.ReadFrame()
		step("read", rec.Hash(px), m, ok)
		step("write both halves", yes(s.WritePixels(frame(2*one)))) // the number starts at 0 again
		step("write a short frame", yes(s.WriteFrame(frame(one-1))), yes(s.WritePixels(frame(one))))
		step("swap 0 1", s.CompareAndSetMode(0, 1))
		step("swap 2 1", s.CompareAndSetMode(2, 1))
		step("mode 7", yes(s.SetMode(7)))
		step("recheck", s.Recheck())
	})
	for _, c := range []struct {
		name string
		file []byte
		keep bool
	}{
		{"left in mode 2", good(2, 9), false}, {"left in mode 2, keep it", good(2, 9), true}, {"mode 2, first start", good(2, 0), false},
		{"mode 1", good(1, 9), false}, {"longer file", append(good(0, 1), 1, 2, 3), false}, {"other version", hookFile(size, [4]uint32{shmMagic, 2, 0, 4}, 0), false},
		{"one byte short", good(0, 1)[:size-1], false}, {"empty file", nil, false}, {"wrong magic", hookFile(size, [4]uint32{shmMagic + 1, 1, 0, 4}, 0), false},
	} {
		screen(c.name, func(s screenShm, path string, step func(string, ...any)) {
			put(path, c.file)
			if c.keep {
				s.KeepMode()
			}
			s.Ensure()
			step("ensure")
			step("mode 1", yes(s.SetMode(1)))
		})
	}
	screen("new file", func(s screenShm, path string, step func(string, ...any)) {
		put(path, good(0, 5))
		s.Ensure()
		step("ensure")
		do("remove", "framebuf")
		if err := os.Remove(path); err != nil {
			t.Fatal(err)
		}
		step("file gone, recheck", s.Recheck())
		step("write to the old one", yes(s.WriteFrame(frame(one))))
		put(path, good(0, 5)[:100])
		step("short file, recheck", s.Recheck())
		put(path, hookFile(size, [4]uint32{0, 1, 0, 0}, 0))
		step("no magic yet, recheck", s.Recheck())
		put(path, good(2, 70))
		step("new file, recheck", s.Recheck()) // no connected, mode stays
		step("recheck again", s.Recheck())
		step("write", yes(s.WriteFrame(frame(one))))
	})
	screen("mapping refused", func(s screenShm, path string, step func(string, ...any)) {
		put(path, good(0, 5))
		refused(s.Ensure)
		step("ensure")
		wait(5 * time.Second)
		s.Ensure()
		step("ensure later")
	})

	const mirror = 16 + one
	wire := func(version, seq uint32, fill byte) []byte {
		return hookFile(mirror, [4]uint32{mirrorMagic, version, seq, 0}, fill)
	}
	look := func(name string, f func(m mirrorShm, path string, step func(string, ...any))) {
		rec.Case("mirror/" + name)
		synctest.Test(t, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "mirror")
			m := mirrorShm{&display.Mirror{Path: path}}
			f(m, path, func(name string, ret ...any) {
				rec.Line(append([]any{"step", name}, ret...)...)
				px := make([]byte, one)
				seq, ok := m.Read(px)
				rec.Line("now", m.Connected(), m.Seq(), seq, ok, rec.Hash(px))
				state(t, path)
			})
		})
	}
	look("no file", func(m mirrorShm, path string, step func(string, ...any)) {
		m.Ensure()
		step("ensure")
		step("recheck", m.Recheck())
		put(path, wire(1, 8, 0))
		wait(4999 * time.Millisecond)
		m.Ensure()
		step("ensure after 4999 ms")
		wait(time.Millisecond)
		m.Ensure()
		step("ensure after 5000 ms")
	})
	for _, c := range []struct {
		name string
		file []byte
	}{
		{"whole frame", wire(1, 8, 1)}, {"half a frame", wire(1, 9, 1)}, {"no frame yet", wire(1, 0, 0)}, {"highest number", wire(1, 0xFFFFFFFE, 0)},
		{"other version", wire(2, 8, 1)}, {"wrong magic", hookFile(mirror, [4]uint32{shmMagic, 1, 8, 0}, 0)}, {"one byte short", wire(1, 8, 1)[:mirror-1]}, {"empty file", nil},
	} {
		look(c.name, func(m mirrorShm, path string, step func(string, ...any)) {
			put(path, c.file)
			m.Ensure()
			step("ensure")
		})
	}
	look("new file", func(m mirrorShm, path string, step func(string, ...any)) {
		put(path, wire(1, 8, 1))
		m.Ensure()
		step("ensure")
		put(path, wire(1, 9, 2)[:50])
		step("short file, recheck", m.Recheck())
		put(path, wire(3, 9, 2))
		step("other version, recheck", m.Recheck())
		put(path, wire(1, 20, 2))
		step("new file, recheck", m.Recheck())
		step("recheck again", m.Recheck())
	})
	look("mapping refused", func(m mirrorShm, path string, step func(string, ...any)) {
		put(path, wire(1, 8, 1))
		refused(m.Ensure)
		step("ensure")
	})
	rec.Stop()
}

type quiet struct{}

func (quiet) Write(b []byte) (int, error) { return len(b), nil }
