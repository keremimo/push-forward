package plugins

// job.go: what Install and AddFiles share: work folder, limits, messages.

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
)

const minFree = 3 << 30

// All archives of one job together. var: tests.
var (
	jobBytes int64 = 2 << 30
	jobFiles       = 20000
)

// job: one Install or AddFiles. One at a time: the caller sees to that.
// Errors and notes are for the user: one sentence, detail after a colon.
type job struct {
	s      *Store
	ctx    context.Context
	report Report
	// in tmp/, made by root: downloads, bundles to place. Against broken archives
	// and links, not a hostile plugin: Dir's parent is ableton's on a real Push,
	// so ableton can rename what is in there
	dir   string
	work  string // in dir, user ableton writes: unpacked, converted
	n     int
	res   Result
	undos []func() error
	// what archives may still unpack
	bytesLeft int64
	filesLeft int
	noInfo    map[string]bool // bundles that failed their check
	// digests of the User Library, with what this job added. nil: not read yet
	have map[string]string
}

// oneLine: errors.Join and helpers make lines, the page shows a sentence.
func oneLine(s string) string {
	var parts []string
	for line := range strings.Lines(s) {
		if line = strings.TrimSpace(line); line != "" {
			parts = append(parts, line)
		}
	}
	return strings.Join(parts, "; ")
}

type lineError struct{ error }

func (e lineError) Error() string { return oneLine(e.error.Error()) }
func (e lineError) Unwrap() error { return e.error }

// run gives do a job folder. Error, also a stop: takes back what do did.
func (s *Store) run(ctx context.Context, report Report, do func(*job) error) (Result, error) {
	res, err := s.runJob(ctx, report, do)
	if err != nil {
		return Result{}, lineError{err}
	}
	return res, nil
}

func (s *Store) runJob(ctx context.Context, report Report, do func(*job) error) (Result, error) {
	j := &job{s: s, ctx: ctx, report: report, bytesLeft: jobBytes, filesLeft: jobFiles, noInfo: map[string]bool{}}
	if j.report == nil {
		j.report = func(string, int64, int64) {}
	}
	tmp := filepath.Join(s.Dir, "tmp")
	if err := os.MkdirAll(tmp, 0o755); err != nil {
		return Result{}, fmt.Errorf("The work folder cannot be made: %w", err)
	}
	if err := s.room(); err != nil {
		return Result{}, fmt.Errorf("Push cannot do this now: %w", err)
	}
	var err error
	if j.dir, err = os.MkdirTemp(tmp, "job-"); err == nil {
		defer os.RemoveAll(j.dir)
		j.work = filepath.Join(j.dir, "work")
		err = errors.Join(os.Chmod(j.dir, 0o755), s.workFolder(j.work))
	}
	if err != nil {
		return Result{}, fmt.Errorf("The work folder cannot be made: %w", err)
	}
	if err := do(j); err != nil {
		for _, undo := range slices.Backward(j.undos) {
			if e := undo(); e != nil {
				err = fmt.Errorf("%w (not all of it could be taken back: %v)", err, e)
			}
		}
		return Result{}, err
	}
	return j.res, nil
}

func (s *Store) workFolder(path string) error {
	if err := os.Mkdir(path, 0o755); err != nil {
		return err
	}
	r, err := s.openJob(path)
	if err != nil {
		return err
	}
	defer r.Close()
	return errors.Join(r.Chmod(".", 0o755), s.Chown(r, "."))
}

// room: half a sentence, for after a colon. Ask before each big write.
func (s *Store) room() error {
	ask := s.Free
	if ask == nil {
		ask = freeBytes
	}
	free, err := ask(filepath.Join(s.Dir, "tmp"))
	if err != nil {
		return fmt.Errorf("the free space cannot be read: %w", err)
	}
	if free < minFree {
		return fmt.Errorf("there is not enough free space, 3 GB are needed and %.1f GB are free", float64(free)/(1<<30))
	}
	return nil
}

func freeBytes(dir string) (uint64, error) {
	var st syscall.Statfs_t
	if err := syscall.Statfs(dir, &st); err != nil {
		return 0, err
	}
	return uint64(st.Bavail) * uint64(st.Bsize), nil
}

// step starts the next part, or ends the job when it was stopped.
func (j *job) step(name string) error {
	if err := j.stopped(); err != nil {
		return err
	}
	j.report(name, 0, 0)
	return nil
}

func (j *job) stopped() error {
	if err := j.ctx.Err(); err != nil {
		return fmt.Errorf("The job was stopped: %w", err)
	}
	return nil
}

func (j *job) path(dir, kind string) string {
	j.n++
	return filepath.Join(dir, fmt.Sprintf("%s-%d", kind, j.n))
}

// note says a thing once.
func (j *job) note(format string, a ...any) {
	if n := oneLine(fmt.Sprintf(format, a...)); !slices.Contains(j.res.Notes, n) {
		j.res.Notes = append(j.res.Notes, n)
	}
}

func count(n int, what string) string {
	if n == 1 {
		return "1 " + what
	}
	return fmt.Sprintf("%d %ss", n, what)
}

// download fetches and unpacks, only these globs. Gives the folder. what:
// starts the error sentence.
func (j *job) download(what, name, url, sum string, size int64, only []string) (string, error) {
	if err := j.step("Downloading " + name); err != nil {
		return "", err
	}
	file := j.path(j.dir, "download")
	defer os.Remove(file)
	err := j.s.fetch(j.ctx, url, sum, size, file, func(done, total int64) { j.report("Downloading "+name, done, total) })
	if err != nil {
		return "", j.failed(err, "%s could not be downloaded", what)
	}
	dir, err := j.unpack(name, file, only)
	if err != nil {
		return "", j.failed(err, "%s could not be unpacked", what)
	}
	return dir, nil
}

func (j *job) unpack(name, file string, only []string) (string, error) {
	if err := j.step("Unpacking " + name); err != nil {
		return "", err
	}
	if err := j.s.room(); err != nil {
		return "", err
	}
	dir := j.path(j.work, "in")
	args := []string{"unpack", file, dir, fmt.Sprintf("--max-bytes=%d", j.bytesLeft), fmt.Sprintf("--max-files=%d", j.filesLeft)}
	for _, g := range only {
		args = append(args, "--only="+g)
	}
	var got struct {
		Files int
		Bytes int64
	}
	if err := j.s.ask(&got, args...); err != nil {
		return "", err
	}
	j.bytesLeft -= got.Bytes
	j.filesLeft -= got.Files
	return dir, nil
}

// failed: what went wrong, or that the job was stopped.
func (j *job) failed(err error, format string, a ...any) error {
	if stop := j.stopped(); stop != nil {
		return stop
	}
	return fmt.Errorf("%s: %w", fmt.Sprintf(format, a...), err)
}
