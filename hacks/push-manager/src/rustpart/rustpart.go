// Package rustpart starts the Rust part of Push Manager from memory and passes
// routes to it. Go stays in front and always answers: when the part is not
// there, Go's own code does.
//
// Messages between the two: plans/2026-12-23-rust-push-manager-files.md,
// "Interfaces". The other side: daemon/src/{link,web}.rs.
package rustpart

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

// known: the slices that the part must have, all of them.
var known = []string{"files", "picture"}

// limits. var: tests
var limits = times{
	ready: 5 * time.Second, // the part waits 2 s of it for files-tmp
	pause: time.Second,
	held:  [3]time.Duration{5 * time.Second, 10 * time.Second, 30 * time.Second},
	told:  time.Hour,
	ends:  5, within: 10 * time.Minute,
	silent: 10 * time.Second, ping: 5 * time.Second,
	still:   time.Minute,
	stall:   time.Minute,
	send:    5 * time.Minute,
	place:   10 * time.Second,
	idle:    10 * time.Second,
	comes:   time.Second,
	fetched: 5 * time.Second,
	over:    time.Second,
	wait:    3 * time.Second,
}

type times struct {
	ready        time.Duration // from the start to "ready"
	pause        time.Duration // before the next start
	ends         int           // so many ends
	within       time.Duration // in this time: no new start
	silent, ping time.Duration // no answer for so long: ask /ping, which has so long
	still        time.Duration // answer has begun, then no byte for so long: the same
	stall        time.Duration // body of a request: without one byte
	send         time.Duration // each step of an answer: a client may pause
	place        time.Duration // wait for a connection to the part, if all are in use
	idle         time.Duration // a connection to the part without a request
	comes        time.Duration // a file for its answer
	fetched      time.Duration // a file that no answer names is closed
	over         time.Duration // no answer: so long for the news that the part has ended
	wait         time.Duration // a slice without Go code: for the next start

	held [3]time.Duration // pause if the part before still runs: first, second, all others
	told time.Duration    // and from then on so long between two lines in the log
	doze time.Duration    // before we look at a start, only in a test
}

// Hello: settings for the part. Paths are absolute.
type Hello struct {
	Version     string   `json:"version"`
	Name        string   `json:"name"`
	ConfigDir   string   `json:"config_dir"`
	Roots       []string `json:"roots"`
	ShowHidden  bool     `json:"show_hidden"`
	ReadOnly    bool     `json:"read_only"`
	MaxUploadMB int      `json:"max_upload_mb"`
	Quiet       bool     `json:"quiet"`
	Files       string   `json:"files"`
	Media       string   `json:"media"`
}

// check: the part would end on these.
func (h Hello) check() error {
	for _, p := range append([]string{h.ConfigDir, h.Files, h.Media}, h.Roots...) {
		if !filepath.IsAbs(p) || !utf8.ValidString(p) { // JSON would change it
			return fmt.Errorf("%q is no absolute path in UTF-8", p)
		}
	}
	return nil
}

type Config struct {
	GoParts string // path of the file go-parts
	Hello   Hello
	Battery func() (percent int, status string, ok bool) // for /api/stats
	Logf    func(string, ...any)
}

// Part. nil works: Go answers all.
type Part struct {
	c      Config
	lim    times
	memfd  memfd
	chosen map[string]bool // go-parts

	mu      sync.Mutex
	state   string
	held    bool // starting, but a drive that hangs holds us up, and that can take days
	quiet   bool
	talks   *run          // had hello
	ready   *run          // answers
	changed chan struct{} // closed at each change of state
}

// States for /api/status.
const (
	inGo     = "go"
	inRust   = "rust"
	starting = "starting"
	failed   = "failed" // no new start until Push Manager starts again
)

// Start returns at once, the part comes later.
func Start(c Config) *Part {
	p := &Part{c: c, lim: limits, memfd: memfdCreate, state: starting, quiet: c.Hello.Quiet, changed: make(chan struct{})}
	p.chosen = goParts(c.GoParts, c.Logf)
	if len(p.chosen) == len(known) {
		c.Logf("parts: go-parts names all: Go answers")
		return p
	}
	if err := c.Hello.check(); err != nil {
		p.giveUp(failed, err.Error())
		return p
	}
	go p.keep()
	return p
}

// State: who answers each slice.
func (p *Part) State() map[string]string {
	all := map[string]string{}
	for _, s := range known {
		all[s] = inGo
		if p != nil && !p.chosen[s] {
			p.mu.Lock()
			all[s] = p.state
			p.mu.Unlock()
		}
	}
	return all
}

// Quiet: see quietStart in safestart_http.go.
func (p *Part) Quiet(on bool) {
	if p == nil {
		return
	}
	p.mu.Lock()
	p.quiet = on // next hello
	r := p.talks
	p.mu.Unlock()
	if r != nil {
		if err := r.send(map[string]bool{"quiet": on}, nil); err != nil {
			r.lost(err)
		}
	}
}

// Route: the part answers, or own while it is not there. own nil: no Go code.
func (p *Part) Route(slice string, own http.HandlerFunc) http.HandlerFunc {
	if own != nil && (p == nil || p.chosen[slice]) {
		return own
	}
	return func(w http.ResponseWriter, r *http.Request) {
		run := p.running(r.Context(), own == nil)
		switch {
		case run != nil && (own == nil || r.Method != http.MethodConnect): // ReverseProxy cannot
			run.serve(w, r, own)
		case own != nil:
			own(w, r)
		default:
			w.Header().Set("Retry-After", "1")
			http.Error(w, "Push Manager is starting this part again. Try again in a moment.", http.StatusServiceUnavailable)
		}
	}
}

// running: the part that answers now. wait: a moment for the next start.
func (p *Part) running(ctx context.Context, wait bool) *run {
	if p == nil {
		return nil
	}
	var late <-chan time.Time
	for {
		p.mu.Lock()
		r, changed, over := p.ready, p.changed, p.state != starting || p.held
		p.mu.Unlock()
		if r != nil || over || !wait {
			return r
		}
		if late == nil {
			t := time.NewTimer(p.lim.wait)
			defer t.Stop()
			late = t.C
		}
		select {
		case <-changed:
		case <-late:
			return nil
		case <-ctx.Done():
			return nil
		}
	}
}

// change sets what requests see. Lock held.
func (p *Part) change(state string, ready *run) {
	p.state, p.ready = state, ready
	if ready != nil {
		p.held = false
	}
	p.wake()
}

func (p *Part) hold(on bool) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.held = on
	p.wake()
}

// wake: who waits looks again. Lock held.
func (p *Part) wake() {
	close(p.changed)
	p.changed = make(chan struct{})
}

func (p *Part) giveUp(state, why string) {
	p.c.Logf("parts: %s. Go answers until Push Manager starts again", why)
	p.mu.Lock()
	p.change(state, nil)
	p.mu.Unlock()
}

// final: another start would end the same way.
type final struct {
	state string
	error
}

// errHeld: a thread of the part before hangs on a drive, so it cannot end, and has files-tmp. That
// is no fault of the new one, and it passes when the drive is back.
var errHeld = errors.New("the part before this one still runs")

// heldCode: exit code for it, see daemon/src/web.rs.
const heldCode = 3

// keep starts the part again and again, until it is hopeless.
func (p *Part) keep() {
	var ends []time.Time
	held := 0 // in a row
	var told time.Time
	for {
		err := p.once()
		var last final
		if errors.As(err, &last) {
			p.giveUp(last.state, err.Error())
			return
		}
		if errors.Is(err, errHeld) {
			pause := p.lim.held[min(held, len(p.lim.held)-1)]
			held++
			if held <= len(p.lim.held) || time.Since(told) >= p.lim.told {
				told = time.Now()
				p.c.Logf("parts: %v. Next start in %v", err, pause)
			}
			p.hold(true)
			time.Sleep(pause)
			continue
		}
		held = 0
		p.hold(false)
		now := time.Now()
		ends = slices.DeleteFunc(append(ends, now), func(t time.Time) bool { return now.Sub(t) > p.lim.within })
		if len(ends) >= p.lim.ends {
			p.giveUp(failed, fmt.Sprintf("%v, end %d in %v", err, len(ends), p.lim.within))
			return
		}
		p.c.Logf("parts: %v. Next start in %v", err, p.lim.pause)
		time.Sleep(p.lim.pause)
	}
}

// once: from the start to the end, and why it ended.
func (p *Part) once() error {
	cmd, link, err := launch(p.memfd)
	if err != nil {
		if !passes(err) {
			err = final{failed, err}
		}
		return err
	}
	r := newRun(p, cmd, link)
	ended, heard := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(ended)
		_ = cmd.Wait() // no zombie
		select {
		case <-heard: // its last words
		case <-time.After(100 * time.Millisecond): // a child has the link too
		}
		r.stop("ended")
	}()
	defer func() {
		p.mu.Lock()
		p.talks = nil
		p.mu.Unlock()
	}()

	p.mu.Lock() // so that Quiet comes before hello or after it. Does not wait: the link is empty
	hello := p.c.Hello
	hello.Quiet = p.quiet
	if err = r.send(map[string]Hello{"hello": hello}, nil); err == nil {
		p.talks = r
	}
	p.mu.Unlock()
	if err != nil {
		r.lost(err)
	}
	go func() {
		defer close(heard)
		r.listen()
	}()

	late := time.NewTimer(p.lim.ready)
	defer late.Stop()
	came := false // "ready"
	time.Sleep(p.lim.doze)
	select {
	case names := <-r.names:
		came = true
		if err := match(names); err != nil {
			r.stop("not used")
			<-ended
			return err
		}
		p.mu.Lock()
		if !r.over() { // else stop came first
			p.change(inRust, r)
		}
		p.mu.Unlock()
	case <-late.C:
		r.stop(fmt.Sprintf("not ready after %v", p.lim.ready))
	case <-ended:
	}
	p.untilGone(r, ended)
	if !came && len(r.names) == 0 && cmd.ProcessState.ExitCode() == heldCode {
		return fmt.Errorf("%w (%v)", errHeld, cmd.ProcessState)
	}
	return fmt.Errorf("%s (%v)", r.why, cmd.ProcessState)
}

// untilGone waits for the end of a run, and then for its process: one of ours can hang on a drive too.
func (p *Part) untilGone(r *run, ended <-chan struct{}) {
	<-r.end
	select {
	case <-ended:
		return
	case <-time.After(p.lim.over):
	}
	p.c.Logf("parts: %s, but its process cannot end: perhaps a drive hangs. Next start after it", r.why)
	p.hold(true)
	<-ended
	p.hold(false)
}

// match: all slices or nothing. Both halves are in one file, so another start
// says the same.
func match(names []string) error {
	names = slices.Sorted(slices.Values(names))
	switch {
	case slices.Equal(names, known):
		return nil
	case len(names) == 0: // as built, not a fault
		return final{inGo, errors.New("no slice is finished in Rust")}
	}
	return final{failed, fmt.Errorf("it has the slices %.100q, not %s", names, strings.Join(known, ", "))}
}
