package main

import (
	"encoding/json"
	"errors"
	"image"
	"maps"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"push-manager/plugins"
)

// In the tests we own the plugins from the start.
func init() { close(pluginsOurs) }

// useTurns: nothing goes on, and no real restart.
func useTurns(t *testing.T) *atomic.Bool {
	t.Helper()
	usePlugins(t)
	useSafeStart(t, "exit 0")
	guard := &atomic.Bool{}
	oldTurn, oldGuard, oldUpdate, oldStop := turn, pluginsGuardFn, updateRunningFn, vst3.BeforeStop
	pluginsGuardFn = guard.Load
	vst3.BeforeStop = func() {}
	t.Cleanup(func() { turn, pluginsGuardFn, updateRunningFn, vst3.BeforeStop = oldTurn, oldGuard, oldUpdate, oldStop })
	return guard
}

const liveText = "Live is restarting. Try again when it is done."

// Each pair, in each order. Rust has job, change and restart, we have the update and Prepare.
func TestTurns(t *testing.T) {
	useTurns(t)
	var updates atomic.Bool
	updateRunningFn = updates.Load
	inPrepare, goOn := make(chan struct{}), make(chan struct{})
	refused := func(err error) string {
		if err == nil {
			return ""
		}
		return err.Error()
	}
	take := func(do string) func() string { return func() string { return turn.take(do) } }
	over := func() { turn.over("job", false) }
	type side struct {
		begin func() string // "" = it runs
		end   func()
	}
	sides := map[string]side{
		"job": {take("job"), over}, "change": {take("change"), over}, "restart": {take("restart"), over},
		"rust's update": {take("update"), func() { turn.over("update", false) }}, "rust's prepare": {take("prepare"), func() { turn.over("prepare", false) }},
		"update": {func() string { return refused(guardUpdate(func() error { updates.Store(true); return nil })) }, func() { updates.Store(false) }},
		"prepare": {func() string {
			began := make(chan string, 1)
			go func() {
				began <- refused(safeStartDo(func() error { inPrepare <- struct{}{}; <-goOn; return nil }))
			}()
			select {
			case <-inPrepare:
				return ""
			case s := <-began:
				return s
			}
		}, func() {
			goOn <- struct{}{}
			until(t, "prepare", func() bool { pluginsState.Lock(); defer pluginsState.Unlock(); return !pluginsState.held })
		}},
	}
	forRust := map[string]string{"job": "Another job is running.", "change": errHeld.Error(), "restart": "Live is restarting.", "update": errUpdateRuns.Error(), "prepare": errHeld.Error(), "rust's update": errUpdateRuns.Error(), "rust's prepare": errHacksRun.Error()}
	forUs := map[string]string{"job": errPluginJob.Error(), "change": errHeld.Error(), "restart": liveText, "update": errUpdateRuns.Error(), "prepare": errHeld.Error(), "rust's update": errUpdateRuns.Error(), "rust's prepare": errHacksRun.Error()}
	for first, a := range sides {
		for second, b := range sides {
			if strings.HasSuffix(first, "update") && second == "update" { // our applier looks itself, and only one half has updates
				continue
			}
			if s := a.begin(); s != "" {
				t.Fatalf("%s alone: %q", first, s)
			}
			want := forRust[first]
			if strings.HasSuffix(second, "update") || strings.HasSuffix(second, "prepare") {
				want = forUs[first]
			}
			if s := b.begin(); s != want {
				t.Errorf("%s during %s: %q, not %q", second, first, s, want)
			}
			a.end()
			if s := b.begin(); s != "" {
				t.Errorf("%s after %s: %q", second, first, s)
			}
			b.end()
		}
	}
	if s := turn.take("nonsense"); s == "" {
		t.Error("nonsense")
	}
}

// Both at the same moment: exactly one.
func TestTurnsRace(t *testing.T) {
	useTurns(t)
	var updates atomic.Bool
	updateRunningFn = updates.Load
	for range 500 {
		rust := make(chan bool)
		go func() { rust <- turn.take("restart") == "" }()
		us := guardUpdate(func() error { updates.Store(true); return nil }) == nil
		if <-rust == us {
			t.Fatalf("both or none: %v", us)
		}
		if !us {
			turn.over("restart", false)
		}
		updates.Store(false)
	}
}

// A Rust part that dies with its turn: free, but not while the guard may start Live.
func TestDeadPartAndGuard(t *testing.T) {
	guard := useTurns(t)
	start := func() error { return guardUpdate(func() error { return nil }) }
	for _, do := range []string{"job", "change", "restart"} {
		turn.take(do)
		turn.over(do, true)
		if err := errors.Join(start(), safeStartDo(func() error { return nil })); err != nil {
			t.Errorf("%s: %v", do, err)
		}
	}
	guard.Store(true)
	turn.over("job", false)
	if err := start(); err != nil { // the marker counts only after a death
		t.Errorf("ended well: %v", err)
	}
	turn.take("restart")
	turn.over("restart", true)
	if err := start(); err == nil || err.Error() != liveText {
		t.Errorf("update: %v", err)
	}
	if err := safeStartDo(func() error { return nil }); err == nil || err.Error() != liveText {
		t.Errorf("prepare: %v", err)
	}
	if s := turn.take("restart"); s != "Live is restarting." {
		t.Errorf("%q", s)
	}
	stops := 0
	vst3.BeforeStop = func() { stops++ }
	if s := turn.take("recover"); s != "" || stops != 0 {
		t.Errorf("recover: %q, %d", s, stops)
	}
	if err := start(); err == nil || err.Error() != liveText {
		t.Errorf("update in recover: %v", err)
	}
	turn.over("recover", false)
	if err := start(); err != nil {
		t.Errorf("after recover: %v", err)
	}
	// never refused
	defer func(was func() bool) { updateRunningFn = was }(updateRunningFn)
	updateRunningFn = func() bool { return true }
	if s := turn.take("recover"); s != "" {
		t.Errorf("%q", s)
	}
}

// The part died in an update: its helper can still be at work. And recover goes beside an update.
func TestUpdateOfAPartThatDied(t *testing.T) {
	useTurns(t)
	if s := turn.take("update") + turn.take("recover"); s != "" {
		t.Fatal(s)
	}
	turn.over("recover", false)
	if s := turn.take("job"); s != errUpdateRuns.Error() {
		t.Errorf("after recover: %q", s)
	}
	turn.over("update", true)
	if s := turn.take("job"); s != errUpdateRuns.Error() {
		t.Errorf("after its death: %q", s)
	}
	turn.helper = time.Now()
	if s := turn.take("job"); s != "" {
		t.Errorf("later: %q", s)
	}
}

func TestRestartFreesScreen(t *testing.T) {
	useTurns(t)
	useShadowUI(t)
	was := vst3.BeforeStop
	defer func() { vst3.BeforeStop = was }()
	vst3.BeforeStop = newVst3().BeforeStop
	for _, do := range []string{"job", "change", "recover"} {
		if s := turn.take(do); s != "" || !shadowUIIsActive() {
			t.Errorf("%s: %q, screen %v", do, s, shadowUIIsActive())
		}
		turn.over(do, false)
	}
	if s := turn.take("restart"); s != "" || shadowUIIsActive() {
		t.Errorf("%q, screen %v", s, shadowUIIsActive())
	}
	turn.over("restart", false)
	reopenShadowUI()
	vst3.BeforeStop = func() { panic("broken") }
	if s := turn.take("restart"); s != "" {
		t.Errorf("a panic: %q", s)
	}
}

// ── the PLUGINS tab ───────────────────────────────────────────────────────

func useVst3(t *testing.T, ask func(method string, body []byte) (int, []byte, error)) {
	t.Helper()
	old, list := askVst3, livePluginsFn
	askVst3 = ask
	livePluginsFn = func() ([]bridgePlugin, error) { return nil, nil }
	t.Cleanup(func() { askVst3, livePluginsFn = old, list })
}

func TestPanelDoesNotWait(t *testing.T) {
	useTurns(t)
	_, p := useShadowUI(t)
	asked, answer, posted := make(chan string, 9), make(chan string), make(chan string)
	useVst3(t, func(method string, body []byte) (int, []byte, error) {
		asked <- method + string(body)
		from := answer
		if method == http.MethodPost {
			from = posted
		}
		a := <-from
		if a == "" {
			return 0, nil, errors.New("away")
		}
		return http.StatusOK, []byte(a), nil
	})
	quick := func(what string, do func()) {
		t.Helper()
		done := make(chan struct{})
		go func() { do(); close(done) }()
		select {
		case <-done:
		case <-time.After(time.Second):
			t.Fatalf("%s waits for the part", what)
		}
	}
	button := func() string { p.mu.Lock(); defer p.mu.Unlock(); return p.vst3Button().Label }
	refreshed := make(chan struct{}, 9)
	refresh := func() { go func() { p.refresh(); refreshed <- struct{}{} }() }
	refresh()
	<-asked
	quick("drawing", func() { p.Render(image.NewNRGBA(image.Rect(0, 0, suiW, suiH))); p.SoftBotStrip(); p.BotLEDColors() })
	quick("a button", func() { p.HandleCC(CCDPadDown, 127); p.HandleCC(CCDPadDown, 0); p.handleJog(1) })
	answer <- ""
	<-refreshed
	if b := button(); b != "" {
		t.Errorf("away: %q", b)
	}
	refresh()
	<-asked
	answer <- `{"state":"on","plugins":3,"busy":false}`
	<-refreshed
	if b := button(); b != "VST3 ON" {
		t.Errorf("%q", b)
	}

	// an answer that is older than the second press changes nothing
	refresh()
	<-asked
	quick("button 8", func() { p.HandleCC(CCScreenBot8, 127); p.HandleCC(CCScreenBot8, 127) })
	if a := <-asked; a != `POST{"enabled": false}` {
		t.Errorf("%s", a)
	}
	// the owner asks for the restart, we close the screen, and only then it answers
	quick("closing the screen", func() {
		if s := turn.take("restart"); s != "" {
			t.Errorf("%q", s)
		}
		shadowUIStop()
	})
	answer <- `{"state":"on","plugins":3,"busy":false}`
	<-refreshed
	p.mu.Lock()
	if !p.vst3Busy || p.status != vst3RestartMsg {
		t.Errorf("the old answer won: %v %q", p.vst3Busy, p.status)
	}
	p.mu.Unlock()
	posted <- `{"restarting":true}`
	until(t, "answer", func() bool { p.mu.Lock(); defer p.mu.Unlock(); return p.vst3Presses == 2 })
}

func TestPanelShowsWhatTheOwnerSays(t *testing.T) {
	useTurns(t)
	_, p := useShadowUI(t)
	var answer func() (int, []byte, error)
	useVst3(t, func(string, []byte) (int, []byte, error) { return answer() })
	say := func(code int, text string) {
		answer = func() (int, []byte, error) { return code, []byte(text), nil }
		p.mu.Lock()
		p.vst3State, p.vst3Busy, p.status = "off", false, ""
		n := p.vst3Presses
		p.mu.Unlock()
		p.vst3Press()
		p.vst3Press()
		until(t, "answer", func() bool { p.mu.Lock(); defer p.mu.Unlock(); return p.vst3Presses == n+2 })
	}
	for _, c := range []struct {
		code       int
		text, want string
		busy       bool
	}{
		{200, `{"restarting":true}`, vst3RestartMsg, true},
		{200, `{"restarting":false}`, "", false},
		{409, "A plugin job is running.\n", "A plugin job is running.", false},
		{403, `{"ok":false,"error":"read-only mode"}`, "read-only mode", false},
	} {
		say(c.code, c.text)
		p.mu.Lock()
		if p.status != c.want || p.vst3Busy != c.busy {
			t.Errorf("%d %s: %q %v", c.code, c.text, p.status, p.vst3Busy)
		}
		p.mu.Unlock()
	}
	p.mu.Lock()
	p.vst3State, p.vst3Busy, p.status = "off", true, vst3RestartMsg
	p.mu.Unlock()
	answer = func() (int, []byte, error) {
		return 200, []byte(`{"state":"on","error":"Live could not be started again: x"}`), nil
	}
	p.refresh()
	if p.status != "Live could not be started again: x" || p.vst3Busy {
		t.Errorf("%q", p.status)
	}
}

// The real way, with our own code as the owner.
func TestAskVst3Ourselves(t *testing.T) {
	useTurns(t)
	turn.take("job")
	if _, err := setVst3(true); err == nil || err.Error() != errPluginJob.Error() {
		t.Errorf("%v", err)
	}
	turn.over("job", false)
	code, a, err := askVst3(http.MethodGet, nil)
	var st struct{ State string }
	if e := json.Unmarshal(a, &st); code != 200 || err != nil || e != nil || st.State == "" {
		t.Errorf("%d %s %v", code, a, err)
	}
}

// ── the owner ─────────────────────────────────────────────────────────────

func TestOwnerWaitsForTheLock(t *testing.T) {
	dir := t.TempDir()
	release, err := plugins.OwnerLock(dir)
	if err != nil {
		t.Fatal(err)
	}
	old := ownerTry
	ownerTry = 10 * time.Millisecond
	defer func() { ownerTry = old }()
	done := make(chan struct{})
	go func() { takeOwnerLock(dir); close(done) }()
	select {
	case <-done:
		t.Fatal("two owners")
	case <-time.After(100 * time.Millisecond):
	}
	release()
	<-done
	runtime.GC() // a file that nobody keeps is closed after it, and the lock is gone
	time.Sleep(100 * time.Millisecond)
	if _, err := plugins.OwnerLock(dir); !errors.Is(err, plugins.ErrOwned) {
		t.Errorf("%v", err)
	}
}

// Not the owner yet: reading is fine, nothing changes.
func TestNotOursYet(t *testing.T) {
	usePlugins(t)
	oldOurs := pluginsOurs
	defer func() { pluginsOurs = oldOurs }()
	pluginsOurs = make(chan struct{})
	called := 0
	h := ours(func(http.ResponseWriter, *http.Request) { called++ })
	for _, method := range []string{"POST", "PUT"} {
		rec := httptest.NewRecorder()
		h(rec, httptest.NewRequest(method, "/", nil))
		if rec.Code != http.StatusConflict || !strings.Contains(rec.Body.String(), errStarting.Error()) {
			t.Errorf("%s: %d %s", method, rec.Code, rec.Body)
		}
	}
	if h(httptest.NewRecorder(), httptest.NewRequest("GET", "/", nil)); called != 1 {
		t.Errorf("%d", called)
	}
	close(pluginsOurs)
	if h(httptest.NewRecorder(), httptest.NewRequest("POST", "/", nil)); called != 2 {
		t.Errorf("%d", called)
	}
}

// What the Rust part gets: the same paths as our own code, our recipes, and room in one message.
func TestPartHello(t *testing.T) {
	h := partHello("/data/push-hack/hacks/push-manager")
	text, err := json.Marshal(h)
	if err != nil || len(text) > 40<<10 {
		t.Errorf("%d bytes, %v", len(text), err)
	}
	var got struct {
		Plugins map[string]string
		Recipes []plugins.Recipe
	}
	var file []plugins.Recipe
	raw, _ := os.ReadFile("plugins/recipes.json")
	if err := errors.Join(json.Unmarshal(text, &got), json.Unmarshal(raw, &file)); err != nil {
		t.Skip(err) // the sources are not here
	}
	if !reflect.DeepEqual(got.Recipes, file) {
		t.Errorf("recipes: %v", got.Recipes)
	}
	want := []string{"backup", "configs", "database", "dir", "folders", "library", "marker", "push_display", "racks", "vst3"}
	if keys := slices.Sorted(maps.Keys(got.Plugins)); !slices.Equal(keys, want) {
		t.Errorf("%v", keys)
	}
	for name, path := range got.Plugins {
		if !filepath.IsAbs(path) {
			t.Errorf("%s: %q", name, path)
		}
	}
	racks := pluginracksConfig()
	if filepath.Dir(racks.CacheFile) != h.Plugins.Racks || filepath.Dir(pluginracksSettingsFile) != h.Plugins.Racks || racks.DB != h.Plugins.Database || racks.FoldersFile != h.Plugins.Folders {
		t.Errorf("%+v", h.Plugins)
	}
}
