// Package update asks GitHub whether a newer Push Hack release exists.
//
// It only looks. Nothing here installs. Newest release: its manifest and
// signatures are fetched and checked at once, so only what is signed (sign.go)
// and fits is offered. State lives in one JSON file so a restart does not ask
// again. A check is one small request a day, with an ETag.
package update

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"sync"
	"time"

	"push-manager/brand"
	"push-manager/semver"
)

const (
	checkEvery     = 24 * time.Hour
	firstBackoff   = time.Hour
	manualMinGap   = 60 * time.Second
	maxBody        = 4 << 20
	defaultTimeout = 10 * time.Second
)

var (
	// ErrNotDue means the next scheduled check has not come yet.
	ErrNotDue = errors.New("update: next check not due yet")
	// ErrTooSoon means a manual check came less than a minute after the last try.
	ErrTooSoon = errors.New("update: checked less than a minute ago")
	// ErrNoAddress means Config.URL is empty. Users see this text.
	ErrNoAddress = errors.New("This build has no update address")
)

// Asset is one file attached to a release.
type Asset struct {
	Name string `json:"name"`
	URL  string `json:"url"`
	Size int64  `json:"size"`
}

// Release is one usable GitHub release (not a draft, tag is a version).
type Release struct {
	Tag        string  `json:"tag"`
	Version    string  `json:"version"` // Tag without "v"
	Prerelease bool    `json:"prerelease"`
	URL        string  `json:"url"` // release page
	Assets     []Asset `json:"assets"`
}

type state struct {
	LastCheck   time.Time `json:"last_check"`
	LastTry     time.Time `json:"last_try"`
	NextCheck   time.Time `json:"next_check"`
	ETag        string    `json:"etag"`
	Failures    int       `json:"failures"`
	LastError   string    `json:"last_error"`
	Dismissed   string    `json:"dismissed"`
	Releases    []Release `json:"releases"`
	StateFormat int       `json:"format"`
	// Newest version with a good signature that was ever here. Older is refused.
	Highest string  `json:"highest"`
	Verdict verdict `json:"verdict"`
}

// verdict on the newest release. For the bar and the page only: Applier checks
// again, because user ableton can write this file.
type verdict struct {
	Version string `json:"version"`
	// Version of the program that looked. Another one may take what this one refused.
	Installed string `json:"installed"`
	Key       string `json:"key"`     // number of the key that signed it
	Refused   string `json:"refused"` // why it is not offered, or empty
	// Number it needs. Compared each time we show it: install.sh --repair changes ours.
	Layout int `json:"layout"`
}

const (
	maxManifest = 1 << 20
	notChecked  = "This release was not checked yet"
)

// Config sets up a Checker. Only Installed, URL and StatePath are needed; the
// rest have defaults.
type Config struct {
	Installed string // this binary's release, e.g. "0.1.10-alpha"; "dev" never updates
	// URL lists releases, pre-releases too (GitHub's /releases/latest would hide
	// -alpha and -beta). Empty: no request, no offer, StatePath is not touched.
	URL               string
	StatePath         string
	Timeout           time.Duration
	Now               func() time.Time
	AutoCheck         func() bool // nil = on
	IncludePrerelease func() bool // nil = include
	Logf              func(format string, args ...any)

	Keys            []PublicKey       // a release needs a signature by one of these. None: all are refused
	AllowedPrefixes []string          // addresses of manifest and signatures start with one of these
	Targets, Dirs   map[string]string // what this build can install, as in ApplyConfig
	Layout          func() int        // as in ApplyConfig
}

// Checker holds the state and runs checks. Safe for concurrent use.
type Checker struct {
	cfg     Config
	client  *http.Client
	mu      sync.Mutex
	st      state
	lastLog string

	layout   int // layoutLocked
	layoutAt time.Time
}

// New loads saved state (a missing or broken file is ignored).
func New(cfg Config) *Checker {
	if cfg.Timeout == 0 {
		cfg.Timeout = defaultTimeout
	}
	if cfg.Now == nil {
		cfg.Now = time.Now
	}
	if cfg.Logf == nil {
		cfg.Logf = func(string, ...any) {}
	}
	c := &Checker{cfg: cfg, client: &http.Client{Timeout: cfg.Timeout}}
	if cfg.URL == "" {
		return c // the file is from another build: its releases are not ours
	}
	if b, err := os.ReadFile(cfg.StatePath); err == nil {
		var st state
		if json.Unmarshal(b, &st) == nil {
			c.st = st
		}
	}
	return c
}

// Status is a snapshot for the screen and the web page.
type Status struct {
	NoAddress bool // Config.URL is empty: nothing below but Installed
	Installed string
	Latest    *Release // newest release by the pre-release switch; nil if none known
	Available bool     // Latest is newer than Installed, signed, and fits
	Refused   string   // Latest is newer, but not offered: why
	// Refused is ErrNeedsInstaller: the bar shows all the same, and says so
	NeedsInstaller bool
	Dismissed      string
	LastCheck      time.Time
	NextCheck      time.Time
	LastError      string
	Releases       []Release
}

// Visible reports whether the bar should show: an update exists, maybe one for
// the installer only, and the user has not dismissed that version.
func (s Status) Visible() bool {
	return (s.Available || s.NeedsInstaller) && s.Latest != nil && s.Latest.Version != s.Dismissed
}

// Status returns the current picture. It never makes a request.
func (c *Checker) Status() Status {
	c.mu.Lock()
	defer c.mu.Unlock()
	s := Status{
		NoAddress: c.cfg.URL == "",
		Installed: c.cfg.Installed,
		Dismissed: c.st.Dismissed,
		LastCheck: c.st.LastCheck,
		NextCheck: c.st.NextCheck,
		LastError: c.st.LastError,
		Releases:  append([]Release(nil), c.st.Releases...),
	}
	s.Latest = c.pick(c.st.Releases)
	s.Available, s.Refused = c.offerLocked(s.Latest)
	s.NeedsInstaller = s.Refused == ErrNeedsInstaller.Error()
	return s
}

// pick returns the newest release by the pre-release switch. rels: newest first.
func (c *Checker) pick(rels []Release) *Release {
	include := c.cfg.IncludePrerelease == nil || c.cfg.IncludePrerelease()
	for _, r := range rels {
		if !r.Prerelease || include {
			return &r
		}
	}
	return nil
}

func (c *Checker) newer(version string) bool {
	cur, cerr := semver.Parse(c.cfg.Installed)
	v, err := semver.Parse(version)
	return cerr == nil && err == nil && v.Compare(cur) > 0
}

// offerLocked: may the bar show r? If not, and r is newer: why.
func (c *Checker) offerLocked(r *Release) (ok bool, refused string) {
	switch v := c.st.Verdict; {
	case r == nil || !c.newer(r.Version):
		return false, ""
	case v.Version != r.Version || v.Installed != c.cfg.Installed:
		return false, notChecked
	case v.Key == "" && v.Refused != "": // no good signature
		return false, v.Refused
	case !c.knows(v.Key) || v.Layout < 1:
		return false, notChecked
	case v.Layout > c.layoutLocked():
		return false, ErrNeedsInstaller.Error()
	case v.Refused != "":
		return false, v.Refused
	}
	return true, ""
}

// knows: is this the number of a key of this build? An older build may have had others.
func (c *Checker) knows(number string) bool {
	for _, k := range c.cfg.Keys {
		if KeyNumber(k) == number {
			return true
		}
	}
	return false
}

// Dismiss hides the bar for this version. A newer release shows it again.
func (c *Checker) Dismiss(version string) {
	if c.cfg.URL == "" {
		return
	}
	c.mu.Lock()
	c.st.Dismissed = version
	c.saveLocked()
	c.mu.Unlock()
}

// Check asks GitHub. force is a manual check: it skips the schedule but not
// the one-minute gap. Without force it returns ErrNotDue before the next
// scheduled time, but looks at once at a newest release it has no verdict on
// (pre-release switch). A failed request is recorded, backed off, and returned.
// A refused release is no failure: see Status.Refused.
// Without an address: ErrNoAddress, and no request.
func (c *Checker) Check(ctx context.Context, force bool) error {
	if c.cfg.URL == "" {
		return ErrNoAddress
	}
	c.mu.Lock()
	now := c.cfg.Now()
	if force {
		if !c.st.LastTry.IsZero() && now.Sub(c.st.LastTry) < manualMinGap {
			c.mu.Unlock()
			return ErrTooSoon
		}
	} else if now.Before(c.st.NextCheck) {
		_, why := c.offerLocked(c.pick(c.st.Releases))
		if why != notChecked || c.st.Failures > 0 {
			c.mu.Unlock()
			return ErrNotDue
		}
	}
	etag, known, last := c.st.ETag, c.st.Releases, c.st.Verdict
	c.st.LastTry = now
	c.mu.Unlock()

	rels, newETag, notModified, retryAt, err := c.fetch(ctx, etag)
	if notModified {
		rels, newETag = known, etag
	} else {
		last = verdict{}
	}
	var judged verdict
	if err == nil {
		judged, err = c.judge(ctx, c.pick(rels), last)
	}

	c.mu.Lock()
	defer c.mu.Unlock()
	if err != nil {
		c.st.Failures++
		wait := checkEvery
		if c.st.Failures <= 6 { // 1 h, 2 h, ... 32 h would pass the cap
			wait = min(firstBackoff<<(c.st.Failures-1), checkEvery)
		}
		next := now.Add(wait)
		if retryAt.After(next) {
			next = retryAt
		}
		c.st.NextCheck = next
		c.st.LastError = err.Error()
		c.saveLocked()
		c.logOnce("update check failed: " + err.Error())
		return err
	}
	if c.st.LastError != "" {
		c.logOnce("update check works again")
	}
	c.st.Failures = 0
	c.st.LastError = ""
	c.st.LastCheck = now
	c.st.NextCheck = now.Add(checkEvery)
	c.st.Releases, c.st.ETag, c.st.Verdict = rels, newETag, judged
	if judged.Refused != "" {
		c.logOnce("release " + judged.Version + " refused: " + judged.Refused)
	}
	c.saveLocked()
	return nil
}

// judge says if r may be offered. last: verdict on the same list, a good one
// stays. Error: not reachable, so no verdict.
func (c *Checker) judge(ctx context.Context, r *Release, last verdict) (verdict, error) {
	if r == nil || !c.newer(r.Version) {
		return verdict{}, nil
	}
	if last.Version == r.Version && last.Installed == c.cfg.Installed && last.Refused == "" && last.Layout > 0 && c.knows(last.Key) {
		return last, nil
	}
	v := verdict{Version: r.Version, Installed: c.cfg.Installed}
	m, key, err := c.vet(ctx, *r)
	if err == nil {
		err = fits(m, m.Layout, c.cfg.Targets, c.cfg.Dirs) // our own number: offerLocked
		if !errors.Is(err, ErrNoLayout) {
			v.Key, v.Layout = key, m.Layout
		}
	}
	var down *fetchError
	if errors.As(err, &down) {
		return verdict{}, err
	}
	if err != nil {
		v.Refused = err.Error()
	}
	return v, nil
}

// Vet fetches the manifest of rel and returns it only if a key of this build
// signed it, it is for the version the list says, and it is not older than the
// newest signed one seen here. The one way to a Manifest, for Applier too.
func (c *Checker) Vet(ctx context.Context, rel Release) (Manifest, error) {
	m, _, err := c.vet(ctx, rel)
	return m, err
}

func (c *Checker) vet(ctx context.Context, rel Release) (Manifest, string, error) {
	no := func(err error) (Manifest, string, error) { return Manifest{}, "", err }
	if c.cfg.URL == "" {
		return no(ErrNoAddress)
	}
	var sigs [][]byte
	notSigned := ErrNotSigned
	for _, k := range c.cfg.Keys {
		name := signatureAsset(k)
		u, ok := findAsset(rel, name)
		if !ok {
			continue
		}
		b, err := c.get(ctx, u, maxSignature)
		if err != nil { // other signature can still be good
			notSigned = fmt.Errorf("%s: %w", name, err)
			continue
		}
		sigs = append(sigs, b)
	}
	if len(sigs) == 0 {
		return no(notSigned)
	}
	u, ok := findAsset(rel, manifestAsset)
	if !ok {
		return no(fmt.Errorf("release has no %s", manifestAsset))
	}
	body, err := c.get(ctx, u, maxManifest)
	if err != nil {
		return no(fmt.Errorf("manifest: %w", err))
	}
	key, err := Verify(body, sigs, c.cfg.Keys)
	if err != nil {
		return no(notSigned)
	}

	// Signed. From here on we can believe what it says.
	var m Manifest
	if err := json.Unmarshal(body, &m); err != nil {
		return no(fmt.Errorf("manifest: %v", err))
	}
	v, err := semver.Parse(m.Version)
	if err != nil {
		return no(fmt.Errorf("manifest: %v", err))
	}
	if Bench(v.String()) != Bench(c.cfg.Installed) {
		return no(fmt.Errorf("%s does not go over %s: only one of them is a bench build", v, c.cfg.Installed))
	}
	older := c.seen(v)
	if want, err := semver.Parse(rel.Version); err != nil || v.Compare(want) != 0 {
		return no(fmt.Errorf("manifest is for %q, not %s", m.Version, rel.Version))
	}
	if older {
		return no(ErrOlder)
	}
	if !c.newer(m.Version) {
		return no(fmt.Errorf("%s is not newer than %s", m.Version, c.cfg.Installed))
	}
	return m, key, nil
}

// seen keeps the newest signed version, and says if v is older than it.
// Missing or damaged number: only the installed version counts.
func (c *Checker) seen(v semver.Version) (older bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if high, err := semver.Parse(c.st.Highest); err == nil && v.Compare(high) <= 0 {
		return v.Compare(high) < 0
	}
	c.st.Highest = v.String()
	c.saveLocked()
	return false
}

// fetchError: no good answer from the server. Can be better later.
type fetchError struct{ err error }

func (e *fetchError) Error() string { return e.err.Error() }

func (c *Checker) get(ctx context.Context, url string, max int64) ([]byte, error) {
	if !allowed(c.cfg.AllowedPrefixes, url) {
		return nil, notAllowed(url)
	}
	req, err := http.NewRequestWithContext(ctx, "GET", url, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("User-Agent", brand.Slug+"/"+c.cfg.Installed)
	resp, err := c.client.Do(req)
	if err != nil {
		return nil, &fetchError{err}
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return nil, &fetchError{fmt.Errorf("answered %s", resp.Status)}
	}
	b, err := io.ReadAll(io.LimitReader(resp.Body, max+1))
	if err != nil {
		return nil, &fetchError{err}
	}
	if int64(len(b)) > max {
		return nil, errors.New("answer is too big")
	}
	return b, nil
}

type ghRelease struct {
	Tag        string `json:"tag_name"`
	Prerelease bool   `json:"prerelease"`
	Draft      bool   `json:"draft"`
	HTMLURL    string `json:"html_url"`
	Assets     []struct {
		Name string `json:"name"`
		URL  string `json:"browser_download_url"`
		Size int64  `json:"size"`
	} `json:"assets"`
}

func (c *Checker) fetch(ctx context.Context, etag string) (rels []Release, newETag string, notModified bool, retryAt time.Time, err error) {
	req, err := http.NewRequestWithContext(ctx, "GET", c.cfg.URL, nil)
	if err != nil {
		return nil, "", false, time.Time{}, err
	}
	req.Header.Set("Accept", "application/vnd.github+json")
	req.Header.Set("User-Agent", brand.Slug+"/"+c.cfg.Installed)
	if etag != "" {
		req.Header.Set("If-None-Match", etag)
	}
	resp, err := c.client.Do(req)
	if err != nil {
		return nil, "", false, time.Time{}, err
	}
	defer resp.Body.Close()
	switch {
	case resp.StatusCode == http.StatusNotModified:
		return nil, "", true, time.Time{}, nil
	case resp.StatusCode == http.StatusForbidden || resp.StatusCode == http.StatusTooManyRequests:
		if resp.Header.Get("X-Ratelimit-Remaining") == "0" {
			if n, perr := strconv.ParseInt(resp.Header.Get("X-Ratelimit-Reset"), 10, 64); perr == nil {
				retryAt = time.Unix(n, 0)
			}
		}
		return nil, "", false, retryAt, fmt.Errorf("github answered %s", resp.Status)
	case resp.StatusCode != http.StatusOK:
		return nil, "", false, time.Time{}, fmt.Errorf("github answered %s", resp.Status)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxBody))
	if err != nil {
		return nil, "", false, time.Time{}, err
	}
	var raw []ghRelease
	if err := json.Unmarshal(body, &raw); err != nil {
		return nil, "", false, time.Time{}, fmt.Errorf("bad release list: %v", err)
	}
	return parseReleases(raw), resp.Header.Get("ETag"), false, time.Time{}, nil
}

// parseReleases drops drafts and tags that are not versions, and sorts the
// rest newest first.
func parseReleases(raw []ghRelease) []Release {
	type item struct {
		r Release
		v semver.Version
	}
	var items []item
	for _, g := range raw {
		if g.Draft {
			continue
		}
		v, err := semver.Parse(g.Tag)
		if err != nil {
			continue
		}
		r := Release{Tag: g.Tag, Version: v.String(), Prerelease: g.Prerelease || v.Prerelease(), URL: g.HTMLURL}
		for _, a := range g.Assets {
			r.Assets = append(r.Assets, Asset{Name: a.Name, URL: a.URL, Size: a.Size})
		}
		items = append(items, item{r, v})
	}
	sort.SliceStable(items, func(i, j int) bool { return items[i].v.Compare(items[j].v) > 0 })
	out := make([]Release, len(items))
	for i, it := range items {
		out[i] = it.r
	}
	return out
}

// Run checks on schedule until ctx ends. The first look comes after
// startDelay. It re-reads AutoCheck each round, so the switch takes effect
// without a restart. A failed or skipped round does no harm. Without an
// address it returns at once.
func (c *Checker) Run(ctx context.Context, startDelay time.Duration) {
	if c.cfg.URL == "" {
		return
	}
	wait := startDelay
	for {
		t := time.NewTimer(wait)
		select {
		case <-ctx.Done():
			t.Stop()
			return
		case <-t.C:
		}
		wait = time.Minute // poll the switch and schedule once a minute
		if c.cfg.AutoCheck != nil && !c.cfg.AutoCheck() {
			continue
		}
		_ = c.Check(ctx, false)
	}
}

// logOnce logs a message only when it differs from the last one, so a long
// offline spell does not fill the log.
func (c *Checker) logOnce(msg string) {
	if msg == c.lastLog {
		return
	}
	c.lastLog = msg
	c.cfg.Logf("%s", msg)
}

// saveLocked writes the state file through a temp file and a rename. A write
// error is logged and otherwise ignored: the checker still works from memory.
func (c *Checker) saveLocked() {
	if c.cfg.StatePath == "" {
		return
	}
	c.st.StateFormat = 1
	b, err := json.MarshalIndent(c.st, "", "  ")
	if err == nil {
		err = os.MkdirAll(filepath.Dir(c.cfg.StatePath), 0o755)
	}
	if err == nil {
		err = writeSynced(c.cfg.StatePath, b)
	}
	if err != nil {
		c.logOnce("update state not saved: " + err.Error())
	}
}

// Pending returns the version to offer, if an update is available and the user
// has not dismissed it. Cheap: the screen asks every frame.
func (c *Checker) Pending() (version string, ok bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	r := c.pick(c.st.Releases)
	if ok, _ := c.offerLocked(r); !ok || r.Version == c.st.Dismissed {
		return "", false
	}
	return r.Version, true
}
