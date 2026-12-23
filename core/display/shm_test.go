//go:build linux

package display

import (
	"encoding/binary"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// A read behind the end of a mapped file is SIGBUS: the whole program ends.
func TestShmFileTooShort(t *testing.T) {
	path := filepath.Join(t.TempDir(), "framebuf")
	file := make([]byte, totalSize)
	binary.LittleEndian.PutUint32(file, magic)
	binary.LittleEndian.PutUint32(file[offMode:], ModeBar)
	s := &Shm{Path: path}
	try := func() bool {
		s.lastAttempt = time.Time{}
		s.Ensure()
		return s.Connected()
	}
	if try() {
		t.Error("connected without a file")
	}
	for _, n := range []int{0, 1, 4096, totalSize - 1} {
		if err := os.WriteFile(path, file[:n], 0o644); err != nil {
			t.Fatal(err)
		}
		if try() {
			t.Errorf("%d bytes: connected", n)
		}
		if st, err := os.Stat(path); err != nil || st.Size() != int64(n) {
			t.Errorf("%d bytes: file changed: %v %v", n, st.Size(), err)
		}
	}
	// the hook has grown it
	if err := os.WriteFile(path, file, 0o644); err != nil {
		t.Fatal(err)
	}
	if !try() || s.Mode() != ModeBar {
		t.Error("right size: not connected")
	}
}
