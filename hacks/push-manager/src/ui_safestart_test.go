package main

import (
	"errors"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/gfx/widgets"

	"push-manager/safestart"
	"push-manager/vst3scan"
)

// sysPanel: SYSTEM tab with its first data, over a made-up Push.
func sysPanel(t *testing.T) *StatsPanel {
	t.Helper()
	sp := newStatsPanel()
	sp.prep.refresh()
	return sp
}

func (sp *StatsPanel) label() string {
	b, _ := sp.SoftBotStrip()
	return b[0].Label
}

// settle waits until the work behind a press is done, and the user looked.
func settle(t *testing.T, sp *StatsPanel) {
	t.Helper()
	for i := 0; i < 500; i++ {
		if sp.label() != prepBusyLabel {
			sp.prep.mu.Lock()
			sp.prep.ended = time.Time{}
			sp.prep.mu.Unlock()
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("still busy")
}

// prepRestart: what the tab says before the power cycle.
var prepRestart = prepTexts[safestart.Restart]

func said(sp *StatsPanel) string { return strings.Join(sp.prep.lines(time.Now()), " ") }

func TestPrepareNeedsTwoPresses(t *testing.T) {
	usePlugins(t)
	dir := useSafeStart(t, "exit 0")
	off := filepath.Join(dir, "off")
	if sp := newStatsPanel(); sp.label() != "" || sp.BotLEDColors()[0] != 0 {
		t.Error("a button before the state is known")
	}
	sp := sysPanel(t)
	if sp.label() != "PREPARE UPDATE" || sp.BotLEDColors()[0] != suiBotWhite || said(sp) != "" {
		t.Fatalf("%q %q", sp.label(), said(sp))
	}
	sp.HandleCC(CCScreenBot1, 127)
	sp.HandleCC(CCScreenBot1, 0) // release
	if b, _ := sp.SoftBotStrip(); b[0].Label != "CONFIRM?" || b[0].State != widgets.SoftConfirm || there(off) {
		t.Fatalf("one press: %+v", b[0])
	}
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	if !there(off) || sp.label() != "CANCEL" || said(sp) != prepRestart {
		t.Fatalf("prepared: %q %q", sp.label(), said(sp))
	}
	// a new panel, or the web page prepared it: the same
	if sp := sysPanel(t); sp.label() != "CANCEL" || said(sp) != prepRestart {
		t.Errorf("read: %q %q", sp.label(), said(sp))
	}
	// one press takes it back
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	if there(off) || sp.label() != "PREPARE UPDATE" || said(sp) != "Cancelled. Nothing else to do." {
		t.Fatalf("cancelled: %q %q", sp.label(), said(sp))
	}
	sp.HandleCC(CCScreenBot2, 127)
	if said(sp) != "" {
		t.Errorf("a key ends the note: %q", said(sp))
	}
}

func TestPrepareOtherKeyCancelsTheQuestion(t *testing.T) {
	usePlugins(t)
	off := filepath.Join(useSafeStart(t, "exit 0"), "off")
	for name, other := range map[string]func(sp *StatsPanel){
		"button": func(sp *StatsPanel) { sp.HandleCC(CCScreenBot2, 127) },
		"jog":    func(sp *StatsPanel) { sp.handleJog(1) },
		"time":   func(sp *StatsPanel) { sp.prep.prompt.TTL = 0 },
	} {
		sp := sysPanel(t)
		sp.HandleCC(CCScreenBot1, 127)
		other(sp)
		if sp.label() != "PREPARE UPDATE" {
			t.Errorf("%s: %q", name, sp.label())
		}
		sp.HandleCC(CCScreenBot1, 127) // asks again
		settle(t, sp)
		if there(off) {
			t.Fatalf("%s: prepared without a yes", name)
		}
	}
}

func TestPrepareOneRunAtATime(t *testing.T) {
	usePlugins(t)
	dir := useSafeStart(t, `echo x >>"$0.runs"; while [ ! -e "$0.go" ]; do sleep 0.02; done`)
	sp := sysPanel(t)
	for i := 0; i < 6; i++ {
		sp.HandleCC(CCScreenBot1, 127)
	}
	if sp.label() != prepBusyLabel || said(sp) != "Working..." {
		t.Errorf("%q %q", sp.label(), said(sp))
	}
	sp.prep.refresh() // old state read meanwhile: button stays busy
	if sp.label() != prepBusyLabel {
		t.Errorf("refresh: %q", sp.label())
	}
	// the page is refused meanwhile, the lock is the same
	for i := 0; i < 200 && !there(safeStart.Catalog+".runs"); i++ {
		time.Sleep(10 * time.Millisecond)
	}
	if code, _ := sendSafe(t, "POST", "/api/safestart/on", nil); code != 409 {
		t.Errorf("page: %d", code)
	}
	os.WriteFile(safeStart.Catalog+".go", nil, 0o644)
	settle(t, sp)
	runs, _ := os.ReadFile(safeStart.Catalog + ".runs")
	if string(runs) != "x\n" || !there(filepath.Join(dir, "off")) || sp.label() != "CANCEL" {
		t.Errorf("runs %q, %q", runs, sp.label())
	}
	if code, _ := sendSafe(t, "POST", "/api/safestart/on", nil); code != 200 {
		t.Errorf("lock kept: %d", code)
	}
}

func TestPrepareTrouble(t *testing.T) {
	usePlugins(t)
	dir := useSafeStart(t, `[ "$1" = -resume ] || { echo "caf\303\251: could not be turned off"; exit 1; }`)
	sp := sysPanel(t)
	twice := func() { sp.HandleCC(CCScreenBot1, 127); sp.HandleCC(CCScreenBot1, 127); settle(t, sp) }
	twice()
	if got := said(sp); !strings.Contains(got, "not ready for an update") || !strings.Contains(got, "could not be turned off") || sp.label() != "PREPARE UPDATE" {
		t.Errorf("%q %q", sp.label(), got)
	}
	was := updateRunningFn
	updateRunningFn = func() bool { return true }
	twice()
	updateRunningFn = was
	if said(sp) != errUpdateRuns.Error() {
		t.Errorf("%q", said(sp))
	}
	// a hack does not start: screen is back, error AND state are shown
	os.WriteFile(filepath.Join(dir, "off"), []byte("update\n"), 0o644)
	os.WriteFile(safeStart.Catalog, []byte("#!/bin/sh\necho 'stacks: did not start'; exit 1\n"), 0o755)
	sp = sysPanel(t)
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	if !strings.Contains(said(sp), "stacks: did not start") || sp.label() != "PREPARE UPDATE" {
		t.Errorf("%q %q", sp.label(), said(sp))
	}
	// cancel refused: error, and it is still prepared
	os.WriteFile(filepath.Join(dir, "off"), []byte("update\n"), 0o644)
	sp = sysPanel(t)
	updateRunningFn = func() bool { return true }
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	updateRunningFn = was
	if said(sp) != errUpdateRuns.Error()+" "+prepRestart || sp.label() != "CANCEL" {
		t.Errorf("%q %q", sp.label(), said(sp))
	}
	if err := errors.Join(os.RemoveAll(dir), os.Remove(filepath.Join(filepath.Dir(dir), "start-guard"))); err != nil {
		t.Fatal(err)
	}
	sp = sysPanel(t)
	twice()
	if said(sp) != "Run install.sh once from a computer." {
		t.Errorf("old install: %q", said(sp))
	}
}

// All that reaches the screen: ASCII, and inside its place.
func TestPrepareTextFits(t *testing.T) {
	long := prepLines(strings.Repeat("Ein Häck \u2026 konnte\nnicht ", 60))
	if len(long) != prepMaxLines || !strings.HasSuffix(long[prepMaxLines-1], "...") {
		t.Errorf("long text: %d lines, %q", len(long), long)
	}
	all := append(append([]string{}, prepAsk...), long...)
	for _, s := range []string{prepTexts[safestart.Restart], prepTexts[safestart.Starting], prepTexts[safestart.Unchecked], prepTexts[safestart.Ready], errUpdateRuns.Error(), safestart.ErrNoTimeout.Error()} {
		all = append(all, prepLines(s)...)
	}
	for _, s := range all {
		if textWidth(s) > suiW-16 {
			t.Errorf("too wide: %q", s)
		}
		for _, r := range s {
			if r < 32 || r > 126 {
				t.Errorf("not ASCII: %q", s)
			}
		}
	}
	for _, s := range []string{prepLabel, prepBusyLabel, "CONFIRM?", "CANCEL"} {
		if textWidth(s) > suiColW-8 {
			t.Errorf("button too wide: %q", s)
		}
	}
	for word, s := range prepTexts {
		if y := prepBandTop(len(prepLines(s))); y < suiContentY+4+5*16 {
			t.Errorf("%s: text covers the 5 lines of facts: y=%d", word, y)
		}
	}
}

// Draws every state. SAFE_SHOTS=dir keeps the pictures.
func TestPrepareDraws(t *testing.T) {
	usePlugins(t)
	useSafeStart(t, "exit 0")
	sp := sysPanel(t)
	sp.cache = SystemStats{CPUPercent: 12, Memory: &MemStats{Used: 2 << 30, Total: 8 << 30}, Disk: &DiskStats{Used: 40 << 30, Total: 200 << 30}, UptimeSeconds: 4000,
		Battery: &BatteryStats{Percent: 80, Status: "Charging"}, IPAddresses: []string{"192.168.1.20", "10.0.0.1"}, HotspotPassword: "example"}
	sp.loaded, sp.lastFetch = true, time.Now().Add(time.Hour) // no real reads
	var last []byte
	shot := func(name string) {
		img := image.NewNRGBA(image.Rect(0, 0, suiW, suiH))
		fillRect(img, 0, 0, suiW, suiH, suiBlack)
		drawPanelTabs(img, []Panel{&stubPanel{"FILES"}, sp}, 1)
		b, hint := sp.SoftBotStrip()
		widgets.DrawBotStrip(img, widgets.Default, suiContentBot, suiW, suiColW, suiBotH, b, hint)
		sp.Render(img)
		if string(img.Pix) == string(last) {
			t.Errorf("%s looks like the one before", name)
		}
		last = img.Pix
		if dir := os.Getenv("SAFE_SHOTS"); dir != "" {
			f, err := os.Create(filepath.Join(dir, "push-"+name+".png"))
			if err != nil {
				t.Fatal(err)
			}
			defer f.Close()
			png.Encode(f, img)
		}
	}
	shot("idle")
	sp.HandleCC(CCScreenBot1, 127)
	shot("ask")
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	shot("not-ready-yet")
	for _, word := range []string{safestart.Starting, safestart.Unchecked, safestart.Ready} {
		sp.prep.state.Prepared = word
		shot(word)
	}
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	shot("cancelled")
	sp.prep.say("Not every hack could be turned off, so your Push is not ready for an update: stacks: could not be turned off; riffs: could not be turned off. Not every hack could be turned on again: riffs: did not start")
	shot("error")
}

// useShadowUI: SYSTEM (first tab), PLUGINS and a third one, running, no device.
func useShadowUI(t *testing.T) (*StatsPanel, *PluginsPanel) {
	t.Helper()
	sp, pp, other := sysPanel(t), &PluginsPanel{vst3State: "on", vst3Prompt: vst3scan.Prompt{TTL: vst3ConfirmTTL}}, newStatsPanel()
	open := func() {
		shadowUI.mu.Lock()
		shadowUI.tabs, shadowUI.panels = nil, []Panel{sp, pp, other}
		shadowUI.panelIdx, shadowUI.active, shadowUI.stopCh = 0, true, make(chan struct{})
		shadowUI.mu.Unlock()
	}
	reopenShadowUI = open
	open()
	t.Cleanup(func() {
		shadowUIStop()
		shadowUI.mu.Lock()
		shadowUI.panels = nil
		shadowUI.mu.Unlock()
	})
	return sp, pp
}

var reopenShadowUI func()

// "Any other key cancels": also a tab, a knob, the update bar, and closing.
func TestAnyOtherPressEndsTheQuestions(t *testing.T) {
	usePlugins(t)
	off := filepath.Join(useSafeStart(t, "exit 0"), "off")
	pending := false
	was := updatePending
	updatePending = func() (string, bool) { return "9.9", pending }
	t.Cleanup(func() { updatePending = was })
	press := func(ccs ...uint8) {
		for _, cc := range ccs {
			shadowUIHandleCC(cc, 127)
			shadowUIHandleCC(cc, 0)
		}
	}
	vst3 := func(p *PluginsPanel) string { p.mu.Lock(); defer p.mu.Unlock(); return p.vst3Button().Label }
	const tab1, tab2, tab3 = CCScreenTop1, CCScreenTop1 + 1, CCScreenTop1 + 2
	reopen := func() { shadowUIStop(); reopenShadowUI() }
	for name, other := range map[string]func(){
		"tab and back":  func() { press(tab3, tab1) },
		"same tab":      func() { press(tab1) },
		"no such tab":   func() { press(CCScreenTop1 + 5) },
		"other button":  func() { press(CCScreenBot3) },
		"jog":           func() { shadowUIHandleCC(CCJogWheel, 1) },
		"closed":        reopen,
		"update bar":    func() { pending = true; press(CCScreenBot8, CCScreenBot8); pending = false },
		"bar takes key": func() { pending = true; press(CCScreenBot8, CCScreenBot1, CCScreenBot8); pending = false },
	} {
		sp, _ := useShadowUI(t)
		press(CCScreenBot1)
		if sp.label() != "CONFIRM?" {
			t.Fatalf("%s: does not ask: %q", name, sp.label())
		}
		other()
		if sp.label() != "PREPARE UPDATE" {
			t.Errorf("%s: %q", name, sp.label())
		}
		press(CCScreenBot1)
		settle(t, sp)
		if there(off) {
			t.Fatalf("%s: prepared without a yes", name)
		}
	}
	for name, other := range map[string]func(){
		"tab and back": func() { press(tab3, tab2) },
		"closed":       func() { reopen(); press(tab2) },
		"update bar":   func() { pending = true; press(CCScreenBot8, CCScreenBot8); pending = false },
	} {
		_, pp := useShadowUI(t)
		press(tab2, CCScreenBot8)
		if vst3(pp) != "CONFIRM?" {
			t.Fatalf("vst3, %s: does not ask: %q", name, vst3(pp))
		}
		other()
		if vst3(pp) != "VST3 ON" {
			t.Errorf("vst3, %s: %q", name, vst3(pp))
		}
	}
	// and the button itself still confirms
	sp, _ := useShadowUI(t)
	press(CCScreenBot1, CCScreenBot1)
	settle(t, sp)
	if !there(off) {
		t.Error("two presses do nothing")
	}
}

// A third quick press must not land on CANCEL.
func TestPrepareQuickThirdPress(t *testing.T) {
	usePlugins(t)
	off := filepath.Join(useSafeStart(t, "exit 0"), "off")
	sp := sysPanel(t)
	sp.HandleCC(CCScreenBot1, 127)
	sp.HandleCC(CCScreenBot1, 127)
	until(t, "ready", func() bool { return sp.label() == "CANCEL" })
	sp.HandleCC(CCScreenBot1, 127)
	time.Sleep(100 * time.Millisecond)
	if !there(off) || sp.label() != "CANCEL" {
		t.Fatalf("undone: %q", sp.label())
	}
	time.Sleep(prepRest)
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	if there(off) {
		t.Error("later press does nothing")
	}
}

// Both lists long: the screen still says that hacks stay off.
func TestPrepareErrorSaysHacksStayOff(t *testing.T) {
	usePlugins(t)
	useSafeStart(t, `for i in 1 2 3 4 5 6 7 8 9; do echo "hack-$i: could not be changed, its script is broken"; done; exit 1`)
	sp := sysPanel(t)
	sp.HandleCC(CCScreenBot1, 127)
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	if got := said(sp); !strings.Contains(got, "Not every hack could be turned on again") {
		t.Errorf("%q", got)
	}
}

// Only "ready" may tell the user to start the update now.
func TestPreparedTextsOnThePush(t *testing.T) {
	usePlugins(t)
	dir := useSafeStart(t, "exit 0")
	if err := os.WriteFile(filepath.Join(dir, "off"), []byte("update\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { quietStart.Store(false) })
	const (
		restart   = "Not ready yet: turn your Push off and on with its power button. Then start the update in Push's settings."
		starting  = "Not ready yet: the Push app does not run. Wait until your Push has started."
		unchecked = "Not ready: Push Hack cannot check if its screen is off. Do not start the update. Run uninstall.sh from a computer first."
		ready     = "Ready for an AbletonOS update. Start the update in Push's settings."
	)
	for name, c := range map[string]struct {
		maps  string
		quiet bool
		want  string
	}{
		"hook, before the power cycle":  {mapsHook, false, restart},
		"no hook, not quiet":            {mapsPlain, false, restart},
		"cannot be read, not quiet":     {"unreadable", false, restart},
		"quiet, but the hook came":      {mapsHook, true, restart},
		"quiet, cannot be read":         {"unreadable", true, unchecked},
		"quiet, Push3 not there":        {"", true, starting},
		"quiet and no hook: only ready": {mapsPlain, true, ready},
	} {
		comm := "Push3"
		if c.maps == "" {
			comm = ""
		}
		safeStart.Proc = fakeProc(t, comm, "/opt/push3/Push3", c.maps)
		quietStart.Store(c.quiet)
		sp := sysPanel(t)
		if said(sp) != c.want || sp.label() != "CANCEL" {
			t.Errorf("%s: %q %q", name, said(sp), sp.label())
		}
	}
	sp := sysPanel(t)
	sp.prep.state.Prepared = "word of tomorrow"
	if said(sp) != unchecked {
		t.Errorf("unknown word: %q", said(sp))
	}
	// the web page says the same
	page, err := os.ReadFile("ui/app.js")
	if err != nil {
		t.Fatal(err)
	}
	for _, s := range []string{restart, starting, unchecked} {
		if !strings.Contains(string(page), `"`+s+`"`) {
			t.Errorf("not in app.js: %s", s)
		}
	}
}

// The state on the tab changes when only the word changes.
func TestPreparedWordIsRefreshed(t *testing.T) {
	usePlugins(t)
	dir := useSafeStart(t, "exit 0")
	sp := sysPanel(t)
	os.WriteFile(filepath.Join(dir, "off"), []byte("update\n"), 0o644)
	sp.prep.refresh()
	if said(sp) != prepTexts[safestart.Restart] {
		t.Errorf("%q", said(sp))
	}
	safeStart.Proc = fakeProc(t, "Push3", "/opt/push3/Push3", mapsPlain)
	quietStart.Store(true)
	defer quietStart.Store(false)
	sp.prep.refresh()
	if said(sp) != prepTexts[safestart.Ready] {
		t.Errorf("%q", said(sp))
	}
}
