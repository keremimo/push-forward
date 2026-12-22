package plugins

// disk.go: file access for a root process in folders user ableton can write.
// os.Root keeps us inside; enter also refuses links to other places inside.

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
)

// under: path relative to base. Error when it is not below or equal to base.
func under(base, path string) (string, error) {
	rel, err := filepath.Rel(base, path)
	if err != nil || !filepath.IsLocal(rel) {
		return "", fmt.Errorf("%s is outside %s", path, base)
	}
	return rel, nil
}

// enter opens folder name in r. Never through a link, also when swapped midway.
func enter(r *os.Root, name string) (*os.Root, error) {
	was, err := r.Lstat(name)
	if err != nil {
		return nil, err
	}
	odd := fmt.Errorf("%s is not a plain folder", filepath.Join(r.Name(), name))
	if !was.IsDir() {
		return nil, odd
	}
	sub, err := r.OpenRoot(name)
	if err != nil {
		return nil, err
	}
	if is, err := sub.Stat("."); err != nil || !os.SameFile(was, is) {
		sub.Close()
		return nil, odd
	}
	return sub, nil
}

// openDir opens base/rel, folder by folder. base is trusted. With made,
// missing folders are created, and made gets each, open. Not by name: user
// ableton can swap a name in own folders.
func openDir(base, rel string, made func(*os.Root) error) (*os.Root, error) {
	r, err := os.OpenRoot(base)
	if err != nil || rel == "." {
		return r, err
	}
	for part := range strings.SplitSeq(rel, string(filepath.Separator)) {
		isNew := false
		if made != nil {
			err := r.Mkdir(part, 0o755)
			isNew = err == nil
			if err != nil && !errors.Is(err, fs.ErrExist) {
				r.Close()
				return nil, err
			}
		}
		next, err := enter(r, part)
		if err == nil && isNew {
			if err = errors.Join(next.Chmod(".", 0o755), made(next)); err != nil { // umask
				next.Close()
			}
		}
		r.Close()
		if err != nil {
			return nil, err
		}
		r = next
	}
	return r, nil
}

func (s *Store) openJob(dir string) (*os.Root, error) {
	rel, err := under(filepath.Join(s.Dir, "tmp"), dir)
	if err != nil {
		return nil, err
	}
	return openDir(s.Dir, filepath.Join("tmp", rel), nil)
}

// openPresets opens PresetRoot/rel. Base is the User Library.
func (s *Store) openPresets(rel string, made func(*os.Root) error) (*os.Root, error) {
	top, err := under(s.Library, s.PresetRoot)
	if err != nil {
		return nil, err
	}
	return openDir(s.Library, filepath.Join(top, rel), made)
}

// ChownTo: the real Store.Chown. By open folder, so a swapped parent does
// not matter. Does not follow a link.
func ChownTo(uid, gid int) func(*os.Root, string) error {
	return func(r *os.Root, name string) error { return r.Lchown(name, uid, gid) }
}

func entries(r *os.Root) ([]fs.DirEntry, error) { return fs.ReadDir(r.FS(), ".") }

// openRegular: no link, no FIFO that blocks us.
func openRegular(r *os.Root, name string) (*os.File, error) {
	was, err := r.Lstat(name)
	if err != nil {
		return nil, err
	}
	odd := fmt.Errorf("%s is not a plain file", filepath.Join(r.Name(), name))
	if !was.Mode().IsRegular() {
		return nil, odd
	}
	f, err := r.OpenFile(name, os.O_RDONLY|syscall.O_NONBLOCK, 0)
	if err != nil {
		return nil, err
	}
	if is, err := f.Stat(); err != nil || !os.SameFile(was, is) {
		f.Close()
		return nil, odd
	}
	return f, nil
}

func hashOf(b []byte) string { h := sha256.Sum256(b); return hex.EncodeToString(h[:]) }

func hashFile(r *os.Root, name string) (string, error) {
	return hashFileCtx(context.Background(), r, name)
}

// ctxReader ends a long read when ctx does.
type ctxReader struct {
	ctx context.Context
	io.Reader
}

func (r ctxReader) Read(p []byte) (int, error) {
	if err := r.ctx.Err(); err != nil {
		return 0, err
	}
	return r.Reader.Read(p)
}

func hashFileCtx(ctx context.Context, r *os.Root, name string) (string, error) {
	f, err := openRegular(r, name)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, ctxReader{ctx, f}); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

// copyFile gives the hash of what was written. A copy, not a rename: source
// may be a hard link, or still open for writing.
func copyFile(to, from *os.Root, name string) (string, error) {
	in, err := openRegular(from, name)
	if err != nil {
		return "", err
	}
	defer in.Close()
	out, err := to.OpenFile(name, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
	if err != nil {
		return "", err
	}
	h := sha256.New()
	_, err = io.Copy(io.MultiWriter(out, h), in)
	mode := os.FileMode(0o644)
	if fi, e := in.Stat(); e == nil && fi.Mode()&0o100 != 0 {
		mode = 0o755
	}
	if err = errors.Join(err, out.Chmod(mode), out.Close()); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

// copyTree copies from to a new folder name in to. Plain files and folders only.
func copyTree(to *os.Root, name string, from *os.Root) error {
	if err := to.Mkdir(name, 0o755); err != nil {
		return err
	}
	dir, err := enter(to, name)
	if err != nil {
		return err
	}
	defer dir.Close()
	if err := dir.Chmod(".", 0o755); err != nil { // umask
		return err
	}
	list, err := entries(from)
	if err != nil {
		return err
	}
	for _, e := range list {
		if !e.IsDir() {
			if _, err := copyFile(dir, from, e.Name()); err != nil {
				return err
			}
			continue
		}
		sub, err := enter(from, e.Name())
		if err != nil {
			return err
		}
		err = copyTree(dir, e.Name(), sub)
		sub.Close()
		if err != nil {
			return err
		}
	}
	return nil
}

// chownTree hands over r. Folder after what is in it: see place.
func (s *Store) chownTree(r *os.Root) error {
	list, err := entries(r)
	if err != nil {
		return err
	}
	for _, e := range list {
		if !e.IsDir() {
			if err := s.Chown(r, e.Name()); err != nil {
				return err
			}
			continue
		}
		sub, err := enter(r, e.Name())
		if err != nil {
			return err
		}
		err = s.chownTree(sub)
		sub.Close()
		if err != nil {
			return err
		}
	}
	return s.Chown(r, ".")
}

// var: tests
var syncDir = func(r *os.Root) error {
	f, err := r.Open(".")
	if err != nil {
		return err
	}
	defer f.Close()
	return f.Sync()
}

// writeSynced replaces file, safe over power loss. Only for our own folders.
func writeSynced(file string, data []byte) error {
	dir := filepath.Dir(file)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	tmp := file + ".tmp"
	f, err := os.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0o644)
	if err != nil {
		return err
	}
	_, err = f.Write(data)
	if err = errors.Join(err, f.Chmod(0o644), f.Sync(), f.Close()); err == nil {
		err = os.Rename(tmp, file)
	}
	if err != nil {
		os.Remove(tmp)
		return err
	}
	r, err := os.OpenRoot(dir)
	if err != nil {
		return err
	}
	defer r.Close()
	return syncDir(r)
}

// hashTree: one hash over sorted relative paths and contents of a bundle.
// Links and special files are an error.
func hashTree(dir string) (string, error) { return hashTreeCtx(context.Background(), dir) }

func hashTreeCtx(ctx context.Context, dir string) (string, error) {
	base, err := os.OpenRoot(filepath.Dir(dir))
	if err != nil {
		return "", err
	}
	defer base.Close()
	r, err := enter(base, filepath.Base(dir))
	if err != nil {
		return "", err
	}
	defer r.Close()
	var files []string
	err = fs.WalkDir(r.FS(), ".", func(p string, d fs.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		if !d.Type().IsRegular() {
			return fmt.Errorf("%s is a link or special file", filepath.Join(dir, p))
		}
		files = append(files, p)
		return nil
	})
	if err != nil {
		return "", err
	}
	slices.Sort(files)
	all := sha256.New()
	for _, p := range files {
		h, err := hashFileCtx(ctx, r, p)
		if err != nil {
			return "", err
		}
		fmt.Fprintf(all, "%d %s %s\n", len(p), p, h)
	}
	return hex.EncodeToString(all.Sum(nil)), nil
}
