// Every screen Push Manager draws. One case: what it shows (input), the drawing
// calls, the pixels it sets itself, and a hash of the picture and of the frame.
package main

import (
	"encoding/json"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"io"
	"log"
	"math/rand"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"
	"time"

	"golang.org/x/image/font"
	"golang.org/x/image/font/basicfont"
	"golang.org/x/image/math/fixed"

	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/gfx/widgets"
	"github.com/federico-pepe/ableton-push-hack/core/rec"
	"push-manager/plugintree"
	"push-manager/rscript"
	"push-manager/safestart"
	"push-manager/update"
	"push-manager/vst3scan"
)

// recUpdate is what the update bar knows.
type recUpdate struct {
	Pending, NeedsInstaller string // versions
	Asks                    bool
	Phase, Version, Error   string // of the running update
	Notice                  string
	Result                  *update.Result
}

type recMidi struct{ Intercept, Forward bool }

// recShown is all a tab shows.
type recShown struct {
	Tabs   []string
	Active int
	Kind   string
	Panel  Panel
	Midi   recMidi
	Events []midiEventJSON // newest first
	Update recUpdate
	Build  string
}

type recScreen struct {
	name   string
	panel  func() Panel // in the made-up time of the case
	tabs   []string     // around it. nil: alone
	active int
	midi   recMidi
	events []midiEventJSON // oldest first
	update recUpdate
	system string // state file of the update check, "none": no address
}

func (c recScreen) run(t *testing.T) {
	rec.Case(c.name)
	synctest.Test(t, func(t *testing.T) {
		quietly(t)
		in := recShown{Active: c.active, Midi: c.midi, Update: c.update, Build: buildVersion}
		p := c.panel()
		in.Panel, in.Kind = p, strings.TrimPrefix(fmt.Sprintf("%T", p), "*main.")
		s := &ShadowUI{active: true, panels: []Panel{p}, panelIdx: c.active}
		if c.tabs != nil {
			s.panels = nil
			for i, l := range c.tabs {
				if i == c.active {
					s.panels = append(s.panels, p)
				} else {
					s.panels = append(s.panels, &RemotePanel{label: l, last: time.Now()})
				}
			}
		}
		for _, x := range s.panels {
			in.Tabs = append(in.Tabs, x.Label())
		}

		midiFiltData[4] = map[bool]byte{true: 1}[c.midi.Intercept]
		midiForwardEnabled = c.midi.Forward
		for _, e := range c.events {
			midiAppend(e)
			in.Events = append([]midiEventJSON{e}, in.Events...)
		}
		if n := len(in.Events); n > midiRingSize {
			in.Events = in.Events[:midiRingSize]
		}

		u := c.update
		updatePending = func() (string, bool) { return u.Pending, u.Pending != "" }
		updateNeedsInstaller = func() (string, bool) { return u.NeedsInstaller, u.NeedsInstaller != "" }
		if u.Asks {
			updatePrompt.Press(updatePrompt.Open, 127, true, time.Now())
		}
		if u.Phase != "" {
			updateApplier = update.NewApplier(update.ApplyConfig{})
			updateApplier.RecPhase(u.Phase, u.Version, u.Error)
		}
		if u.Notice != "" {
			updateNote(u.Notice)
		}
		if u.Result != nil {
			updateDir = t.TempDir()
			b, _ := json.Marshal(u.Result)
			if err := os.WriteFile(filepath.Join(updateDir, "last_result.json"), b, 0o644); err != nil {
				t.Fatal(err)
			}
		}
		if c.system != "" {
			cfg := update.Config{Installed: buildVersion}
			if c.system != "none" {
				cfg.URL, cfg.StatePath = "http://update.invalid", filepath.Join(t.TempDir(), "state")
				if err := os.WriteFile(cfg.StatePath, []byte(c.system), 0o644); err != nil {
					t.Fatal(err)
				}
			}
			updateChecker = update.New(cfg)
			st := updateChecker.Status()
			rec.Line("update check", st.NoAddress, st.Refused)
		}

		rec.Line("input", in)
		s.renderFrame()
		leds := p.BotLEDColors()
		updateOverrideLEDs(&leds)
		rec.Line("leds", leds)
		synctest.Wait()
	})
}

// quietly: nothing of the case before, no device, no log.
func quietly(t *testing.T) {
	log.SetOutput(io.Discard)
	pending, needs := updatePending, updateNeedsInstaller
	t.Cleanup(func() { updatePending, updateNeedsInstaller = pending, needs })
	buildVersion = "1.2.3"
	midiFiltData = make([]byte, midiFiltSize)
	midiForwardEnabled = false
	midiWriteIdx, midiTotal, midiStart = 0, 0, time.Now()
	updateApplier, updateChecker, updateDir = nil, nil, ""
	updNotice, updUntil, updResult = "", time.Time{}, ""
	updResultAt, updResultKey, updResultRead = time.Time{}, time.Time{}, time.Time{}
	updatePrompt = &update.Prompt{Open: CCScreenBot8, OK: CCScreenBot7, Cancel: CCScreenBot8, Timeout: updPromptWait}
	shm = &coredisplay.Shm{Path: filepath.Join(t.TempDir(), "no framebuf")}
	midiOut, recPictures = nil, false
}

func TestScreens(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("screens.txt")()
	rec.Theme("default", widgets.Default)
	recIcons(t)
	recHome(t)
	recSplash(t)
	recMessages()
	recParts()
	for _, c := range recPanels() {
		c.run(t)
	}
}

// ---- icons: made-up files in place of Ableton's

func recIcons(t *testing.T) {
	if err := os.MkdirAll(suiIconBase, 0o755); err != nil {
		t.Fatal(err)
	}
	names := []string{"Sidebar_Computer.png", "Sidebar_CurrentProject.png", "Sidebar_Folder.png", "Set.png", "DefaultSet.png", "Audio.png",
		"Browser_DrumRack.png", "Browser_AudioEffectRack.png", "Browser_AudioEffectPreset.png", "Browser_MidiEffectRack.png", "Browser_MidiEffectPreset.png",
		"Browser_InstrumentRack.png", "Browser_InstrumentPreset.png", pluginsPluginIcon}
	sizes := [][2]int{{24, 24}, {13, 13}, {40, 20}, {12, 26}, {7, 5}, {48, 48}, {1, 1}}
	for i, n := range names {
		w, h := sizes[i%len(sizes)][0], sizes[i%len(sizes)][1]
		m := image.NewNRGBA(image.Rect(0, 0, w, h))
		for y := 0; y < h; y++ {
			for x := 0; x < w; x++ {
				c := color.NRGBA{uint8(40*i + x*9), uint8(255 - y*8), uint8((x ^ y) * 16), 255}
				if (x-w/2)*(x-w/2)+(y-h/2)*(y-h/2) > w*h/5 {
					c.A = uint8(x * 5) // see-through at the edge
				}
				m.SetNRGBA(x, y, c)
			}
		}
		f, err := os.Create(suiIconBase + n)
		if err != nil {
			t.Fatal(err)
		}
		if err := png.Encode(f, m); err != nil {
			t.Fatal(err)
		}
		f.Close()
		rec.Case("icon/" + n)
		rec.Line("loadSuiIcon", m, loadSuiIcon(n))
		rec.Line("again", loadSuiIcon(n))
	}
	rec.Case("icon/no file")
	rec.Line("loadSuiIcon", nil, loadSuiIcon("nothing.png"))
	rec.Case("icon/no picture")
	if err := os.WriteFile(suiIconBase+"broken.png", []byte("no picture"), 0o644); err != nil {
		t.Fatal(err)
	}
	rec.Line("loadSuiIcon", nil, loadSuiIcon("broken.png"))
	rec.Stop()
}

// ---- Home

func recHome(t *testing.T) {
	entries := func(n int) (out []homeEntry) {
		colours := []string{"red", "amber", "green", "blue", "violet", "no such colour", "", "sky"}
		for i := 0; i < n; i++ {
			e := homeEntry{ID: fmt.Sprint("e", i), Label: fmt.Sprint("App ", i), Color: colours[i%len(colours)], App: i%3 != 1}
			if e.App {
				e.Running = i%2 == 0
				e.Status = [2]string{"120 bpm", "a status line that is long"}
			} else {
				e.About = [2]string{"Files and", "folders"}
			}
			out = append(out, e)
		}
		return out
	}
	app := homeEntry{ID: "a", Label: "Riffs", App: true, Running: true, Color: "orange", Status: [2]string{"playing", "Bar 4"}}
	with := func(f func(e *homeEntry)) homeEntry { e := app; f(&e); return e }
	show := func(name string, v homeView) {
		rec.Case("Home/" + name)
		rec.Line("input", v)
		imageToBGR565(renderHome(v))
		pads, ccs := homeLEDs(v)
		rec.Line("homeLEDs", pads, ccs)
	}
	for _, n := range []int{0, 1, 8, 9, 24} {
		show(fmt.Sprint(n, " entries"), homeView{Entries: entries(n)})
	}
	show("9 entries, page 2", homeView{Entries: entries(9), Cursor: 8})
	show("24 entries, page 2, last column", homeView{Entries: entries(24), Cursor: 15})
	show("24 entries, page 3", homeView{Entries: entries(24), Cursor: 17})
	show("90 entries, page 12", homeView{Entries: entries(90), Cursor: 89})
	show("app", homeView{Entries: []homeEntry{app}})
	show("tool", homeView{Entries: []homeEntry{{ID: "t", Label: "Files", Color: "blue", About: [2]string{"copy", "delete"}}}})
	show("star", homeView{Entries: []homeEntry{app, with(func(e *homeEntry) { e.Star = true })}, Cursor: 1})
	show("superstar", homeView{Entries: []homeEntry{with(func(e *homeEntry) { e.Star, e.Super = true, true }), app}, Cursor: 1})
	show("starting", homeView{Entries: []homeEntry{with(func(e *homeEntry) { e.Running, e.Starting = false, true })}, Last: "a"})
	show("stopped", homeView{Entries: []homeEntry{with(func(e *homeEntry) { e.Running = false })}, Last: "a"})
	show("last", homeView{Entries: []homeEntry{app}, Last: "a"})
	show("last is gone", homeView{Entries: []homeEntry{app}, Last: "b"})
	show("notice", homeView{Entries: []homeEntry{app}, Notice: "Riffs did not start"})
	show("long notice", homeView{Entries: []homeEntry{app}, Notice: strings.Repeat("too long ", 20)})
	show("device view on", homeView{Entries: []homeEntry{with(func(e *homeEntry) { e.HasDeviceView, e.DeviceView = true, true })}})
	show("device view off", homeView{Entries: []homeEntry{with(func(e *homeEntry) { e.HasDeviceView = true })}})
	show("names", homeView{Entries: []homeEntry{{Label: "Files"}, {Label: "Seven77"}, {Label: "Eight888"}, {Label: "A name of more than fifteen"}, {Label: "Grüße"}, {Label: "\t"}, {}}, Last: "x"})
	show("cursor behind the end", homeView{Entries: entries(3), Cursor: 5})
}

// ---- splash and messages

func recSplash(t *testing.T) {
	const msg = "Push Hack loaded..."
	source := func() *rand.Rand { return rand.New(rand.NewSource(1)) }
	stars := func(s []star) (out [][3]float64) {
		for _, x := range s {
			out = append(out, [3]float64{x.x, x.y, x.z})
		}
		return out
	}
	// The random numbers Go uses, so that Rust does not need Go's generator
	rec.Case("stars")
	r, all := source(), source()
	var used []float64
	next := func(n int) {
		used = nil
		for ; n > 0; n-- {
			used = append(used, all.Float64())
		}
	}
	s := newStars(r)
	next(3 * starCount)
	rec.Line("newStars", used, stars(s))
	for frame := 0; frame <= 150; frame++ {
		old := append([]star(nil), s...)
		stepStars(s, r, frame*1000/30)
		n := 0
		for i := range s {
			if s[i].z == 1 {
				n += 2
			}
		}
		next(n)
		if frame == 0 || frame == 9 || frame == 150 {
			rec.Line("stepStars", frame*1000/30, stars(old), used, stars(s))
		}
	}

	for _, ms := range []int{0, 299, 300, 301, 5000} {
		rec.Case(fmt.Sprint("splash/", ms, " ms"))
		r := source()
		s := newStars(r)
		for i := 0; i < ms*30/1000; i++ {
			stepStars(s, r, i*1000/30)
		}
		rec.Line("input", msg, "1.2.3", ms, stars(s))
		renderStarSplash(s, msg, "1.2.3", ms)
	}
	for _, x := range []struct{ name, msg, version string }{{"no version", msg, ""}, {"no text", "", "1.2.3"}, {"wide text", strings.Repeat("wide ", 40), strings.Repeat("9", 200)}} {
		rec.Case("splash/" + x.name)
		s := []star{{0, 0, 0.04}, {-0.99, 0.9, 0.3}, {0.5, -0.5, 1}, {1, 1, 0.05}, {-1, -1, 0.0301}}
		rec.Line("input", x.msg, x.version, 999, stars(s))
		renderStarSplash(s, x.msg, x.version, 999)
	}
}

func recMessages() {
	const letters = " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~"
	for _, m := range []struct{ name, text string }{{"one line", "MIDI intercept on"}, {"empty", ""}, {"space", " "}, {"letters 1", letters[:48]}, {"letters 2", letters[48:]},
		{"not ASCII", "Grüße 😀 …"}, {"too long", letters + letters}, {"new line", "a\nb"}} {
		rec.Case("message/" + m.name)
		rec.Line("input", m.text)
		rec.End(nil, renderOSDFrame(m.text)[:dispFrameB]) // empty: a black frame without a picture. Else the case has ended before
	}
	for _, m := range []struct {
		name  string
		lines []OSDLine
	}{
		{"three lines", []OSDLine{{"PUSH HACK", 2}, {"Loaded", 1}, {"Warm Pad", 1}}}, {"no lines", nil}, {"empty lines", []OSDLine{{"", 2}, {"x", 0}, {"y", -1}}},
		{"one of them empty", []OSDLine{{"A", 3}, {"", 1}, {"gjpqy", 1}}}, {"too high", []OSDLine{{"One", 5}, {"Two", 5}, {"Three", 5}}}, {"too wide", []OSDLine{{letters, 3}, {letters, 1}}},
	} {
		rec.Case("message/" + m.name)
		rec.Line("input", m.lines)
		rec.End(nil, renderOSDFrameLines(m.lines)[:dispFrameB])
	}
	rec.Case("test picture") // go through the scaler: a picture of another size
	img := rec.Canvas(200, 50, "pattern")
	rec.End(img, coredisplay.ToBGR565(img)[:dispFrameB])
}

// recParts: what only Push Manager draws with, at more places than the screens do.
func recParts() {
	d := rand.New(rand.NewSource(7))
	c := func() color.NRGBA {
		return color.NRGBA{uint8(d.Intn(256)), uint8(d.Intn(256)), uint8(d.Intn(256)), 255}
	}
	for i := 0; i < 50; i++ {
		for _, f := range []struct {
			name string
			draw func(*image.NRGBA, int, int, int, color.NRGBA)
		}{{"drawStar", drawStar}, {"drawRing", drawRing}} {
			rec.Case(fmt.Sprint(f.name, "/", i))
			m := image.NewNRGBA(image.Rect(0, 0, 40, 40))
			x, y, r, col := d.Intn(50)-5, d.Intn(50)-5, d.Intn(16), c()
			rec.Line("input", x, y, r, col)
			f.draw(m, x, y, r, col)
			rec.End(m, nil)
		}
		rec.Case(fmt.Sprint("blend/", i))
		a, b, k := c(), c(), d.Float64()
		rec.Line("blend", []any{a, b, k}, blend(a, b, k))
	}
	rec.Case("paletteRGB")
	for _, n := range []string{"red", "gray_blue", "", "Amber", "nothing"} {
		rec.Line("paletteRGB", n, paletteRGB(n))
	}
	rec.Case("prepLines")
	for _, s := range []string{"", "one", strings.Repeat("word ", 27), strings.Repeat("word ", 200), strings.Repeat("x", 300), "Grüße an alle"} {
		rec.Line("prepLines", s, prepLines(s))
	}
	rec.Case("asciiLine")
	for _, s := range []string{"", "Grüße\n", strings.Repeat("x", 130)} {
		rec.Line("asciiLine", s, asciiLine(s, 120))
		rec.Line("asciiOnly", s, asciiOnly(s))
	}

	// The second font (messages, splash): 7 x 13, base line under row 11
	rec.Case("font of the messages")
	for _, r := range append([]rune(nil), []rune(" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~\ufffd")...) {
		m := image.NewNRGBA(image.Rect(0, 0, 21, 13))
		(&font.Drawer{Dst: m, Src: image.White, Face: basicfont.Face7x13, Dot: fixed.P(7, 11)}).DrawString(string(r))
		rows := make([]string, 13)
		for i := 0; i < 21*13; i++ {
			on := m.Pix[i*4+3] != 0
			if x := i % 21; x >= 7 && x < 14 {
				rows[i/21] += map[bool]string{false: ".", true: "#"}[on]
			} else if on {
				panic("a letter wider than 7")
			}
		}
		rec.Line("basicfont", string(r), rows)
	}
	rec.Stop()
}

// ---- the tabs

func recPanels() (all []recScreen) {
	add := func(name string, p func() Panel) *recScreen {
		all = append(all, recScreen{name: name, panel: p})
		return &all[len(all)-1]
	}
	names := []string{"FILES", "SYSTEM", "MIDI", "BROWSER", "PLUGINS", "CATALOG", "A LONG NAME OF A TAB", "É"}
	for n := 1; n <= 8; n++ {
		c := add(fmt.Sprint("Tabs/", n), func() Panel { return &RemotePanel{label: names[n-1], last: time.Now()} })
		c.tabs, c.active = names[:n], n-1
	}
	add("Tabs/first of 8", func() Panel { return &RemotePanel{label: names[0], last: time.Now()} }).tabs = names

	// FILES
	files := func(name string, f func(fp *FilePanel)) {
		add("Files/"+name, func() Panel { fp := &FilePanel{}; f(fp); return fp })
	}
	folder := []filePanelEntry{{"Samples", "/data/Samples", true, false}, {"My Project", "/data/My Project", true, false}, {"One.als project", "/data/1", true, false},
		{"Song.als", "/data/Song.als", false, false}, {"Song.als.asd", "/data/a", false, false}, {"Kick.WAV", "/data/k", false, false}, {"notes.txt", "/data/n", false, false},
		{"Grüße.mp3", "/data/g", false, false}, {strings.Repeat("long ", 30), "/data/l", false, false}}
	roots := []filePanelEntry{{"Ableton Library", "/data/Music", true, false}, {"STICK", "/run/media/STICK", true, true}}
	files("roots", func(fp *FilePanel) { fp.entries = roots })
	files("roots, on the stick", func(fp *FilePanel) { fp.entries, fp.cursor = roots, 1 })
	files("folder", func(fp *FilePanel) { fp.entries, fp.stack = folder, []string{"/data"} })
	files("scrolled", func(fp *FilePanel) { fp.entries, fp.stack, fp.cursor, fp.scroll = folder, []string{"/data"}, 8, 2 })
	files("empty", func(fp *FilePanel) { fp.stack = []string{"/data", "/data/empty"} })
	files("long path", func(fp *FilePanel) {
		fp.entries, fp.stack = folder[:1], []string{"/data/" + strings.Repeat("folder/", 12)}
	})
	files("status", func(fp *FilePanel) {
		fp.entries, fp.stack, fp.clipboard = folder, []string{"/data"}, "/data/Song.als"
		fp.setStatus("Copied: Song.als")
	})
	files("status, over", func(fp *FilePanel) {
		fp.entries, fp.status, fp.statusTime = roots, "Copied", time.Now().Add(-3*time.Second)
	})
	files("delete?", func(fp *FilePanel) {
		fp.entries, fp.stack, fp.deleteConfirm = folder, []string{"/data"}, true
		fp.setStatus("Delete \"Samples\"? Press DELETE again")
	})

	// SYSTEM
	full := SystemStats{CPUPercent: 12.34, Memory: &MemStats{Total: 8 << 30, Used: 3<<30 + 12345678}, Disk: &DiskStats{Total: 256 << 30, Used: 99 << 30},
		Battery: &BatteryStats{Percent: 87, Status: "Charging"}, UptimeSeconds: 93784.5, IPAddresses: []string{"192.168.1.20", "fe80::1"}, HotspotPassword: "secret-word"}
	runs := rscript.State{Running: true, RunningVersion: "0.9.1"}
	system := func(name string, st SystemStats, scr rscript.State, f func(u *updatePrep)) *recScreen {
		return add("System/"+name, func() Panel {
			sp := newStatsPanel()
			sp.cache, sp.script, sp.loaded, sp.lastFetch = st, scr, true, time.Now()
			if f != nil {
				sp.prep.loaded = true
				f(&sp.prep)
			}
			return sp
		})
	}
	add("System/loading", func() Panel { sp := newStatsPanel(); sp.busy = true; return sp })
	system("full", full, runs, func(*updatePrep) {})
	system("least", SystemStats{}, rscript.State{}, nil)
	system("script waits for a restart", full, rscript.State{Running: true, RunningVersion: "0.9", NeedsRestart: true}, nil)
	system("script does not run", full, rscript.State{Installed: true}, nil)
	many := full
	many.IPAddresses = strings.Fields("10.0.0.1 10.0.0.2 10.0.0.3 10.0.0.4 10.0.0.5 10.0.0.6 10.0.0.7")
	system("more lines than fit", many, runs, nil)
	system("no update address", full, runs, nil).system = "none"
	system("update refused", full, runs, nil).system = `{"releases": [{"tag": "v9.9.9", "version": "9.9.9"}], "verdict": {"version": "9.9.9", "installed": "1.2.3", "refused": "The signature is wrong é"}}`
	prep := func(name string, f func(u *updatePrep)) { system("Prepare for update, "+name, full, runs, f) }
	prep("asks", func(u *updatePrep) { u.prompt.Press(time.Now()) })
	prep("works", func(u *updatePrep) { u.busy = true })
	prep("note", func(u *updatePrep) { u.say("Cancelled. Nothing else to do.") })
	prep("long note", func(u *updatePrep) { u.say(strings.Repeat("A long reason, with é. ", 60)) })
	prep("note is over", func(u *updatePrep) { u.note, u.noteUntil = "Old", time.Now() })
	for _, s := range []string{safestart.Restart, safestart.Starting, safestart.Unchecked, safestart.Ready, "a newer word"} {
		prep(s, func(u *updatePrep) { u.state.Prepared = s })
	}
	prep("ready, with a note", func(u *updatePrep) {
		u.state.Prepared = safestart.Ready
		u.say("Could not stop push-catalog: exit status 1")
	})

	// MIDI
	for i := 0; i < 4; i++ {
		on := recMidi{i&1 != 0, i&2 != 0}
		add(fmt.Sprintf("Midi/intercept %v, forward %v", on.Intercept, on.Forward), func() Panel { return newMidiPanel() }).midi = on
	}
	events := recEvents()
	monitor := func(name string, ev []midiEventJSON, f func(mp *MidiPanel)) {
		c := add("Midi/monitor, "+name, func() Panel {
			mp := &MidiPanel{monitor: true}
			f(mp)
			return mp
		})
		c.events = ev
	}
	monitor("empty", nil, func(*MidiPanel) {})
	monitor("start", events, func(mp *MidiPanel) { mp.hideSens, mp.hideSysex, mp.hideChanPres = true, true, true })
	monitor("all", events, func(*MidiPanel) {})
	monitor("no sensing", events, func(mp *MidiPanel) { mp.hideSens = true })
	monitor("no SysEx", events, func(mp *MidiPanel) { mp.hideSysex = true })
	monitor("no CC", events, func(mp *MidiPanel) { mp.hideCC = true })
	monitor("no notes", events, func(mp *MidiPanel) { mp.hideNote = true })
	monitor("no pressure", events, func(mp *MidiPanel) { mp.hideChanPres = true })
	monitor("all hidden", events[:2], func(mp *MidiPanel) { mp.hideNote = true })
	var round []midiEventJSON
	for len(round) < midiRingSize+5 {
		round = append(round, events...)
	}
	monitor("full", round, func(*MidiPanel) {})

	// BROWSER
	presets := []PresetEntry{{Name: "Warm Pad", Category: CatInstruments, EntryType: "preset"}, {Name: "Big Rack", Category: CatInstruments, EntryType: "preset", IsRack: true},
		{Name: "Echo", Category: CatAudioFX, EntryType: "preset"}, {Name: "Dub Rack", Category: CatAudioFX, EntryType: "preset", IsRack: true},
		{Name: "Arp", Category: CatMidiFX, EntryType: "preset"}, {Name: "Chords", Category: CatMidiFX, EntryType: "preset", IsRack: true},
		{Name: "808 Kit", Category: CatDrums, EntryType: "preset", IsRack: true}, {Name: "Kick é.wav", EntryType: "sample"}, {Name: strings.Repeat("Long name ", 14), Category: "other", EntryType: "preset"}}
	browser := func(name string, f func(bp *BrowserPanel)) *recScreen {
		return add("Browser/"+name, func() Panel {
			presetIndex = presets
			for i := range presetIndex {
				presetIndex[i].Path = "/p/" + fmt.Sprint(i)
			}
			presetMetaMap = map[string]PresetMeta{"/p/2": {Favourite: true, Tags: []string{"space"}}}
			bp := &BrowserPanel{}
			f(bp)
			return bp
		})
	}
	for i, fc := range filterCycle {
		browser("filter "+fc.Label, func(bp *BrowserPanel) { bp.filterIdx = i; bp.reload() })
	}
	browser("scrolled", func(bp *BrowserPanel) { bp.reload(); bp.moveCursor(8) })
	browser("empty", func(*BrowserPanel) {})
	browser("search result", func(bp *BrowserPanel) { bp.query = "rack"; bp.reload() })
	browser("status", func(bp *BrowserPanel) { bp.reload(); bp.setStatus("Refreshing…") })
	browser("status, over", func(bp *BrowserPanel) { bp.status = "Old" })
	browser("keyboard", func(bp *BrowserPanel) { bp.reload(); bp.search = true })
	browser("keyboard, last key", func(bp *BrowserPanel) {
		bp.query = "ECHO 1"
		bp.reload()
		bp.search, bp.kbCursor = true, len(kbKeys)-1
	})
	browser("keyboard, long text", func(bp *BrowserPanel) { bp.search, bp.query = true, strings.Repeat("LONG ", 40) })

	// PLUGINS
	tree := &plugintree.Node{
		Folders: []*plugintree.Node{{Name: "Synths", Plugins: []plugintree.Plugin{{Vendor: "Vital Audio", Name: "Vital", Presets: []string{"Init", "Lead é", "Pad"}}, {Name: "No Vendor", Presets: []string{"One"}}}}, {Name: "Empty é"}},
		Plugins: []plugintree.Plugin{{Vendor: "A", Name: "Airwindows"}, {Vendor: "B", Name: "Reverb", Presets: []string{"Hall"}}, {Name: "P3"}, {Name: "P4"}, {Name: "P5"}},
	}
	plug := func(name string, f func(p *PluginsPanel)) {
		add("Plugins/"+name, func() Panel {
			p := &PluginsPanel{root: tree, vst3State: "on", lastRefresh: time.Now(), vst3Prompt: vst3scan.Prompt{TTL: vst3ConfirmTTL}}
			f(p)
			return p
		})
	}
	plug("loading", func(p *PluginsPanel) { p.root, p.vst3State, p.status = nil, "", "loading..." })
	plug("top folder", func(p *PluginsPanel) {})
	plug("scrolled", func(p *PluginsPanel) { p.moveCursor(6) })
	plug("folder", func(p *PluginsPanel) { p.trail, p.saved = []string{"Synths"}, []navPos{{}} })
	plug("empty folder", func(p *PluginsPanel) { p.trail, p.saved = []string{"Empty é"}, []navPos{{1, 0}} })
	plug("presets", func(p *PluginsPanel) {
		p.trail, p.saved, p.inPresets, p.cursor = []string{"Synths"}, []navPos{{}}, true, 2
	})
	plug("presets, no vendor", func(p *PluginsPanel) {
		p.trail, p.saved, p.inPresets, p.pluginIdx = []string{"Synths"}, []navPos{{}}, true, 1
	})
	plug("deep folder", func(p *PluginsPanel) {
		n := tree
		for i := 5; i >= 0; i-- {
			f := *n
			f.Name = fmt.Sprint("A folder number ", i)
			n = &plugintree.Node{Folders: []*plugintree.Node{&f}}
			p.trail, p.saved = append([]string{f.Name}, p.trail...), append(p.saved, navPos{})
		}
		p.root = n
	})
	plug("no plugins", func(p *PluginsPanel) { p.root, p.vst3State = &plugintree.Node{}, "off" })
	plug("folders file is wrong", func(p *PluginsPanel) { p.note = "plugin-folders.json is not valid: line 3" })
	plug("loads", func(p *PluginsPanel) { p.busy, p.status = true, "loading Vital / Pad..." })
	plug("Live restarts", func(p *PluginsPanel) { p.vst3Busy, p.status = true, vst3RestartMsg })
	plug("scan off?", func(p *PluginsPanel) { p.vst3Prompt.Press(time.Now()) })
	plug("scan on?", func(p *PluginsPanel) { p.vst3State = "off"; p.vst3Prompt.Press(time.Now()) })
	plug("scan unknown", func(p *PluginsPanel) { p.vst3State = "unknown" })

	// CATALOG
	hacks := []catalogHack{{ID: "new", Name: "New", Version: "1.0", GithubRepo: "ann/new", Author: "ann"}, {ID: "in", Name: "Installed", Version: "2.0", GithubRepo: "bob/in", Author: "Bob B"},
		{ID: "old", Name: "Old", Version: "3.0", InstalledVersion: "2.9", UpdateAvailable: true, Author: "Cem"}, {ID: "off", Name: "Off", Version: "4.0"},
		{ID: "oldoff", Name: "Old and off", Version: "5.0", InstalledVersion: "4.9", UpdateAvailable: true, GithubRepo: "eva/x"}, {ID: "f", Name: "Fé", Version: "6"}, {ID: "g", Name: "G", Version: "7"}, {ID: "h", Name: "H", Version: "8"}}
	catalog := func(name string, f func(p *CatalogPanel)) {
		add("Catalog/"+name, func() Panel {
			p := &CatalogPanel{hacks: hacks, installed: map[string]bool{"in": true, "old": true, "off": true, "oldoff": true}, enabled: map[string]bool{"in": true, "old": true}, lastRefresh: time.Now(), lastProg: time.Now()}
			f(p)
			return p
		})
	}
	for i, h := range hacks[:5] {
		catalog("on "+h.Name, func(p *CatalogPanel) { p.cursor = i })
	}
	catalog("scrolled", func(p *CatalogPanel) { p.moveCursor(7) })
	catalog("loading", func(p *CatalogPanel) { p.hacks, p.status = nil, "loading..." })
	catalog("empty", func(p *CatalogPanel) { p.hacks = nil })
	catalog("refused", func(p *CatalogPanel) { p.status = "Something else is running" })
	catalog("installs", func(p *CatalogPanel) { p.busy, p.status = true, "installing new..." })
	catalog("downloads", func(p *CatalogPanel) {
		p.busy, p.status, p.progDone, p.progTot = true, "installing new: 51 / 170 MB", 51<<20, 170<<20
	})

	// a hack's tab
	remote := func(name string, f func(p *RemotePanel)) {
		add("Remote/"+name, func() Panel { p := &RemotePanel{label: "MIXXX", last: time.Now()}; f(p); return p })
	}
	view := remoteView{Title: "Mixxx", Rows: strings.Split("Deck 1,Deck 2,Library é,Settings,Five,Six,Seven,Eight", ","), Cursor: 2, Buttons: []string{"Play", "", "Cue"}, Hint: "press to load"}
	remote("connects", func(p *RemotePanel) { p.err = "connecting..." })
	remote("empty", func(p *RemotePanel) {})
	remote("list", func(p *RemotePanel) { p.view = view })
	remote("scrolled", func(p *RemotePanel) { p.view = view; p.view.Cursor, p.scroll = 7, 2 })
	remote("status", func(p *RemotePanel) { p.view = view; p.view.Status = "Loading" })
	remote("does not answer", func(p *RemotePanel) { p.view = view; p.err = "hack not responding - is it running?" })
	remote("more than 8 buttons", func(p *RemotePanel) { p.view.Buttons = strings.Split("1,2,3,4,5,6,7,8,9", ",") })

	// the update bar over a tab
	bar := func(name string, u recUpdate) {
		c := add("Update/"+name, func() Panel { fp := &FilePanel{entries: folder, stack: []string{"/data"}}; return fp })
		c.update = u
	}
	at := time.Date(1999, 1, 2, 3, 4, 5, 0, time.UTC)
	bar("offer", recUpdate{Pending: "1.3.0"})
	bar("question", recUpdate{Pending: "1.3.0-alpha", Asks: true})
	bar("needs the installer", recUpdate{NeedsInstaller: "2.0.0"})
	bar("downloads", recUpdate{Pending: "1.3.0", Phase: "downloading", Version: "1.3.0"})
	bar("failed", recUpdate{Pending: "1.3.0", Phase: "failed", Version: "1.3.0", Error: "no space left é"})
	bar("notice", recUpdate{Pending: "1.3.0", Notice: "Install is not available"})
	bar("updated", recUpdate{Result: &update.Result{OK: true, Version: "1.2.3", At: at}})
	bar("rolled back", recUpdate{Pending: "1.3.0", Result: &update.Result{Version: "1.3.0", Error: "it did not start" + strings.Repeat(", really", 20), At: at}})
	bar("result before the installer", recUpdate{NeedsInstaller: "2.0.0", Result: &update.Result{OK: true, Version: "1.2.3", At: at}})
	return all
}

// recEvents: one line of each kind for the monitor.
func recEvents() (out []midiEventJSON) {
	big := make([]byte, 60)
	big[0], big[59] = 0xF0, 0xF7
	for i, d := range [][]byte{{0x90, 36, 100}, {0x80, 36, 0}, {0xB0, 49, 127}, {0xFE}, {0xF0, 1, 0xF7}, {0xD0, 33}, {0xE0, 0, 64}, {0xA3, 40, 9}, {0xC1, 5}, {0x90, 40, 0}, {0xBF, 127, 1},
		{0xF0, 0, 0x21, 0x1D, 1, 1, 4, 9, 0x7F, 1, 5, 0, 0x11, 1, 0, 8, 0xF7}, big, {0xF8}} {
		ints := make([]int, len(d))
		for k, b := range d {
			ints[k] = int(b)
		}
		out = append(out, midiEventJSON{TsMs: int64(i), Dir: "IN", Len: len(d), Data: ints, Decoded: decodeMIDI(d)})
	}
	return append(out, midiEventJSON{Dir: "LED", Len: 2, Data: []int{49, 300}, Decoded: "led_trigger cc=49 val=127"},
		midiEventJSON{Dir: "CHORD", Data: []int{}, Decoded: "intercept_toggle:true"})
}
