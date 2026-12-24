package main

import (
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"mime/multipart"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"sync"
	"syscall"
	"time"

	"golang.org/x/sys/unix"
)

// FileOps handles filesystem operations within allowed roots.
// Path is checked twice: as text (SafePath), then with its links followed
// (look). After that only os.Root is used: a link put in between cannot lead
// out of the root.
type FileOps struct {
	allowedRoots []string
	showHidden   bool
}

func NewFileOps(roots []string, showHidden bool) *FileOps {
	clean := make([]string, len(roots))
	for i, r := range roots {
		clean[i] = filepath.Clean(r)
	}
	return &FileOps{allowedRoots: clean, showHidden: showHidden}
}

// Entry represents a single filesystem entry in a directory listing
type Entry struct {
	Name         string    `json:"name"`
	Path         string    `json:"path"`
	IsDir        bool      `json:"is_dir"`
	Size         int64     `json:"size"`
	ModTime      time.Time `json:"mod_time"`
	Extension    string    `json:"extension,omitempty"`
}

// SafePath checks the text of a path against allowed roots. Links: look.
// Returns cleaned absolute path if allowed, error otherwise.
func (f *FileOps) SafePath(raw string) (string, error) {
	// Clean and make absolute
	clean := filepath.Clean(raw)

	// Must fall under at least one allowed root
	for _, root := range f.allowedRoots {
		// filepath.Rel returns a path without ".." if clean is under root
		rel, err := filepath.Rel(root, clean)
		if err != nil {
			continue
		}
		if !strings.HasPrefix(rel, "..") {
			return clean, nil
		}
	}

	return "", fmt.Errorf("path not allowed: %s (must be under an allowed root)", raw)
}

// var: tests
var (
	advancedRoot = "/data"      // the tree that Advanced mode can read
	mediaRoot    = "/run/media" // each name in it is a drive, and counts as a root
)

// ReadPath is SafePath for read-only calls (list, download). With advanced
// set, any path under advancedRoot passes. Writes never use it: they stay
// on SafePath.
func (f *FileOps) ReadPath(raw string, advanced bool) (string, error) {
	if advanced {
		clean := filepath.Clean(raw)
		if rel, err := filepath.Rel(advancedRoot, clean); err == nil && !strings.HasPrefix(rel, "..") {
			return clean, nil
		}
	}
	return f.SafePath(raw)
}

var (
	errLinkOut  = errors.New("This link leads out of the folders that Push Manager may use.")
	errNotPlain = errors.New("This is not a plain file.")
	errMounted  = errors.New("Another disk is mounted in this folder. Nothing was deleted.")
)

// place: one path, found. Root is the real folder of an allowed root, or of one
// drive, rel the path below it, without links.
type place struct {
	*os.Root
	rel   string
	drive bool // can be pulled out: see saver
}

// look finds a path and follows its links. last=false: not the last name, for
// all that acts on the name itself (delete, rename, new file). What is not
// there yet stays as it is. Caller closes.
func (f *FileOps) look(raw string, last, advanced bool) (*place, error) {
	safe, err := f.ReadPath(raw, advanced)
	if err != nil {
		return nil, err
	}
	return f.lookReal(safe, last || slices.Contains(f.allowedRoots, safe), advanced)
}

// lookReal is look without the check of the text.
func (f *FileOps) lookReal(path string, last, advanced bool) (*place, error) {
	real, err := realPath(path, last)
	if err != nil {
		return nil, err
	}
	roots := f.allowedRoots
	if advanced {
		roots = append(slices.Clone(roots), advancedRoot)
	}
	refused := errLinkOut
	for _, root := range roots {
		dir, err := filepath.EvalSymlinks(root)
		if err != nil { // not there: then the path is not either, and no link leads out
			if dir, err := realPath(root, true); err == nil {
				if _, in := beneath(dir, real); in {
					refused = &fs.PathError{Op: "open", Path: path, Err: fs.ErrNotExist}
				}
			}
			continue
		}
		if rel, ok := beneath(dir, real); ok {
			// Each drive is its own root: a link swapped in cannot lead to another one.
			if drive, rest, in := strings.Cut(rel, "/"); in && root == mediaRoot {
				if r, err := os.OpenRoot(filepath.Join(dir, drive)); err == nil {
					return &place{Root: r, rel: rest}, nil
				}
			}
			r, err := os.OpenRoot(dir)
			if err != nil {
				return nil, err
			}
			return &place{Root: r, rel: rel}, nil
		}
	}
	return nil, refused
}

func realPath(path string, last bool) (string, error) {
	if !last {
		dir, err := realPath(filepath.Dir(path), true)
		return filepath.Join(dir, filepath.Base(path)), err
	}
	for dir, rest := path, ""; ; dir, rest = filepath.Dir(dir), filepath.Join(filepath.Base(dir), rest) {
		_, err := os.Lstat(dir)
		if errors.Is(err, fs.ErrNotExist) && dir != filepath.Dir(dir) {
			continue
		}
		if err != nil {
			return "", err
		}
		real, err := filepath.EvalSymlinks(dir)
		return filepath.Join(real, rest), err
	}
}

// beneath: path is dir, or in it.
func beneath(dir, path string) (rel string, ok bool) {
	rel, err := filepath.Rel(dir, path)
	return rel, err == nil && rel != ".." && !strings.HasPrefix(rel, "../")
}

// protected: a root, a folder with a root in it, or a drive. Never deleted or
// renamed: that would empty a whole drive. A plain file beside the drives is none.
func (f *FileOps) protected(p *place) bool {
	path := filepath.Join(p.Name(), p.rel)
	if media, err := filepath.EvalSymlinks(mediaRoot); err == nil && filepath.Dir(path) == media {
		info, err := p.Lstat(p.rel)
		return err != nil || !info.Mode().IsRegular()
	}
	return slices.ContainsFunc(f.allowedRoots, func(root string) bool {
		real, err := filepath.EvalSymlinks(root)
		_, in := beneath(path, real)
		return err == nil && in
	})
}

// openPlain opens a file to read. A pipe would hold us forever.
func (p *place) openPlain(rel string) (*os.File, error) {
	file, err := p.OpenFile(rel, os.O_RDONLY|syscall.O_NONBLOCK, 0)
	if errors.Is(err, unix.ENXIO) { // socket
		return nil, errNotPlain
	}
	if err != nil {
		return nil, err
	}
	info, err := file.Stat()
	if err == nil && !info.Mode().IsRegular() {
		err = errNotPlain
	}
	if err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

// openIn opens a file that walk found. A link to a file in the allowed roots
// counts as that file.
func (f *FileOps) openIn(p *place, rel string, info fs.FileInfo) (*os.File, error) {
	if info.Mode()&fs.ModeSymlink == 0 {
		return p.openPlain(rel)
	}
	to, err := f.lookReal(filepath.Join(p.Name(), rel), true, false)
	if err != nil {
		return nil, err
	}
	defer to.Close()
	return to.openPlain(to.rel)
}

// readDir gives the entries by name.
func (p *place) readDir(rel string) ([]fs.DirEntry, error) {
	dir, err := p.OpenFile(rel, os.O_RDONLY|syscall.O_DIRECTORY, 0)
	if err != nil {
		return nil, err
	}
	defer dir.Close()
	entries, err := dir.ReadDir(-1)
	slices.SortFunc(entries, func(a, b fs.DirEntry) int { return strings.Compare(a.Name(), b.Name()) })
	return entries, err
}

// walk is filepath.Walk on a place: folder first, links not followed.
func (p *place) walk(rel string, visit func(rel string, info fs.FileInfo) error) error {
	info, err := p.Lstat(rel)
	if err == nil {
		err = visit(rel, info)
	}
	if err != nil || !info.IsDir() {
		return err
	}
	entries, err := p.readDir(rel)
	if err != nil {
		return err
	}
	for _, e := range entries {
		if err := p.walk(filepath.Join(rel, e.Name()), visit); err != nil {
			return err
		}
	}
	return nil
}

// fileOwner of new files and folders: that of the folder they go in.
type fileOwner struct{ uid, gid int }

// give: whatever our umask is. FAT keeps no owner: not worth a line each time.
func (o fileOwner) give(file *os.File, mode fs.FileMode) {
	if err := errors.Join(file.Chown(o.uid, o.gid), file.Chmod(mode)); err != nil && !errors.Is(err, fs.ErrPermission) {
		log.Printf("owner of %s: %v", file.Name(), err)
	}
}

// newFolders: a folder is there for a moment before it has its owner and mode.
// Who makes folders waits, so sees finished ones only. Never held for data.
var newFolders sync.Mutex

// mkdir makes one folder. Owner is set on the opened folder, not by name. The
// setgid bit comes from the folder above, and stays. Caller holds newFolders.
func (p *place) mkdir(rel string, mode fs.FileMode, o fileOwner) error {
	if err := p.Mkdir(rel, 0o700); err != nil {
		return err
	}
	dir, err := p.OpenFile(rel, os.O_RDONLY|syscall.O_DIRECTORY, 0)
	if err != nil {
		return err
	}
	defer dir.Close()
	info, err := dir.Stat()
	if err != nil {
		return err
	}
	o.give(dir, mode|info.Mode()&fs.ModeSetgid)
	return nil
}

// mkdirs makes all folders of rel that are not there. Gives the owner of the
// deepest one that was there, new ones have it too.
func (p *place) mkdirs(rel string) (o fileOwner, err error) {
	newFolders.Lock()
	defer newFolders.Unlock()
	at := "."
	for _, name := range append([]string{"."}, strings.Split(rel, "/")...) {
		at = filepath.Join(at, name)
		info, err := p.Stat(at)
		if errors.Is(err, fs.ErrNotExist) {
			if err = p.mkdir(at, 0o755, o); err == nil {
				continue
			}
			if errors.Is(err, fs.ErrExist) { // another program was faster
				info, err = p.Stat(at)
			}
		}
		if err != nil {
			return o, err
		}
		if !info.IsDir() {
			return o, &fs.PathError{Op: "mkdir", Path: at, Err: syscall.ENOTDIR}
		}
		if st, ok := info.Sys().(*syscall.Stat_t); ok {
			o = fileOwner{int(st.Uid), int(st.Gid)}
		}
	}
	return o, nil
}

// syncFile: var for tests
var syncFile = (*os.File).Sync

// put writes a file: first under a random name beside it, then in its place.
// The folder stays open: somebody may move it meanwhile.
func (p *place) put(rel string, from io.Reader, o fileOwner, replace bool) error {
	root, err := p.OpenRoot(filepath.Dir(rel))
	if err != nil {
		return err
	}
	defer root.Close()
	dir := &place{Root: root, rel: filepath.Base(rel)}
	tmp := ".push-upload-" + rand.Text()
	file, err := dir.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	_, err = io.Copy(file, from)
	old := false
	if err == nil {
		o.give(file, 0o644)
		// Power cut after the rename: old or new file, not an empty one. New files
		// have nothing to lose, and a sync costs time.
		if _, e := dir.Lstat(dir.rel); e == nil && replace {
			old = true
			err = syncFile(file)
		}
	}
	if err == nil && replace {
		err = dir.Rename(tmp, dir.rel)
	} else if err == nil {
		err = renameNew(dir, tmp, dir, dir.rel)
	}
	if err != nil {
		_ = dir.Remove(tmp)
	} else if old && p.drive {
		// FAT: the name still points to the old data, which is free now. Only a sync of
		// the moved file writes the new start. Not later: the sync of the next file
		// would tell the disk that the old data is free, and both files are lost.
		if e := syncFile(file); e != nil { // the new name is in place already
			err = notSaved(e)
		}
	}
	if e := file.Close(); err == nil {
		err = e
	}
	return err
}

// saver: what a request changed on a drive is on the drive before the answer.
// Holds one opened folder for each disk, opened before the first write: the
// kernel tells a write error only to who had the disk open.
// Not for the disk of /data: nobody pulls it out, and Live records there. It is
// ext4: after a power cut a name has the old or the new file (see put).
type saver map[uint64]*os.File

// watch comes before the first change in folder rel. What is not there yet
// will be on the disk of the folder above.
func (s saver) watch(p *place, rel string) error {
	dir, err := p.OpenFile(rel, os.O_RDONLY|syscall.O_DIRECTORY, 0)
	for errors.Is(err, fs.ErrNotExist) && rel != "." {
		rel = filepath.Dir(rel)
		dir, err = p.OpenFile(rel, os.O_RDONLY|syscall.O_DIRECTORY, 0)
	}
	if err != nil {
		return err
	}
	var disk, data unix.Stat_t
	if err := unix.Fstat(int(dir.Fd()), &disk); err != nil {
		dir.Close()
		return err
	}
	p.drive = unix.Stat(advancedRoot, &data) != nil || data.Dev != disk.Dev
	if !p.drive || s[uint64(disk.Dev)] != nil {
		return dir.Close()
	}
	s[uint64(disk.Dev)] = dir
	return nil
}

// settle ends the request, also one that failed: a part of it can be done.
func (s saver) settle(err error) error {
	for _, dir := range s {
		e := saveDisk(dir)
		dir.Close()
		if err == nil && e != nil {
			err = notSaved(e)
		}
	}
	return err
}

// notSaved: the change is made, but maybe not on the drive.
func notSaved(err error) error {
	return fmt.Errorf("The drive reported an error while saving. The change may be lost or not complete: %w", err)
}

// saveDisk: syncfs for all files, folders and names in one go. It leaves them in
// the drive's own memory (FAT), fsync empties that. var: tests.
var saveDisk = func(dir *os.File) error {
	if err := unix.Syncfs(int(dir.Fd())); err != nil {
		return os.NewSyscallError("syncfs", err)
	}
	return dir.Sync()
}

// renameNew never replaces. Also from one root to another, so not
// os.Root.Rename. Acts on two opened folders and two names.
func renameNew(p *place, from string, to *place, name string) error {
	a, err := p.Open(filepath.Dir(from))
	if err != nil {
		return err
	}
	defer a.Close()
	b, err := to.Open(filepath.Dir(name))
	if err != nil {
		return err
	}
	defer b.Close()
	oldFd, oldName, newFd, newName := int(a.Fd()), filepath.Base(from), int(b.Fd()), filepath.Base(name)
	err = unix.Renameat2(oldFd, oldName, newFd, newName, unix.RENAME_NOREPLACE)
	if err == unix.EINVAL || err == unix.ENOSYS || err == unix.EOPNOTSUPP { // this disk cannot: look, then rename
		if _, e := to.Lstat(name); e == nil {
			err = unix.EEXIST
		} else {
			err = unix.Renameat(oldFd, oldName, newFd, newName)
		}
	}
	if err != nil {
		return &os.LinkError{Op: "rename", Old: filepath.Join(p.Name(), from), New: filepath.Join(to.Name(), name), Err: err}
	}
	return nil
}

// InRoots reports whether path is under an allowed root.
func (f *FileOps) InRoots(path string) bool {
	_, err := f.SafePath(path)
	return err == nil
}

// List returns directory entries for the given path. Advanced mode lists
// any directory and shows hidden entries.
func (f *FileOps) List(dir string, advanced bool) ([]Entry, error) {
	safe, err := f.ReadPath(dir, advanced)
	if err != nil {
		return nil, err
	}

	p, err := f.look(dir, true, advanced)
	if err != nil {
		return nil, err
	}
	defer p.Close()

	info, err := p.Stat(p.rel)
	if err != nil {
		return nil, err
	}
	if !info.IsDir() {
		return nil, fmt.Errorf("not a directory: %s", dir)
	}

	dirEntries, err := p.readDir(p.rel)
	if err != nil {
		return nil, err
	}

	entries := make([]Entry, 0, len(dirEntries))
	for _, de := range dirEntries {
		name := de.Name()

		// Skip hidden files unless enabled
		if !advanced && !f.showHidden && strings.HasPrefix(name, ".") {
			continue
		}

		// Under /run/media, skip swap partition mounts (e.g. "swap1-nvme0n1p2")
		if safe == mediaRoot && strings.HasPrefix(name, "swap") {
			continue
		}

		info, err := de.Info()
		if err != nil {
			continue // skip unreadable entries
		}

		fullPath := filepath.Join(safe, name)
		ext := ""
		if !de.IsDir() {
			ext = strings.ToLower(filepath.Ext(name))
		}

		entries = append(entries, Entry{
			Name:      name,
			Path:      fullPath,
			IsDir:     de.IsDir(),
			Size:      info.Size(),
			ModTime:   info.ModTime(),
			Extension: ext,
		})
	}

	// Sort: directories first, then files, both alphabetically
	sort.Slice(entries, func(i, j int) bool {
		if entries[i].IsDir != entries[j].IsDir {
			return entries[i].IsDir
		}
		return strings.ToLower(entries[i].Name) < strings.ToLower(entries[j].Name)
	})

	return entries, nil
}

// ownerOf returns the uid/gid of path's owner, or -1/-1 on error.
func ownerOf(path string) (uid, gid int) {
	var st syscall.Stat_t
	if err := syscall.Stat(path, &st); err != nil {
		return -1, -1
	}
	return int(st.Uid), int(st.Gid)
}

// Upload saves the files of one form. Gives the names that are stored.
func (f *FileOps) Upload(dir string, files []*multipart.FileHeader, relPath string) (names []string, err error) {
	s := saver{}
	defer func() { err = s.settle(err) }()
	for _, fh := range files {
		name, err := f.uploadOne(s, dir, fh, relPath)
		if err != nil {
			return names, err
		}
		names = append(names, name)
	}
	return names, nil
}

// uploadOne saves an uploaded file, optionally preserving a relative
// subdirectory path (e.g. "MyProject/Samples/kick.wav" from a folder upload).
// relPath must be a clean relative path with no ".." components.
func (f *FileOps) uploadOne(s saver, dir string, fh *multipart.FileHeader, relPath string) (string, error) {
	safeDir, err := f.SafePath(dir)
	if err != nil {
		return "", err
	}

	var destPath string
	if relPath != "" && relPath != "." {
		// Validate: no absolute path, no traversal
		rel := filepath.Clean(relPath)
		if filepath.IsAbs(rel) || strings.HasPrefix(rel, "..") {
			return "", fmt.Errorf("invalid relative path: %s", relPath)
		}
		destPath = filepath.Join(safeDir, rel)
	} else {
		// Plain upload: sanitise filename only
		filename := filepath.Base(fh.Filename)
		if filename == "." || filename == "/" || filename == "" {
			return "", fmt.Errorf("invalid filename")
		}
		destPath = filepath.Join(safeDir, filename)
	}

	p, err := f.look(destPath, false, false)
	if err != nil {
		return "", fmt.Errorf("destination not allowed: %w", err)
	}
	defer p.Close()
	if err := s.watch(p, filepath.Dir(p.rel)); err != nil {
		return "", err
	}

	// Create intermediate directories (needed for folder uploads)
	o, err := p.mkdirs(filepath.Dir(p.rel))
	if err != nil {
		return "", fmt.Errorf("create dir: %w", err)
	}

	src, err := fh.Open()
	if err != nil {
		return "", fmt.Errorf("open upload: %w", err)
	}
	defer src.Close()

	if err := p.put(p.rel, src, o, true); err != nil {
		return "", fmt.Errorf("write file: %w", err)
	}
	return filepath.Base(destPath), nil
}

// Delete removes a file or an empty directory. A link: only the link.
func (f *FileOps) Delete(path string) error { return f.remove(path, false) }

// DeleteAll removes a file or entire directory tree. Links in it are removed,
// not followed.
func (f *FileOps) DeleteAll(path string) error { return f.remove(path, true) }

func (f *FileOps) remove(path string, tree bool) error {
	p, err := f.look(path, false, false)
	if err != nil {
		return err
	}
	defer p.Close()
	if f.protected(p) {
		return fmt.Errorf("cannot delete an allowed root directory or a drive")
	}
	// From here on one opened folder and one name: what is checked is deleted.
	parent, err := p.OpenRoot(filepath.Dir(p.rel))
	if err == nil {
		defer parent.Close()
		s, in := saver{}, &place{Root: parent, rel: filepath.Base(p.rel)}
		if err = s.watch(in, "."); err == nil {
			err = s.settle(removeIn(in, path, tree))
		}
	}
	if tree && errors.Is(err, fs.ErrNotExist) { // as os.RemoveAll
		return nil
	}
	return err
}

func removeIn(p *place, path string, tree bool) error {
	info, err := p.Lstat(p.rel)
	if err != nil {
		return err
	}
	if info.IsDir() && !tree {
		// Only remove empty directories for safety
		entries, err := p.readDir(p.rel)
		if err != nil {
			return err
		}
		if len(entries) > 0 {
			return fmt.Errorf("directory not empty: %s", path)
		}
	}
	if !tree {
		return p.Remove(p.rel)
	}
	dir, err := p.Open(".")
	if err != nil {
		return err
	}
	defer dir.Close()
	mount, _, err := mountOf(int(dir.Fd()), "")
	if err != nil {
		return err
	}
	if err := oneMount(int(dir.Fd()), p.rel, mount); err != nil {
		return err
	}
	return p.RemoveAll(p.rel)
}

// oneMount: errMounted if name in the opened folder, or anything below it, is on
// another mount. Works on opened folders only, follows no link.
func oneMount(dir int, name string, mount uint64) error {
	m, isDir, err := mountOf(dir, name)
	if err != nil {
		return err
	}
	if m != mount {
		return errMounted
	}
	if !isDir {
		return nil
	}
	fd, err := unix.Openat(dir, name, unix.O_RDONLY|unix.O_DIRECTORY|unix.O_NOFOLLOW|unix.O_CLOEXEC, 0)
	if err != nil {
		return &fs.PathError{Op: "open", Path: name, Err: err}
	}
	sub := os.NewFile(uintptr(fd), name)
	defer sub.Close()
	for {
		names, err := sub.Readdirnames(1000)
		for _, n := range names {
			if err := oneMount(fd, n, mount); err != nil && !errors.Is(err, fs.ErrNotExist) {
				return err
			}
		}
		if err == io.EOF {
			return nil
		}
		if err != nil {
			return err
		}
	}
}

// mountOf gives the mount that name in an opened folder is on, "" the folder
// itself. A bind mount from the same disk has its own number too. Kernel before
// 5.8 does not know it: number of the disk instead.
func mountOf(dir int, name string) (mount uint64, isDir bool, err error) {
	var st unix.Statx_t
	err = unix.Statx(dir, name, unix.AT_SYMLINK_NOFOLLOW|unix.AT_NO_AUTOMOUNT|unix.AT_EMPTY_PATH, unix.STATX_TYPE|unix.STATX_MNT_ID, &st)
	if err != nil {
		return 0, false, &fs.PathError{Op: "statx", Path: name, Err: err}
	}
	isDir = st.Mode&unix.S_IFMT == unix.S_IFDIR
	if st.Mask&unix.STATX_MNT_ID == 0 {
		return unix.Mkdev(st.Dev_major, st.Dev_minor), isDir, nil
	}
	return st.Mnt_id, isDir, nil
}

// Copy copies src to dst (both must be within allowed roots).
// dst must not already exist.
func (f *FileOps) Copy(srcPath, dstPath string) (err error) {
	src, err := f.look(srcPath, true, false)
	if err != nil {
		return err
	}
	defer src.Close()
	dst, err := f.look(dstPath, false, false)
	if err != nil {
		return err
	}
	defer dst.Close()
	exists := fmt.Errorf("destination already exists: %s", filepath.Base(dstPath))
	if _, err := dst.Lstat(dst.rel); err == nil {
		return exists
	}

	// List first: a copy into itself must end, and a link that cannot be
	// copied stops it before anything is written.
	type item struct {
		rel  string
		info fs.FileInfo
	}
	var items []item
	err = src.walk(src.rel, func(rel string, info fs.FileInfo) error {
		items = append(items, item{rel, info})
		if info.IsDir() || info.Mode().IsRegular() {
			return nil
		}
		file, err := f.openIn(src, rel, info)
		if err != nil {
			return fmt.Errorf("%s: %w", info.Name(), err)
		}
		return file.Close()
	})
	if err != nil {
		return err
	}

	s := saver{}
	defer func() { err = s.settle(err) }()
	if err := s.watch(dst, filepath.Dir(dst.rel)); err != nil {
		return err
	}
	o, err := dst.mkdirs(filepath.Dir(dst.rel))
	if err != nil {
		return err
	}
	for _, it := range items {
		sub, err := filepath.Rel(src.rel, it.rel)
		if err != nil {
			return err
		}
		to, top := filepath.Join(dst.rel, sub), sub == "."
		if it.info.IsDir() {
			newFolders.Lock()
			err = dst.mkdir(to, it.info.Mode()&(fs.ModePerm|fs.ModeSticky), o)
			newFolders.Unlock()
			if !top && errors.Is(err, fs.ErrExist) { // "A" and "a", on FAT
				err = nil
			}
		} else {
			err = f.copyFile(src, it.rel, it.info, dst, to, o, !top)
		}
		if top && errors.Is(err, fs.ErrExist) {
			return exists
		}
		if err != nil {
			return err
		}
	}
	return nil
}

func (f *FileOps) copyFile(src *place, rel string, info fs.FileInfo, dst *place, to string, o fileOwner, replace bool) error {
	in, err := f.openIn(src, rel, info)
	if err != nil {
		return err
	}
	defer in.Close()
	return dst.put(to, in, o, replace)
}

// Rename moves oldPath to newPath (both must be within allowed roots).
func (f *FileOps) Rename(oldPath, newPath string) (err error) {
	from, err := f.look(oldPath, false, false)
	if err != nil {
		return err
	}
	defer from.Close()
	to, err := f.look(newPath, false, false)
	if err != nil {
		return err
	}
	defer to.Close()
	if f.protected(from) {
		return fmt.Errorf("cannot rename an allowed root directory or a drive")
	}
	inUse := fmt.Errorf("name already in use: %s", filepath.Base(newPath))
	if _, err := to.Lstat(to.rel); err == nil {
		return inUse
	}
	s := saver{}
	defer func() { err = s.settle(err) }()
	if err := errors.Join(s.watch(from, filepath.Dir(from.rel)), s.watch(to, filepath.Dir(to.rel))); err != nil {
		return err
	}
	err = renameNew(from, from.rel, to, to.rel)
	if errors.Is(err, fs.ErrExist) {
		return inUse
	}
	return err
}
