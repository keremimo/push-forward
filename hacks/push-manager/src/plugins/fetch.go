package plugins

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"time"

	"push-manager/brand"
)

const (
	connectTime  = 30 * time.Second
	maxRedirects = 5
	reportEvery  = 250 * time.Millisecond
)

var stallTime = time.Minute // var: tests

var (
	errNotHTTPS = errors.New("the address is not https")
	errStalled  = errors.New("no data came for too long")
)

// No total timeout: 223 MB on a slow line takes long.
var downloads = &http.Client{Transport: &http.Transport{
	Proxy:                 http.ProxyFromEnvironment,
	DialContext:           (&net.Dialer{Timeout: connectTime}).DialContext,
	TLSHandshakeTimeout:   connectTime,
	ResponseHeaderTimeout: connectTime,
	ForceAttemptHTTP2:     true,
}}

func httpsOnly(req *http.Request, via []*http.Request) error {
	if req.URL.Scheme != "https" {
		return errNotHTTPS
	}
	if len(via) > maxRedirects {
		return errors.New("too many redirects")
	}
	return nil
}

// Get downloads size bytes from address to a writer. Not checked here: the SHA-256, and if data
// still comes. Errors are half sentences, for after a colon.
func Get(ctx context.Context, address string, size int64, to io.Writer) error {
	return get(ctx, downloads, address, size, func() (io.Writer, error) { return to, nil })
}

// get: open comes when the answer is good.
func get(ctx context.Context, client *http.Client, address string, size int64, open func() (io.Writer, error)) error {
	safe := *client
	safe.CheckRedirect = httpsOnly
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, address, nil)
	if err != nil {
		return err
	}
	if req.URL.Scheme != "https" {
		return errNotHTTPS
	}
	req.Header.Set("User-Agent", brand.Slug)
	req.Header.Set("Accept-Encoding", "identity") // hash is of the file as it is
	resp, err := safe.Do(req)
	if err != nil {
		if ue := (*url.Error)(nil); errors.As(err, &ue) {
			return ue.Err // no long address
		}
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("the server answered %s", resp.Status)
	}
	if n := resp.ContentLength; n >= 0 && n != size {
		return fmt.Errorf("the file changed: it has %d bytes, not %d", n, size)
	}
	to, err := open()
	if err != nil {
		return err
	}
	n, err := io.Copy(to, io.LimitReader(resp.Body, size))
	if err != nil {
		return err
	}
	if n != size {
		return fmt.Errorf("the download ended early, at %d of %d bytes", n, size)
	}
	return nil
}

// fetch downloads address to file and checks it. Bad file does not stay.
func (s *Store) fetch(ctx context.Context, address, sum string, size int64, file string, progress func(done, total int64)) (err error) {
	client := downloads
	if s.HTTP != nil {
		client = s.HTTP
	}
	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	defer func() {
		if err != nil && errors.Is(context.Cause(ctx), errStalled) {
			err = errStalled
		}
	}()
	var f *os.File
	defer func() {
		if f == nil {
			return
		}
		if err = errors.Join(err, f.Close()); err != nil {
			os.Remove(file)
		}
	}()
	h := sha256.New()
	err = get(ctx, client, address, size, func() (io.Writer, error) {
		var err error
		if f, err = os.OpenFile(file, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644); err != nil {
			f = nil
			return nil, err
		}
		if err := f.Chmod(0o644); err != nil { // umask; helper reads it
			return nil, err
		}
		stall := time.AfterFunc(stallTime, func() { cancel(errStalled) })
		context.AfterFunc(ctx, func() { stall.Stop() })
		var done int64
		last := time.Now()
		return writeFunc(func(b []byte) (int, error) {
			stall.Reset(stallTime)
			n, err := io.MultiWriter(f, h).Write(b)
			done += int64(n)
			if now := time.Now(); now.Sub(last) >= reportEvery {
				last = now
				progress(done, size)
			}
			return n, err
		}), nil
	})
	if err != nil {
		return err
	}
	if hex.EncodeToString(h.Sum(nil)) != sum {
		return errors.New("the file is not the one we tested (wrong SHA-256)")
	}
	return nil
}

type writeFunc func([]byte) (int, error)

func (f writeFunc) Write(b []byte) (int, error) { return f(b) }
