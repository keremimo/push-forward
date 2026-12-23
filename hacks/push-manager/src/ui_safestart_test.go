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

// settle waits until the work behind a press is done.
func settle(t *testing.T, sp *StatsPanel) {
	t.Helper()
	for i := 0; i < 500; i++ {
		if sp.label() != prepBusyLabel {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("still busy")
}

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
	if !there(off) || sp.label() != "CANCEL" || said(sp) != prepReady {
		t.Fatalf("prepared: %q %q", sp.label(), said(sp))
	}
	// a new panel, or the web page prepared it: the same
	if sp := sysPanel(t); sp.label() != "CANCEL" || said(sp) != prepReady {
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
	if said(sp) != errUpdateRuns.Error()+" "+prepReady || sp.label() != "CANCEL" {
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
	for _, s := range []string{prepReady, errUpdateRuns.Error()} {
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
	if y := prepBandTop(len(prepLines(prepReady))); y < suiContentY+4+5*16 {
		t.Errorf("ready text covers the 5 lines of facts: y=%d", y)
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
	shot("ready")
	sp.HandleCC(CCScreenBot1, 127)
	settle(t, sp)
	shot("cancelled")
	sp.prep.say("Not every hack could be turned off, so your Push is not ready for an update: stacks: could not be turned off; riffs: could not be turned off. Not every hack could be turned on again: riffs: did not start")
	shot("error")
}
