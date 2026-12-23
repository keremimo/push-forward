package main

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"time"
)

// useFiltFiles puts midiflt and midipass in dir, not mapped.
func useFiltFiles(t *testing.T, dir string) (files map[string]func() []byte) {
	t.Helper()
	oldFile, oldFilt, oldPass, oldCall := midiFiltFile, midiFiltData, midiPassData, fallocate
	oldFiltInfo, oldPassInfo := midiFiltInfo, midiPassInfo
	midiFiltInfo, midiPassInfo = nil, nil
	midiFiltFile, midiFiltData, midiPassData = filepath.Join(dir, "midiflt"), nil, nil
	t.Cleanup(func() {
		midiFiltFile, midiFiltData, midiPassData, fallocate = oldFile, oldFilt, oldPass, oldCall
		midiFiltInfo, midiPassInfo = oldFiltInfo, oldPassInfo
	})
	return map[string]func() []byte{
		midiFiltFile: func() []byte {
			midiFiltData, midiFiltLastAttempt = nil, time.Time{}
			return ensureMidiFilt()
		},
		midiPassFile(): func() []byte {
			midiPassData, midiPassLast = nil, time.Time{}
			return ensureMidiPass()
		},
	}
}

// Real full disk: docker run --tmpfs /full:size=64k -e FULL_DIR=/full
func TestFilterFilesOnAFullDisk(t *testing.T) {
	dir := os.Getenv("FULL_DIR")
	if dir == "" {
		t.Skip("no FULL_DIR")
	}
	for path, open := range useFiltFiles(t, dir) {
		if err := os.WriteFile(path, nil, 0o644); err != nil {
			t.Fatal(err)
		}
		fill := filepath.Join(dir, "fill")
		if err := os.WriteFile(fill, make([]byte, 1<<20), 0o644); !errors.Is(err, syscall.ENOSPC) {
			t.Fatalf("disk is not full: %v", err)
		}
		if open() != nil {
			t.Errorf("%s: mapped", path)
		}
		if err := os.Remove(fill); err != nil {
			t.Fatal(err)
		}
		if open() == nil {
			t.Errorf("%s: not mapped with space again", path)
		}
		// has its space: a full disk does not matter any more
		_ = os.WriteFile(fill, make([]byte, 1<<20), 0o644)
		if open() == nil {
			t.Errorf("%s: whole file, full disk: not mapped", path)
		}
		os.Remove(fill)
	}
}

func TestFilterFileSizes(t *testing.T) {
	for _, n := range []int{-1, 0, 15, 16, 40} { // 40: from a newer hook, can be mapped there
		for path, open := range useFiltFiles(t, t.TempDir()) {
			old := bytes.Repeat([]byte{7}, max(n, 0))
			if n >= 0 {
				if err := os.WriteFile(path, old, 0o644); err != nil {
					t.Fatal(err)
				}
			}
			if open() == nil {
				t.Errorf("%s, %d bytes: not mapped", path, n)
			}
			data, err := os.ReadFile(path)
			if err != nil || len(data) != max(n, 16) || n > 16 && !bytes.Equal(data[16:], old[16:]) {
				t.Errorf("%s, %d bytes: now %v %v", path, n, data, err)
			}
		}
	}
}

func TestReserve(t *testing.T) {
	useFiltFiles(t, t.TempDir())
	for name, c := range map[string]struct {
		errs []error
		size int64 // of the file after it. The stand-in does not grow it
		want error
	}{
		"interrupted twice": {[]error{syscall.EINTR, syscall.EINTR, nil}, 3, nil},
		"full":              {[]error{syscall.ENOSPC}, 3, syscall.ENOSPC},
		"broken":            {[]error{syscall.EIO}, 3, syscall.EIO},
		"not supported":     {[]error{syscall.EOPNOTSUPP}, 16, nil},
		"old kernel":        {[]error{syscall.ENOSYS}, 16, nil},
	} {
		f, err := os.Create(filepath.Join(t.TempDir(), "f"))
		if err != nil {
			t.Fatal(err)
		}
		f.WriteString("abc")
		calls := 0
		fallocate = func(fd int, mode uint32, off, n int64) error {
			if fd != int(f.Fd()) || mode != 0 || off != 0 || n != 16 {
				t.Errorf("%s: %d %d %d", name, mode, off, n)
			}
			calls++
			return c.errs[calls-1]
		}
		err = reserve(f, 16)
		st, _ := f.Stat()
		if !errors.Is(err, c.want) || calls != len(c.errs) || st.Size() != c.size {
			t.Errorf("%s: %v, %d calls, size %d", name, err, calls, st.Size())
		}
		f.Close()
	}
}
