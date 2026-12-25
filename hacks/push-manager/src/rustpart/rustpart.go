// Package rustpart starts the Rust part of Push Manager from memory and passes
// routes to it. Go stays in front and always answers: when the part is not
// there, Go's own code does. Only not for a slice with one owner, see single.
//
// Messages between the two: plans/2026-12-23-rust-push-manager-files.md,
// "Interfaces". The other side: daemon/src/{link,web}.rs.
package rustpart

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

// known: the slices that the part must have, all of them.
var known = []string{"files", "live", "picture", "plugins", "presets", "screen", "updates"}

// single: slices with one owner, Go or the part, because both would write the same files, or draw on the
// same screen. Go's own code answers only when Go is the owner, never "in the meantime".
var single = map[string]bool{"plugins": true, "presets": true, "screen": true, "updates": true}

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

	Owns        []string `json:"owns"`    // slices that the part may begin by itself. Start sets it
	Plugins     *Paths   `json:"plugins"` // nil: without
	Recipes     any      `json:"recipes"`
	Environment []string `json:"environment"` // ours, for the start of Live
	BridgeURL   string   `json:"bridge_url"`  // of our yabridge. Empty: this build has none
	Again       bool     `json:"again"`       // a part ran before this one. Both set by once
	Freed       bool     `json:"freed"`       // it had the buttons, and Free gave them back

	Updates *Updates `json:"updates"` // nil: without
	Presets *Presets `json:"presets"` // nil: without
	Script  string   `json:"script"`  // Live's folder Remote Scripts
}

// Updates: settings of the slice "updates".
type Updates struct {
	URL         string `json:"url"` // of the list of releases. Empty: this build never updates
	Slug        string `json:"slug"`
	ReleaseKeys string `json:"release_keys"`
	BenchKeys   string `json:"bench_keys"`
	Dir         string `json:"dir"`
	Hacks       string `json:"hacks"`
	Logs        string `json:"logs"`
	Script      string `json:"script"` // where the Remote Script PushHack goes
	Init        string `json:"init"`
}

// Presets: files of the slice "presets".
type Presets struct {
	Index string `json:"index"`
	Meta  string `json:"meta"`
	Music string `json:"music"`
}

// Update: news of the slice "updates", for the bar on the Push's screen.
type Update struct {
	Off       bool   `json:"off"`       // this build has no address
	Offer     string `json:"offer"`     // version
	Installer string `json:"installer"` // version that only install.sh can bring
	Refused   string `json:"refused"`   // why the newest cannot be used
	Phase     string `json:"phase"`
	Version   string `json:"version"`
	Error     string `json:"error"`
}

// Paths of the slice "plugins".
type Paths struct {
	Dir         string `json:"dir"`
	VST3        string `json:"vst3"`
	Library     string `json:"library"`
	Configs     string `json:"configs"`
	Database    string `json:"database"`
	Folders     string `json:"folders"`
	Racks       string `json:"racks"`
	PushDisplay string `json:"push_display"`
	Backup      string `json:"backup"`
	Marker      string `json:"marker"`
}

// check: the part would end on these.
func (h Hello) check() error {
	all := append([]string{h.ConfigDir, h.Files, h.Media}, h.Roots...)
	if p := h.Plugins; p != nil {
		all = append(all, p.Dir, p.VST3, p.Library, p.Configs, p.Database, p.Folders, p.Racks, p.PushDisplay, p.Backup, p.Marker)
	}
	if h.Script != "" {
		all = append(all, h.Script)
	}
	if u := h.Updates; u != nil {
		all = append(all, u.Dir, u.Hacks, u.Logs, u.Script, u.Init)
	}
	if p := h.Presets; p != nil {
		all = append(all, p.Index, p.Meta, p.Music)
	}
	for _, p := range all {
		if !filepath.IsAbs(p) || !utf8.ValidString(p) { // JSON would change it
			return fmt.Errorf("%q is no absolute path in UTF-8", p)
		}
	}
	return nil
}

// environment for hello, which has a limit. Start of Live needs PATH, the rest is as today.
func environment(all []string, logf func(string, ...any)) []string {
	fits := func(all []string) bool {
		text, err := json.Marshal(all) // longer than the values
		return err == nil && len(text) <= 16<<10
	}
	good := slices.DeleteFunc(append([]string{}, all...), func(v string) bool { return !utf8.ValidString(v) })
	if fits(good) {
		return good
	}
	logf("parts: the environment is too long for the part: it gets only PATH")
	good = slices.DeleteFunc(good, func(v string) bool { return !strings.HasPrefix(v, "PATH=") })
	if fits(good) {
		return good
	}
	return []string{}
}

// Config. The functions below Logf can be nil. None runs in the goroutine that reads the link.
type Config struct {
	GoParts string // path of the file go-parts
	Hello   Hello
	Battery func() (percent int, status string, ok bool) // for /api/stats
	Logf    func(string, ...any)

	Turn     func(do string) (refused string)    // may the part begin? "" is yes, else a text for the user
	TurnOver func(do string, died bool)          // died: the part ended and had it still. Its process is gone
	Newest   func(names []string)                // plugins that Live got at this restart
	Show     func(lines []Line, d time.Duration) // on the Push's screen
	Fetch    func(ctx context.Context, url string, size int64, to io.Writer) error
	Update   func(Update) // does not wait
	// Once for each single slice, when Go becomes its owner, and no process of the part is left. Comes
	// back when Go may begin: until then it gets 503, but from the start with go-parts
	TakeOver func(slice string)
	// The part that had the screen has ended: Live needs it now. A second time when its process is
	// gone, because it could write until then. buttons: it had them
	Free func() (buttons bool)
	// All routes, for requests of the part itself
	Inside http.Handler
}

// Line of text for the screen.
type Line struct {
	Text  string `json:"text"`
	Scale int    `json:"scale"`
}

// Part. nil works: Go answers all.
type Part struct {
	c      Config
	lim    times
	memfd  memfd
	chosen map[string]bool // go-parts

	mu      sync.Mutex
	state   string
	owner   map[string]bool // single slices that are Go's
	held    bool            // starting, but a drive that hangs holds us up, and that can take days
	quiet   bool
	talks   *run          // had hello
	ready   *run          // answers
	changed chan struct{} // closed at each change of state

	again, freed bool // for the next hello, only in keep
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
	p := &Part{c: c, lim: limits, memfd: memfdCreate, state: starting, quiet: c.Hello.Quiet,
		owner: map[string]bool{}, changed: make(chan struct{})}
	p.chosen = goParts(c.GoParts, c.Logf)
	p.c.Hello.Owns = []string{}
	for _, s := range known {
		switch {
		case !single[s]:
		case p.chosen[s]:
			go p.takeOver(s)
		default:
			p.c.Hello.Owns = append(p.c.Hello.Owns, s)
		}
	}
	p.c.Hello.Environment = environment(c.Hello.Environment, c.Logf)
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

// Route: the part answers, or own while it is not there. own nil: no Go code. For a single slice own
// answers only when Go is the owner.
func (p *Part) Route(slice string, own http.HandlerFunc) http.HandlerFunc {
	if own != nil && (p == nil || p.chosen[slice]) {
		return own
	}
	return func(w http.ResponseWriter, r *http.Request) {
		back := own
		if single[slice] {
			back = nil
		}
		run := p.running(r.Context(), back == nil)
		switch {
		case run != nil && (back == nil || r.Method != http.MethodConnect): // ReverseProxy cannot
			run.serve(w, r, back)
		case back != nil:
			back(w, r)
		case own != nil && p.Mine(slice):
			own(w, r)
		default:
			away(w)
		}
	}
}

// away: nothing of the request was done.
func away(w http.ResponseWriter) {
	w.Header().Set("Retry-After", "1")
	http.Error(w, "Push Manager is starting this part again. Try again in a moment.", http.StatusServiceUnavailable)
}

// Mine: is Go the owner of this single slice? Without a part it is.
func (p *Part) Mine(slice string) bool {
	if p == nil {
		return true
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.owner[slice]
}

func (p *Part) takeOver(slice string) {
	if p.c.TakeOver != nil {
		p.c.TakeOver(slice)
	}
	p.mu.Lock()
	p.owner[slice] = true
	p.mu.Unlock()
}

// free gives the screen back after a run that could have it.
func (p *Part) free() {
	if p.c.Free != nil && slices.Contains(p.c.Hello.Owns, "screen") && p.c.Free() {
		p.freed = true
	}
}

// Ask is a request from inside the program. It goes the same way as one from outside: own is as in
// Route. It can take as long as ctx: never call it where the screen is drawn or a button is read.
func (p *Part) Ask(ctx context.Context, slice string, own http.HandlerFunc, method, path string, body []byte) (status int, answer []byte, err error) {
	r, err := http.NewRequestWithContext(ctx, method, "http://127.0.0.1"+path, bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	r.URL.Scheme, r.URL.Host, r.RequestURI = "", "", path // as the server gives it
	w, err := answerTo(p.Route(slice, own), r)
	return max(w.status, http.StatusOK), w.Bytes(), err
}

// answerTo asks a handler without a server.
func answerTo(h http.Handler, r *http.Request) (w *memory, err error) {
	ctx := r.Context()
	// ReverseProxy tells of an answer that breaks off only when a server is there
	r = r.WithContext(context.WithValue(ctx, http.ServerContextKey, &http.Server{}))
	w = &memory{header: http.Header{}}
	defer func() {
		if e := recover(); e != nil {
			if e != http.ErrAbortHandler {
				panic(e)
			}
			if err = ctx.Err(); err == nil {
				err = errors.New("the answer broke off")
			}
		}
	}()
	h.ServeHTTP(w, r)
	return w, ctx.Err()
}

// memory takes a small answer.
type memory struct {
	bytes.Buffer
	header http.Header
	status int
}

func (m *memory) Header() http.Header { return m.header }
func (m *memory) WriteHeader(code int) {
	if m.status == 0 {
		m.status = code
	}
}
func (m *memory) Write(p []byte) (int, error) {
	m.WriteHeader(http.StatusOK)
	return m.Buffer.Write(p)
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

// giveUp: no process of the part is left.
func (p *Part) giveUp(state, why string) {
	p.c.Logf("parts: %s. Go answers until Push Manager starts again", why)
	p.mu.Lock()
	p.change(state, nil)
	p.mu.Unlock()
	for _, s := range p.c.Hello.Owns { // of the others Go is the owner since the start
		go p.takeOver(s)
	}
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
	hello.Quiet, hello.Again, hello.Freed = p.quiet, p.again, p.freed
	p.again = true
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
		close(r.work)
	}()
	worked := make(chan struct{})
	go func() {
		defer close(worked)
		for do := range r.work {
			do()
		}
	}()

	late := time.NewTimer(p.lim.ready)
	defer late.Stop()
	came := false // "ready"
	time.Sleep(p.lim.doze)
	select {
	case names := <-r.names:
		came, p.freed = true, false
		if err := match(names); err != nil {
			r.stop("not used")
			<-ended
			p.free()
			p.workEnds(r, worked)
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
	p.workEnds(r, worked)
	if !came && len(r.names) == 0 && cmd.ProcessState.ExitCode() == heldCode {
		return fmt.Errorf("%w (%v)", errHeld, cmd.ProcessState)
	}
	return fmt.Errorf("%s (%v)", r.why, cmd.ProcessState)
}

// untilGone waits for the end of a run, and then for its process: one of ours can hang on a drive too.
func (p *Part) untilGone(r *run, ended <-chan struct{}) {
	<-r.end
	p.free()
	defer p.free()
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

// workEnds: the process is gone. Waits for what it asked us for, then its turn is free.
func (p *Part) workEnds(r *run, worked <-chan struct{}) {
	slow := time.AfterFunc(10*time.Second, func() {
		p.c.Logf("parts: %s, but what it asked for still goes on here. Next start after it", r.why)
	})
	<-worked
	slow.Stop()
	for _, do := range r.turns {
		p.turnOver(do, true)
	}
}

func (p *Part) turnOver(do string, died bool) {
	if p.c.TurnOver != nil {
		p.c.TurnOver(do, died)
	}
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
