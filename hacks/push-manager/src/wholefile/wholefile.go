// Package wholefile replaces a file so that a power cut leaves the whole old or
// the whole new one, never an empty or half one.
package wholefile

import (
	"bytes"
	"log"
	"os"
	"path/filepath"
	"syscall"
)

// Steps of Write, in order. Rename before data is on disk = empty file after
// power cut. Folder not synced = old file can come back.
const (
	WriteNew   = "write"
	Sync       = "sync"
	Rename     = "rename"
	SyncFolder = "sync folder"
)

// Before is for tests: called before each step of Write. Error = step fails.
var Before func(step, path string) error

// Write puts data at path. Folder must be there. like: file whose owner the new
// one gets, nil = ours. Owner is best effort: off Push we are not root.
func Write(path string, data []byte, mode os.FileMode, like os.FileInfo) error {
	before := func(step string) error {
		if Before == nil {
			return nil
		}
		return Before(step, path)
	}
	if err := before(WriteNew); err != nil {
		return err
	}
	dir, base := filepath.Split(path)
	if dir == "" {
		dir = "."
	}
	tmp, err := os.CreateTemp(dir, "."+base+".*")
	if err != nil {
		return err
	}
	defer func() {
		if tmp != nil { // not renamed
			_ = tmp.Close()
			_ = os.Remove(tmp.Name())
		}
	}()
	if _, err := tmp.Write(data); err != nil {
		return err
	}
	if err := tmp.Chmod(mode.Perm()); err != nil {
		return err
	}
	if like != nil {
		if s, ok := like.Sys().(*syscall.Stat_t); ok {
			_ = tmp.Chown(int(s.Uid), int(s.Gid))
		}
	}
	if err := before(Sync); err != nil {
		return err
	}
	if err := tmp.Sync(); err != nil {
		return err
	}
	if err := before(Rename); err != nil {
		return err
	}
	if err := os.Rename(tmp.Name(), path); err != nil {
		return err
	}
	_ = tmp.Close()
	tmp = nil
	if err = before(SyncFolder); err == nil {
		err = syncFolder(dir)
	}
	if err != nil {
		// Too late to say no: our content is there. Only a power cut now can lose it
		if now, bad := os.ReadFile(path); bad == nil && bytes.Equal(now, data) {
			log.Printf("%s: in place, but its folder: %v", path, err)
			return nil
		}
	}
	return err
}

func syncFolder(dir string) error {
	d, err := os.Open(dir)
	if err != nil {
		return err
	}
	defer d.Close()
	return d.Sync()
}
