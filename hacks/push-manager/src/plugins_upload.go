// plugins_upload.go -- POST /api/plugins/add: files, a folder or an archive
// from the browser. Streamed to a folder in the Store's tmp/, never to memory
// or /tmp. Multipart: field "relativePath" before its file part.
package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net/http"
	"os"
	"path"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"push-manager/plugins"
)

// var: tests
var (
	uploadBytes int64 = 2 << 30
	uploadFiles       = 20000
	uploadTime        = time.Hour
)

const (
	uploadPathMax = 8192 // bytes of a relativePath
	uploadParts   = 32   // folders deep, with the file
	uploadStall   = time.Minute
)

// uploadError: what is wrong with the upload, with its HTTP status.
type uploadError struct {
	code int
	error
}

func badUpload(code int, format string, a ...any) error {
	return uploadError{code, fmt.Errorf(format, a...)}
}

// The answer comes when the files are stored. The job goes on.
func handlePluginsAdd(w http.ResponseWriter, r *http.Request) {
	if !pluginsPost(w, r, nil) {
		return
	}
	// claimed before the body is read: two uploads would fill the disk
	ctx, s, code, err := claimPluginJob("add", "", "Uploading")
	if err != nil {
		folderFail(w, code, err.Error())
		return
	}
	dir, err := receiveUpload(ctx, w, r, s)
	// the server's own limit counts from the start of the request
	_ = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(uploadStall))
	if err != nil {
		if dir != "" {
			os.RemoveAll(dir)
		}
		endPluginJob(plugins.Result{}, err)
		code := http.StatusInternalServerError
		var bad uploadError
		if errors.As(err, &bad) {
			code = bad.code
		}
		folderFail(w, code, err.Error())
		return
	}
	go runPluginJob(false, func() (plugins.Result, error) { return s.AddFiles(ctx, dir, reportPluginJob) })
	jsonResponse(w, map[string]any{"ok": true})
}

// receiveUpload gives the folder. Also with an error, when it was made.
func receiveUpload(ctx context.Context, w http.ResponseWriter, r *http.Request, s *plugins.Store) (dir string, err error) {
	end := time.Now().Add(uploadTime)
	defer func() {
		if p := recover(); p != nil {
			err = fmt.Errorf("panic: %v", p)
		}
		switch {
		case err == nil:
		case ctx.Err() != nil:
			err = fmt.Errorf("The job was stopped: %w", ctx.Err())
		case time.Now().After(end):
			err = badUpload(http.StatusRequestTimeout, "The upload took too long.")
		}
	}()
	if dir, err = s.NewUpload(); err != nil {
		return dir, uploadError{http.StatusInsufficientStorage, err}
	}
	rc := http.NewResponseController(w)
	// a read that waits must end when the user stops the job
	defer context.AfterFunc(ctx, func() { _ = rc.SetReadDeadline(time.Now()) })()
	// 64 MB: room for what is around 20,000 files
	r.Body = &uploadBody{ReadCloser: http.MaxBytesReader(w, r.Body, uploadBytes+64<<20), ctx: ctx, rc: rc, end: end, total: max(r.ContentLength, 0)}
	parts, err := r.MultipartReader()
	if err != nil {
		return dir, badUpload(http.StatusBadRequest, "This is not an upload: %w", err)
	}
	root, err := os.OpenRoot(dir)
	if err != nil {
		return dir, err
	}
	defer root.Close()
	left, files, name := uploadBytes, 0, ""
	for {
		part, err := parts.NextPart()
		if err == io.EOF {
			break
		}
		if err != nil {
			return dir, badUpload(http.StatusBadRequest, "The upload was cut off: %w", err)
		}
		if part.FileName() == "" {
			if part.FormName() == "relativePath" {
				b, err := io.ReadAll(io.LimitReader(part, uploadPathMax+1))
				if err != nil {
					return dir, badUpload(http.StatusBadRequest, "The upload was cut off: %w", err)
				}
				if name = string(b); len(b) > uploadPathMax || name == "" {
					return dir, badUpload(http.StatusBadRequest, "A file has a path that cannot be used.")
				}
			}
			continue
		}
		if name == "" {
			name = part.FileName()
		}
		if err := checkUploadPath(name); err != nil {
			return dir, err
		}
		if files++; files > uploadFiles {
			return dir, badUpload(http.StatusRequestEntityTooLarge, "Too many files: %d at most.", uploadFiles)
		}
		n, err := storeUpload(root, name, io.LimitReader(part, left+1))
		if err != nil {
			return dir, err
		}
		if left -= n; left < 0 {
			return dir, badUpload(http.StatusRequestEntityTooLarge, "The upload is too big: 2 GB at most.")
		}
		name = ""
	}
	if files == 0 {
		return dir, badUpload(http.StatusBadRequest, "There are no files in this upload.")
	}
	return dir, nil
}

// checkUploadPath: relative, clean, plain names.
func checkUploadPath(name string) error {
	parts := strings.Split(name, "/")
	ok := fs.ValidPath(name) && name != "." && utf8.ValidString(name) && len(parts) <= uploadParts &&
		!strings.Contains(name, "\\") && !strings.ContainsFunc(name, unicode.IsControl)
	for _, p := range parts {
		ok = ok && len(p) <= 255
	}
	if !ok {
		return badUpload(http.StatusBadRequest, "A file has a path that cannot be used: %.100q", name)
	}
	return nil
}

// storeUpload writes one file. User ableton must be able to read all of it,
// whatever our umask is.
func storeUpload(root *os.Root, name string, from io.Reader) (int64, error) {
	at := ""
	for _, p := range strings.Split(path.Dir(name), "/") {
		at = path.Join(at, p)
		if err := root.Mkdir(at, 0o755); err == nil {
			err = root.Chmod(at, 0o755)
			if err != nil {
				return 0, err
			}
		} else if !errors.Is(err, fs.ErrExist) && at != "." {
			return 0, fmt.Errorf("The files could not be stored: %w", err)
		}
	}
	f, err := root.OpenFile(name, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
	if err != nil {
		if fi, e := root.Lstat(path.Dir(name)); errors.Is(err, fs.ErrExist) || e == nil && !fi.IsDir() {
			return 0, badUpload(http.StatusBadRequest, "The same path is in the upload twice: %.100q", name)
		}
		return 0, fmt.Errorf("The files could not be stored: %w", err)
	}
	n, err := io.Copy(writeOnly{f}, readErrors{from})
	return n, errors.Join(err, f.Chmod(0o644), f.Close())
}

// writeOnly: no ReadFrom, so that io.Copy uses our reader as it is.
type writeOnly struct{ io.Writer }

// readErrors tells a cut upload from a full disk.
type readErrors struct{ io.Reader }

func (r readErrors) Read(p []byte) (int, error) {
	n, err := r.Reader.Read(p)
	if err != nil && err != io.EOF {
		err = badUpload(http.StatusBadRequest, "The upload was cut off: %w", err)
	}
	return n, err
}

// uploadBody moves the server's 30 s read limit along while data comes in,
// and tells the page how far it is.
type uploadBody struct {
	io.ReadCloser
	ctx         context.Context
	rc          *http.ResponseController
	end         time.Time
	moved, told time.Time
	done, total int64
}

func (b *uploadBody) Read(p []byte) (int, error) {
	now := time.Now()
	if now.After(b.end) {
		return 0, os.ErrDeadlineExceeded
	}
	if now.Sub(b.moved) > uploadStall/20 {
		b.moved = now
		limit := now.Add(uploadStall)
		if limit.After(b.end) {
			limit = b.end
		}
		_ = b.rc.SetReadDeadline(limit)
	}
	// after the deadline: a stop sets its own, and must win
	if err := b.ctx.Err(); err != nil {
		return 0, err
	}
	n, err := b.ReadCloser.Read(p)
	b.done += int64(n)
	if now.Sub(b.told) > 200*time.Millisecond {
		b.told = now
		reportPluginJob("Uploading", b.done, b.total)
	}
	return n, err
}
