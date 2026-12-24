package plugins

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"syscall"
)

// ErrOwned: another program works with the plugins, or the one before still ends.
var ErrOwned = errors.New("another program works with the plugins")

// OwnerLock makes this program the owner of dir, and of all that belongs to plugins: only the owner
// reads and writes there. The Rust part takes the same lock. The kernel frees it when we end, also
// after a kill. Keep release as long as the lock is needed: when nobody has it any more, the garbage
// collector closes the file, and the lock is gone. It does not wait: errors.Is(err, ErrOwned) = try again.
func OwnerLock(dir string) (release func(), err error) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, err
	}
	f, err := os.OpenFile(filepath.Join(dir, "owner.lock"), os.O_RDWR|os.O_CREATE|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0o644)
	if err != nil {
		return nil, err
	}
	for {
		err = syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
		if err != syscall.EINTR {
			break
		}
	}
	if err != nil {
		f.Close()
		if err == syscall.EWOULDBLOCK {
			return nil, ErrOwned
		}
		return nil, fmt.Errorf("owner.lock: %w", err)
	}
	return func() { f.Close() }, nil
}
