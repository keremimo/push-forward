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

// fetch downloads address to file and checks it. Bad file does not stay.
// Errors are half sentences, for after a colon.
func (s *Store) fetch(ctx context.Context, address, sum string, size int64, file string, progress func(done, total int64)) (err error) {
	client := downloads
	if s.HTTP != nil {
		client = s.HTTP
	}
	safe := *client
	safe.CheckRedirect = httpsOnly

	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	defer func() {
		if err != nil && errors.Is(context.Cause(ctx), errStalled) {
			err = errStalled
		}
	}()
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

	f, err := os.OpenFile(file, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
	if err != nil {
		return err
	}
	defer func() {
		if err = errors.Join(err, f.Close()); err != nil {
			os.Remove(file)
		}
	}()
	if err := f.Chmod(0o644); err != nil { // umask; helper reads it
		return err
	}
	stall := time.AfterFunc(stallTime, func() { cancel(errStalled) })
	defer stall.Stop()
	h := sha256.New()
	var done int64
	last := time.Now()
	n, err := io.Copy(io.MultiWriter(f, h), io.LimitReader(readFunc(func(b []byte) (int, error) {
		n, err := resp.Body.Read(b)
		if n > 0 {
			stall.Reset(stallTime)
			done += int64(n)
			if now := time.Now(); now.Sub(last) >= reportEvery {
				last = now
				progress(done, size)
			}
		}
		return n, err
	}), size))
	if err != nil {
		return err
	}
	if n != size {
		return fmt.Errorf("the download ended early, at %d of %d bytes", n, size)
	}
	if hex.EncodeToString(h.Sum(nil)) != sum {
		return errors.New("the file is not the one we tested (wrong SHA-256)")
	}
	return nil
}

type readFunc func([]byte) (int, error)

func (f readFunc) Read(b []byte) (int, error) { return f(b) }
