// Who has the surface: lights, screen and shared files together, as the buttons and
// the page's requests move them. Go starts several things at once here. So the
// writes of one moment are sorted ("writes"), and of each frame only the hash is there.
package main

import (
	"bytes"
	"fmt"
	"image"
	"image/color"
	"image/jpeg"
	"image/png"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"testing"
	"testing/synctest"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/alsaseq"
	coredisplay "github.com/federico-pepe/ableton-push-hack/core/display"
	"github.com/federico-pepe/ableton-push-hack/core/rec"
	"github.com/federico-pepe/ableton-push-hack/core/rec/seq"
)

const recMusic = "/data/Music" // what FILES shows

// recPicture is a picture of each kind that a page or a hack can send.
func recPicture(kind string, w, h int) image.Image {
	at := func(x, y int) color.NRGBA {
		return color.NRGBA{uint8(200 + x*37 + y*11), uint8(90 + x*5 + y*29), uint8(30 + (x+y)*17), uint8(200 - x*9)}
	}
	r := image.Rect(0, 0, w, h)
	var m interface {
		image.Image
		Set(x, y int, c color.Color)
	}
	switch kind {
	case "gray":
		m = image.NewGray(r)
	case "palette":
		m = image.NewPaletted(r, color.Palette{color.NRGBA{0, 0, 0, 255}, color.NRGBA{250, 90, 10, 255}, color.NRGBA{20, 200, 90, 128}, color.NRGBA{}})
	case "16 bits":
		m = image.NewNRGBA64(r)
	default: // PNG keeps alpha only if there is some
		m = image.NewNRGBA(r)
	}
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			c := at(x, y)
			if kind == "opaque" {
				c.A = 255
			}
			m.Set(x, y, c)
		}
	}
	return m
}

func recPNG(m image.Image) []byte {
	var b bytes.Buffer
	if err := png.Encode(&b, m); err != nil {
		panic(err)
	}
	return b.Bytes()
}

func TestSurface(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("surface.txt")()
	wasSurface, wasDefs, wasFiles, wasHacks, wasOSD := surface, panelDefs, fileOps, hacksDir, osdCh
	defer func() { surface, panelDefs, fileOps, hacksDir, osdCh = wasSurface, wasDefs, wasFiles, wasHacks, wasOSD }()

	settle := func() { synctest.Wait(); seq.Flush() }
	bare := func(name string, f func(t *testing.T, dir string)) {
		rec.Case(name)
		rec.Stop() // no drawing calls: "picture" lines
		synctest.Test(t, func(t *testing.T) {
			recNoMidi(t)
			dir := t.TempDir()
			recFiles(t, dir)
			seq.Port = 1
			recDevice(t, "seq_clients_device_v323.txt")
			initMidiOut()
			seq.Loose, recPictures = true, true
			// Three tabs that ask nobody. No hacks
			fileOps, hacksDir = NewFileOps([]string{recMusic}, false), filepath.Join(dir, "hacks")
			panelDefs = nil
			for _, d := range wasDefs {
				if d.id == "files" || d.id == "midi" || d.id == "browser" {
					d.requires = ""
					panelDefs = append(panelDefs, d)
				}
			}
			os.RemoveAll(recMusic)
			for _, f := range []string{"Kick.wav", "Set.als"} {
				if err := os.MkdirAll(filepath.Join(recMusic, "Beats"), 0o755); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(filepath.Join(recMusic, f), []byte(f), 0o644); err != nil {
					t.Fatal(err)
				}
			}
			presetIndex = []PresetEntry{{Name: "Warm Pad", Category: CatDrums, EntryType: "preset"}, {Name: "Kick", EntryType: "sample"}, {Name: "Ok", Category: CatAudioFX, EntryType: "preset"}}
			shadowUI = &ShadowUI{}
			updatePending = func() (string, bool) { return "", false }
			osdCh = make(chan OSDRequest, 8)
			entries := []homeEntry{{ID: "riffs", Label: "Riffs", App: true, Color: "red", Star: true}, {ID: "stacks", Label: "Stacks", App: true, Color: "blue"}, {ID: "files", Label: "Files", Color: "green"}}
			surface = newSurface(&deviceIO{}, func() []homeEntry { return append([]homeEntry(nil), entries...) }, nil)
			rec.Line("given", "Home", entries)
			rec.Line("given", "tabs", []string{"FILES", "MIDI", "BROWSER"}, recMusic, []string{"Beats/", "Kick.wav", "Set.als"}, presetIndex)
			midiHeldCCs, midiChordLastFire = map[uint8]bool{}, map[string]time.Time{}
			f(t, dir)
			settle()
			time.Sleep(time.Minute) // for what runs beside it
			settle()
			recFile(t, midiFiltFile)
			recFile(t, midiPassFile())
			rec.Line("mode", shm.Mode())
			seq.Loose, recPictures, usbDisp = false, false, nil
			presetIndex, midiChordList = nil, nil
			shadowUI = &ShadowUI{}
		})
	}
	flow := func(name string, f func(t *testing.T)) {
		bare(name, func(t *testing.T, dir string) {
			writeFramebuf(t, dir)
			recDo("connect")
			shm.Ensure()
			ensureMidiFilt()
			ensureMidiPass()
			f(t)
		})
	}
	// Not a multiple of the 33 ms between two frames, so nothing is by chance
	do := func(f func(), what ...any) { recDo(what...); f(); settle(); recWait(50 * time.Millisecond); settle() }
	press := func(cc uint8) {
		recComesIn(10, int(cc), 127)
		settle()
		recWait(50 * time.Millisecond)
		recComesIn(10, int(cc), 0)
		settle()
	}
	shadow := func(cc, val uint8) { do(func() { shadowUIHandleCC(cc, val) }, "shadowUIHandleCC", cc, val) }
	start := func() { do(shadowUIStart, "shadowUIStart") }
	stop := func() { do(shadowUIStop, "shadowUIStop") }

	// ---- two buttons together
	chord := func(second uint8) func(t *testing.T) {
		return func(t *testing.T) {
			recDo("initMidiChords")
			initMidiChords()
			for i := 0; i < 2; i++ {
				recComesIn(10, CCShift, 127)
				press(second)
				recComesIn(10, CCShift, 0)
				recWait(time.Second)
			}
		}
	}
	flow("chord/Shift and Settings, on and off", chord(CCSettings))
	flow("chord/Shift and Set, on and off", chord(CCSet))
	bare("chord/no files", func(t *testing.T, dir string) {
		recDo("the folder is not there")
		midiFiltFile = filepath.Join(dir, "later", "midiflt")
		for _, second := range []uint8{CCSettings, CCSet} {
			chord(second)(t)
		}
		stop()
	})

	// ---- the Shadow UI
	flow("Shadow UI/tabs", func(t *testing.T) {
		shadow(CCScreenTop1, 127) // not up yet
		do(shadowUIReload, "shadowUIReload")
		start()
		start()
		for _, cc := range []uint8{CCScreenTop2, CCScreenTop3, CCScreenTop4, CCScreenTop1} {
			shadow(cc, 127)
			shadow(cc, 0)
		}
		shadow(CCJogWheel, 1)
		for _, id := range []string{"browser", "nothing"} {
			do(func() { shadowUISwitchTo(id) }, "shadowUISwitchTo", id)
		}
		do(shadowUIReload, "shadowUIReload")
		stop()
		stop()
	})
	flow("Shadow UI/no tabs", func(t *testing.T) {
		recDo("no tabs")
		panelDefs = nil
		start()
		shadow(CCScreenBot1, 127)
		do(shadowUIReload, "shadowUIReload")
		do(shadowUIRefreshBotLEDs, "shadowUIRefreshBotLEDs")
		stop()
	})
	flow("Shadow UI/no screen", func(t *testing.T) {
		recDo("the folder is not there")
		shm = &coredisplay.Shm{Path: "/nowhere/framebuf"}
		start()
		stop()
	})
	flow("Shadow UI/MIDI tab", func(t *testing.T) {
		start()
		shadow(CCScreenTop2, 127)
		for _, cc := range []uint8{CCScreenBot1, CCScreenBot1, CCScreenBot2, CCScreenBot2, CCScreenBot4, CCScreenBot3} { // the last one: monitor
			shadow(cc, 127)
			shadow(cc, 0)
		}
		for _, cc := range []uint8{CCScreenBot1, CCScreenBot2, CCScreenBot3, CCScreenBot4, CCScreenBot5, CCScreenBot6} {
			shadow(cc, 127)
			shadow(cc, 0)
		}
		shadow(CCScreenTop2, 127) // out of the monitor
		stop()
	})
	flow("Shadow UI/monitor, another tab and back", func(t *testing.T) {
		start()
		for _, cc := range []uint8{CCScreenTop2, CCScreenBot3, CCScreenTop1, CCScreenTop2, CCScreenBot1} { // the last one: intercept, no filter
			shadow(cc, 127)
			shadow(cc, 0)
		}
		stop()
	})
	bare("Shadow UI/MIDI tab, no files", func(t *testing.T, dir string) {
		recDo("the folder is not there")
		midiFiltFile = filepath.Join(dir, "later", "midiflt")
		mp := newMidiPanel()
		do(func() { mp.HandleCC(CCScreenBot1, 127) }, "MidiPanel.HandleCC", CCScreenBot1, 127)
	})
	flow("Shadow UI/FILES tab", func(t *testing.T) {
		start()
		const down, enter, back = CCDPadDown, CCDPadRight, CCDPadLeft
		for _, cc := range []uint8{CCScreenBot4, CCScreenBot2, enter, CCScreenBot2, down, CCScreenBot1, back, CCScreenBot2, enter, enter, CCScreenBot2, // Beats/Kick.wav
			CCScreenBot3, CCScreenBot3, CCScreenBot1, CCScreenBot3, back, CCScreenBot3, CCDPadUp} {
			shadow(cc, 127)
			shadow(cc, 0)
		}
		shadow(down, 127)
		shadow(CCScreenBot1, 127)
		recDo("the copied file is gone")
		os.Remove(filepath.Join(recMusic, "Kick.wav"))
		os.RemoveAll(filepath.Join(recMusic, "Beats"))
		shadow(CCScreenBot4, 127) // no drives here
		shadow(CCScreenBot2, 127)
		stop()
	})
	flow("Shadow UI/FILES tab, errors", func(t *testing.T) {
		start()
		fp := shadowUI.panels[0].(*FilePanel)
		set := func(what string, e filePanelEntry) {
			recDo("entry", what)
			fp.mu.Lock()
			fp.entries, fp.cursor, fp.stack = []filePanelEntry{e}, 0, nil
			fp.mu.Unlock()
		}
		set("a drive that is not there", filePanelEntry{name: "USB", path: "/run/media/none", isDir: true, isUSB: true})
		shadow(CCScreenBot4, 127)
		set("a file outside", filePanelEntry{name: "hosts", path: "/etc/hosts"})
		shadow(CCScreenBot3, 127)
		shadow(CCScreenBot3, 127)
		set("a folder", filePanelEntry{name: "Beats", path: recMusic + "/Beats", isDir: true})
		shadow(CCScreenBot3, 127)
		shadow(CCScreenBot3, 127)
		stop()
	})
	flow("Shadow UI/BROWSER tab", func(t *testing.T) {
		start()
		shadow(CCScreenTop3, 127)
		for _, cc := range []uint8{CCDPadDown, CCDPadUp, CCScreenBot3, CCScreenBot3, CCDPadLeft, CCScreenBot2, // keyboard
			CCDPadRight, CCDPadDown, CCDPadUp, CCDPadLeft, CCDPadCenter, CCScreenBot2, CCDPadLeft} {
			shadow(cc, 127)
			shadow(cc, 0)
		}
		bp := shadowUI.panels[2].(*BrowserPanel)
		for _, key := range []string{"SP", "DEL", "DEL", "OK"} {
			shadow(CCScreenBot2, 127)
			for i, k := range kbKeys {
				if k == key {
					recDo("key", key)
					bp.mu.Lock()
					bp.kbCursor = i
					bp.mu.Unlock()
				}
			}
			shadow(CCJogPress, 127)
			if key != "OK" {
				shadow(CCScreenBot2, 127)
			}
		}
		stop()
	})
	flow("Shadow UI/update bar", func(t *testing.T) {
		start()
		recDo("an update waits", "2.0.0")
		updatePending = func() (string, bool) { return "2.0.0", true }
		recWait(100 * time.Millisecond)
		shadow(updatePrompt.Open, 127)
		shadow(updatePrompt.Open, 0)
		shadow(updatePrompt.Cancel, 127)
		shadow(CCScreenTop2, 127)
		stop()
	})
	flow("Shadow UI/a question is open", func(t *testing.T) {
		start()
		ask := &recAsker{RemotePanel: RemotePanel{last: time.Now().Add(time.Hour)}} // asks no hack
		recDo("a tab that asks", "its button is 25", ask.Label(), "a hack's tab: no title, no status, no rows")
		shadowUI.mu.Lock()
		shadowUI.panels[1] = ask
		shadowUI.mu.Unlock()
		shadow(CCScreenTop2, 127)
		for _, cc := range []uint8{CCScreenBot6, CCScreenBot5} {
			recDo("it asks")
			ask.asks = true
			shadow(cc, 127)
		}
		stop()
	})
	for _, full := range []bool{false, true} {
		flow(fmt.Sprint("Shadow UI/after a load, messages wait: ", full), func(t *testing.T) {
			do(func() { (&deviceIO{}).intercept(true, nil) }, "intercept", true)
			start()
			for full && len(osdCh) < cap(osdCh) {
				osdCh <- OSDRequest{}
			}
			do(func() { shadowUIExitAfterLoad("Warm Pad of more than 24 letters") }, "shadowUIExitAfterLoad", "Warm Pad of more than 24 letters")
			if !full {
				rec.Line("message", <-osdCh)
			}
		})
	}
	flow("Shadow UI/Live stops for plugins", func(t *testing.T) {
		do(func() { (&deviceIO{}).intercept(true, nil) }, "intercept", true)
		start()
		do(newVst3().BeforeStop, "newVst3", "BeforeStop")
	})

	// ---- Home and apps
	sessions := func() { // both apps run
		recDo("sessions", "riffs", []int{CCPlay, passPads}, "stacks", []int{85, 118})
		surface.SessionOpen("riffs", []int{CCPlay, passPads})
		surface.SessionOpen("stacks", []int{85, 118})
	}
	taps := func(n int) { do(func() { surface.Gesture(n) }, "Gesture", n); recWait(time.Second); settle() }
	open := func(id string) {
		do(func() { surface.mu.Lock(); defer surface.mu.Unlock(); surface.open(id) }, "open", id)
	}
	flow("Home/open and back", func(t *testing.T) {
		taps(1)
		do(surface.HelpAlone, "HelpAlone")
		do(surface.HelpAlone, "HelpAlone")
		recWait(time.Second)
	})
	for _, saw := range []bool{true, false} {
		flow(fmt.Sprint("Home/Help held, Live saw it: ", saw), func(t *testing.T) {
			do(func() { surface.LongHelp(saw) }, "LongHelp", saw)
			do(func() { surface.LongHelp(saw) }, "LongHelp", saw)
		})
	}
	flow("Home/apps come and go", func(t *testing.T) {
		sessions()
		taps(1)
		do(func() { surface.Status("riffs", [2]string{"playing", "Bar 4"}) }, "Status", "riffs", "playing", "Bar 4")
		open("riffs")
		taps(1)
		open("stacks")
		do(func() { surface.Input("stacks", false) }, "Input", "stacks", false)
		do(surface.HelpAlone, "HelpAlone")
		recWait(time.Second)
	})
	flow("Home/tool over an old hack", func(t *testing.T) {
		do(func() { shmSetMode(1) }, "SetMode", 1)
		open("files")
		recWait(300 * time.Millisecond)
		do(func() { rec.Line("liveOwns", (&deviceIO{}).liveOwns()) }, "liveOwns")
		open("files")
		do(func() { (&deviceIO{}).releaseHeld() }, "releaseHeld")
		recWait(time.Second)
		do(func() { rec.Line("liveOwns", (&deviceIO{}).liveOwns()) }, "liveOwns")
		do(func() { (&deviceIO{}).releaseHeld() }, "releaseHeld")
	})
	flow("Home/app for the device view", func(t *testing.T) {
		sessions()
		stand := func() {
			do(func() {
				surface.mu.Lock()
				defer surface.mu.Unlock()
				surface.io.take(surface.sessions["riffs"].pass)
				surface.focusAs("riffs", true)
				surface.autoAt = time.Now()
			}, "take and focusAs", "riffs", true)
		}
		view := func(cc uint8) { do(func() { surface.ViewButton(cc) }, "ViewButton", cc) }
		stand()
		view(CCDeviceView) // too early
		recWait(time.Second)
		view(CCDeviceView)
		view(CCDeviceView)
		recWait(time.Second)
		stand()
		recWait(time.Second)
		view(CCMixerView)
		recWait(time.Second)
	})
	bare("Home/no files", func(t *testing.T, dir string) {
		v := homeView{Entries: surface.entries()}
		do(func() { (&deviceIO{}).homeCover(v) }, "homeCover", v)
		do(takeDisplay, "takeDisplay")
		recDo("the folder is not there")
		midiFiltFile = filepath.Join(dir, "later", "midiflt")
		do(func() { setMidiPass([]int{85}) }, "setMidiPass", 85)
	})

	// ---- lights come back by themselves
	flow("watchInterceptOff", func(t *testing.T) {
		recDo("watchInterceptOff")
		go watchInterceptOff()
		recWait(150 * time.Millisecond)
		do(func() { (&deviceIO{}).intercept(true, nil); ledsCleared.Store(true) }, "intercept and ledsCleared", true)
		recWait(150 * time.Millisecond)
		do(func() { (&deviceIO{}).intercept(false, nil) }, "intercept", false)
		recWait(2 * time.Second)
		// The loop never ends. Next look: no files, and this
		real := fallocate
		fallocate = func(int, uint32, int64, int64) error { runtime.Goexit(); return nil }
		midiFiltMu.Lock()
		midiFiltData, midiFiltLastAttempt = nil, time.Time{}
		midiFiltMu.Unlock()
		time.Sleep(200 * time.Millisecond)
		fallocate = real
		midiFiltLastAttempt = time.Time{}
	})

	// ---- the splash
	flow("splash/moves", func(t *testing.T) {
		recDo("runStarSplash", "Push Hack loaded...", "1.2.3", 5000)
		did := runStarSplash("Push Hack loaded...", "1.2.3", splashDuration)
		rec.Line("error", did)
	})
	bare("splash/no files", func(t *testing.T, dir string) {
		recDo("runStarSplash", "x", "", 5000)
		rec.Line("error", runStarSplash("x", "", splashDuration).Error())
	})
	bare("message/no files", func(t *testing.T, dir string) {
		startOSD()
		recDo("message", "One", 1000)
		osdCh <- OSDRequest{Text: "One", Duration: time.Second}
		settle()
		close(osdCh)
	})

	// ---- requests
	send := func(h http.HandlerFunc, r *http.Request, app string) {
		if app != "" {
			r.Header.Set(appHeader, app)
			recDo("as", app)
		}
		w := httptest.NewRecorder()
		h(w, r)
		settle()
		if w.Header().Get("Content-Type") == "image/png" { // Rust may pack it in another way
			m, err := png.Decode(w.Body)
			if err != nil {
				t.Fatal(err)
			}
			rec.Line("answer", w.Code, "picture", rec.Hash(m.(*image.RGBA).Pix), w.Header().Get("X-Display-Mode"), w.Header().Get("Content-Disposition"))
			return
		}
		rec.Line("answer", w.Code, strings.TrimSpace(w.Body.String()))
	}
	ask := func(h http.HandlerFunc, method, path, body, app string) {
		recDo(method, path, body)
		send(h, httptest.NewRequest(method, path, strings.NewReader(body)), app)
	}
	upload := func(field string, b []byte, app string) {
		recDo("POST", "/api/display/image", field, rec.Hex(b))
		var body bytes.Buffer
		w := multipart.NewWriter(&body)
		p, _ := w.CreateFormFile(field, "x")
		p.Write(b)
		w.Close()
		r := httptest.NewRequest("POST", "/api/display/image", &body)
		r.Header.Set("Content-Type", w.FormDataContentType())
		send(handleDisplayImage, r, app)
	}
	flow("request/pictures", func(t *testing.T) {
		for _, k := range []string{"opaque", "see-through", "gray", "palette", "16 bits"} {
			for _, s := range [][2]int{{24, 4}, {7, 9}, {1, 1}} {
				upload("image", recPNG(recPicture(k, s[0], s[1])), "")
			}
		}
		upload("image", recPNG(recPicture("opaque", 1000, 3)), "")
	})
	flow("request/JPEG", func(t *testing.T) {
		var b bytes.Buffer
		if err := jpeg.Encode(&b, recPicture("opaque", 24, 8), nil); err != nil {
			t.Fatal(err)
		}
		upload("image", b.Bytes(), "")
	})
	flow("request/pictures that are refused", func(t *testing.T) {
		upload("image", []byte("no picture"), "")
		upload("image", recPNG(recPicture("opaque", 24, 4))[:60], "")
		upload("file", recPNG(recPicture("opaque", 1, 1)), "")
		ask(handleDisplayImage, "POST", "/api/display/image", "no form", "")
		upload("image", recPNG(recPicture("opaque", 1, 1)), "riffs")
	})
	flow("request/screen", func(t *testing.T) {
		mode := func(body, app string) { ask(handleDisplayMode, "POST", "/api/display/mode", body, app) }
		frame := func(n int, app string) {
			b := make([]byte, n)
			for i := range b {
				b[i] = byte(i*11 + i/256)
			}
			recDo("POST", "/api/display/frame", n)
			send(handleDisplayFrame, httptest.NewRequest("POST", "/api/display/frame", bytes.NewReader(b)), app)
		}
		mode(`{"mode": 3}`, "")
		mode(`{`, "")
		mode(`{"mode": 2}`, "")
		frame(dispFrameB, "")
		ask(handleDisplayScreenshot, "GET", "/api/display/screenshot", "", "")
		mode(`{"mode": 2}`, "")
		frame(dispFrameB-1, "")
		frame(dispFrameB+1, "")
		frame(dispFrameB, "riffs")
		ask(handleDisplayFrame, "GET", "/api/display/frame", "", "")
		mode(`{"mode": 0}`, "")
		sessions()
		taps(1)
		mode(`{"mode": 0}`, "")
		frame(dispFrameB, "")
		open("riffs")
		mode(`{"mode": 0}`, "stacks")
		mode(`{"mode": 1}`, "riffs")
		frame(dispFrameB, "riffs")
	})
	bare("request/screen, no files", func(t *testing.T, dir string) {
		ask(handleDisplayMode, "POST", "/api/display/mode", `{"mode": 2}`, "")
		ask(handleDisplayScreenshot, "GET", "/api/display/screenshot", "", "")
		upload("image", recPNG(recPicture("opaque", 1, 1)), "")
		recDo("POST", "/api/display/frame", dispFrameB)
		send(handleDisplayFrame, httptest.NewRequest("POST", "/api/display/frame", bytes.NewReader(make([]byte, dispFrameB))), "")
	})
	flow("request/screen over USB", func(t *testing.T) {
		do(func() { (&deviceIO{}).intercept(true, nil) }, "intercept", true)
		start()
		direct := func(body string) { ask(handleDisplayDirect, "POST", "/api/display/direct", body, "") }
		ask(handleDisplayDirect, "GET", "/api/display/direct", "", "")
		direct(`{`)
		direct(`{"enabled": false}`)
		recDo("quiet start")
		quietStart.Store(true)
		direct(`{"enabled": true}`)
		quietStart.Store(false)
		recDo("the screen is ours already")
		usbDisp = new(coredisplay.USB) // no device: nothing is drawn while this is set
		direct(`{"enabled": true}`)
		start()
	})
	flow("request/ports and colours", func(t *testing.T) {
		ask(handleMidiPorts, "GET", "/api/midi/ports", "", "")
		ask(handleMidiPorts, "GET", "/api/midi/ports?writable=1", "", "")
		recDo("quiet start")
		quietStart.Store(true)
		ask(handleMidiPorts, "GET", "/api/midi/ports", "", "")
		quietStart.Store(false)
		ask(handleMidiPalette, "POST", "/api/midi/palette", "", "")
		recDo("the folder is not there")
		alsaseq.RecClients("/nowhere/clients")
		ask(handleMidiPorts, "GET", "/api/midi/ports", "", "")
		i := 0
		seq.OnWrite = func() bool { // the Push answers each question
			paletteRespCh <- []byte{0xF0, 0, 0x21, 0x1D, 1, 1, 4, byte(i), byte(i), 1, 5, 0, 0x11, 1, 0, 8, 0xF7}
			i++
			return true
		}
		recDo("the Push answers question n", "f000211d010104 n n 0105001101 0008f7")
		ask(handleMidiPalette, "GET", "/api/midi/palette", "", "")
		seq.OnWrite = nil
		seq.Plan("write", syscall.ENODEV)
		ask(handleMidiPalette, "GET", "/api/midi/palette", "", "")
	})
	rec.Stop()
}

// recAsker is a tab with a question on its sixth button.
type recAsker struct {
	RemotePanel
	asks bool
}

func (a *recAsker) Label() string    { return "ASK" }
func (a *recAsker) askButton() uint8 { return CCScreenBot6 }
func (a *recAsker) cancelAsk() bool  { was := a.asks; a.asks = false; return was }
