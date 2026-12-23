package main

import (
	"errors"
	"os"
	"syscall"
)

var fallocate = syscall.Fallocate // var: tests

// reserve makes f at least size bytes long, with real space on the disk. Truncate
// alone also works on a full disk, and then the first write through mmap is
// SIGBUS: push-manager dies. Never cuts or changes what is there, because the
// hook can have the file mapped.
func reserve(f *os.File, size int64) error {
	for {
		err := fallocate(int(f.Fd()), 0, 0, size)
		if err == syscall.EINTR {
			continue
		}
		if !errors.Is(err, errors.ErrUnsupported) { // EOPNOTSUPP, ENOSYS
			return err
		}
		st, err := f.Stat()
		if err != nil || st.Size() >= size {
			return err
		}
		return f.Truncate(size)
	}
}
