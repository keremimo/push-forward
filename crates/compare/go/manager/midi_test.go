// What Push Manager makes of MIDI that comes in, and all it sends itself.
package main

import (
	"encoding/binary"
	"fmt"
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
	"github.com/federico-pepe/ableton-push-hack/core/rec"
	"github.com/federico-pepe/ableton-push-hack/core/rec/seq"
)

func hexInts(d []int) string {
	b := make([]byte, len(d))
	for i, v := range d {
		b[i] = byte(v)
	}
	return rec.Hex(b)
}

// recNoMidi: MIDI as at the start of the program, over a kernel that is new.
func recNoMidi(t *testing.T) {
	quietly(t)
	seq.Reset()
	start := time.Now()
	seq.Clock = func() int64 { return time.Since(start).Milliseconds() }
	midiTargetClient, midiTargetPort, midiSeqFd, midiAutoDetect = alsaseq.Push3ClientDefault, alsaseq.Push3PortDefault, -1, true
	midiForwardClient, midiForwardPort = 16, 2
	ledConfigs, ledToggleState = map[uint8]LEDConfig{}, map[uint8]uint8{}
	ledsCleared.Store(false)
	lastModeCC.Store(0)
	remapEnabled, remapRequireIntercept, remapMappings, remapAccum = false, false, map[string]MidiMapping{}, map[string]int{}
	paletteRespCh = make(chan []byte, 8)
	alsaseq.RecClients(filepath.Join(t.TempDir(), "no ports"))
}

func recDevice(t *testing.T, name string) {
	b, err := os.ReadFile(filepath.Join(os.Getenv("REC_DATA"), name))
	if err != nil {
		t.Fatal(err)
	}
	recPortsFile(t, string(b))
	rec.Line("ports are", name) // the text is in ports.txt, real/NAME
}

func recPortsFile(t *testing.T, text string) {
	f := filepath.Join(t.TempDir(), "clients")
	if err := os.WriteFile(f, []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
	alsaseq.RecClients(f)
}

func recPorts(t *testing.T, name, text string) {
	recPortsFile(t, text)
	rec.Line("ports are", name, text)
}

// recDo says what the case does next.
func recDo(v ...any) { rec.Line(append([]any{"do"}, v...)...) }

// recWait lets the made-up time go on.
func recWait(d time.Duration) {
	recDo("wait", d.Milliseconds())
	time.Sleep(d)
}

// recComesIn is an event from the Push.
func recComesIn(typ uint8, num, val int) {
	ev := seq.Control(typ, 0, uint32(num), int32(val))
	rec.Line("comes in", rec.Hex(ev))
	alsaseq.Walk(ev, midiSeqHandler{})
	synctest.Wait()
}

func recConfig(cc uint8, c LEDConfig) {
	recDo("light", cc, c)
	ledConfigs[cc] = c
}

func TestMonitor(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("monitor.txt")()
	quietStart.Store(true) // no midiflt: buttons only go to the monitor
	defer quietStart.Store(false)
	for _, b := range seq.Buffers() {
		rec.Case(b.Name) // the buffer is in midi_in.txt, same name
		synctest.Test(t, func(t *testing.T) {
			recNoMidi(t)
			initMidiOut()
			midiForwardEnabled = true
			var before uint32
			h := recWalk{func() {
				for ; before != midiWriteIdx; before++ {
					e := midiRing[before%midiRingSize]
					rec.Line("event", e.Dir, e.Len, hexInts(e.Data), e.Decoded)
				}
			}}
			alsaseq.Walk(b.Bytes, h)
			synctest.Wait()
		})
	}
	rec.Stop()
}

// recWalk marks events that Rust shows in another way (plan, M2).
type recWalk struct{ flush func() }

func (h recWalk) Fixed(typ uint8, src alsaseq.Addr, data []byte) {
	if typ == alsaseq.EvPgmChange {
		if p, v := binary.LittleEndian.Uint32(data[4:]), binary.LittleEndian.Uint32(data[8:]); p&0x7F != v&0x7F {
			rec.Line("differs", "program change: Go shows param, the kernel has the number in value. Rust shows", v&0x7F)
		}
	}
	midiSeqHandler{}.Fixed(typ, src, data)
	h.flush()
}

func (h recWalk) VarLen(typ uint8, src alsaseq.Addr, payload []byte) {
	midiSeqHandler{}.VarLen(typ, src, payload)
	h.flush()
}

func TestSends(t *testing.T) {
	if !rec.On() {
		t.Skip("only for record.sh")
	}
	defer rec.Open("manager_out.txt")()
	did := func(err error) {
		if err != nil {
			rec.Line("error", err.Error())
		}
	}
	do := recDo
	start := func() { do("initMidiOut"); initMidiOut() }
	cc := func(ch, n byte, v int32) { do("sendSeqCC", ch, n, v); did(sendSeqCC(ch, n, v)) }
	note := func(ch, n, v byte) { do("sendSeqNote", ch, n, v); did(sendSeqNote(ch, n, v)) }
	sysex := func(b ...byte) { do("sendSeqSysEx", rec.Hex(b)); did(sendSeqSysEx(b)) }
	clearAll := func(but uint8) { do("clearAllLEDs", but); clearAllLEDs(but) }
	trigger := func(n, c uint8) { do("triggerLED", n, c); triggerLED(n, c) }
	exclusive := func(n, c uint8) { do("exclusiveLED", n, c); exclusiveLED(n, c) }
	cleared := func(on bool) { do("ledsCleared", on); ledsCleared.Store(on) }
	restore := func() { do("restorePushLEDs"); restorePushLEDs(); do("repaintLivePads"); repaintLivePads() }
	flow := func(name string, f func(t *testing.T)) {
		rec.Case(name)
		synctest.Test(t, func(t *testing.T) {
			recNoMidi(t)
			f(t)
			time.Sleep(time.Minute) // for what runs beside it
		})
	}
	out := func(name string, f func(t *testing.T)) {
		flow(name, func(t *testing.T) {
			seq.Port = 1
			start()
			f(t)
		})
	}

	flow("start/out", func(t *testing.T) { start(); cc(0, 1, 2) })
	flow("start/no device", func(t *testing.T) {
		seq.Plan("open", syscall.ENOENT)
		start()
		cc(0, 1, 2)
		note(0, 1, 2)
		sysex(0xF0, 0xF7)
		midiForwardEnabled = true
		do("forwardSeqEvent", 6, rec.Hex(make([]byte, 12)))
		forwardSeqEvent(6, make([]byte, 12))
		do("tapAppButton", 128, 0, 49)
		tapAppButton(alsaseq.Addr{Client: 128}, 49)
	})
	flow("start/no port", func(t *testing.T) {
		seq.Plan("CREATE_PORT", syscall.ENOMEM)
		start()
	})

	// The reader: from the start to the end of one connection
	reader := func(name string, before, during func(t *testing.T)) {
		flow("reader/"+name, func(t *testing.T) {
			before(t)
			done := make(chan error, 1)
			do("readAlsaSeq")
			go func() { done <- readAlsaSeq() }()
			synctest.Wait()
			rec.Line("online", midiOnline, midiTargetClient, midiTargetPort)
			during(t)
			synctest.Wait()
			did(<-done)
		})
	}
	nothing := func(*testing.T) {}
	stop := func(t *testing.T) {
		seq.Plan("read", syscall.ENODEV)
		seq.Send(seq.Control(10, 0, 49, 127))
	}
	reader("no list of ports", nothing, stop)
	for _, f := range []string{"seq_clients_bare.txt", "seq_clients_usb_attached.txt", "seq_clients_device_v323.txt"} {
		reader(f, func(t *testing.T) { recDevice(t, f) }, stop)
	}
	reader("another port is chosen", nothing, func(t *testing.T) {
		do("subscribeMidiPort", 24, 1)
		subscribeMidiPort(24, 1)
		synctest.Wait()
		cc(0, 1, 2)
	})
	reader("no device", func(t *testing.T) { seq.Plan("open", syscall.ENOENT) }, nothing)
	reader("no port", func(t *testing.T) { seq.Plan("CREATE_PORT", syscall.ENOMEM) }, nothing)
	reader("refused", func(t *testing.T) { seq.Plan("SUBSCRIBE_PORT", syscall.EPERM) }, nothing)
	flow("reader/tries again each 5 s", func(t *testing.T) {
		seq.Plan("open", syscall.ENOENT, syscall.EBUSY)
		seq.Plan("SUBSCRIBE_PORT", syscall.ENODEV)
		end := recOpens(4)
		do("startMidiReader")
		startMidiReader()
		<-end
	})
	for _, up := range []string{"29.5 100", "30.0 1", "0.01 0", "x", ""} {
		flow("boot/uptime "+up, func(t *testing.T) {
			f := filepath.Join(t.TempDir(), "uptime")
			if err := os.WriteFile(f, []byte(up), 0o644); err != nil {
				t.Fatal(err)
			}
			recUptime = f
			do("uptime", up)
			start := time.Now()
			waitForBootSettle()
			rec.Line("waited ms", time.Since(start).Milliseconds())
			alsaseq.RecUptime(f)
			start = time.Now()
			alsaseq.WaitForBootSettle()
			rec.Line("waited ms", time.Since(start).Milliseconds())
			do("no uptime")
			recUptime = filepath.Join(t.TempDir(), "nothing")
			alsaseq.RecUptime(recUptime)
			waitForBootSettle()
			alsaseq.WaitForBootSettle()
		})
	}

	out("send/one of each", func(t *testing.T) {
		cc(0, 102, 127)
		cc(15, 0, 0)
		note(0, 36, 11)
		sysex(0xF0, 1, 2, 0xF7)
	})
	out("send/device gone", func(t *testing.T) {
		seq.Plan("write", syscall.ENODEV, syscall.ENXIO, syscall.EINVAL)
		cc(0, 102, 127)
		note(0, 36, 11)
		sysex(0xF0, 1, 2, 0xF7)
	})
	out("palette/answers", func(t *testing.T) {
		i := 0
		seq.OnWrite = func() bool { // the Push answers each question
			b := []byte{0xF0, 0, 0x21, 0x1D, 1, 1, 4, byte(i), byte(i), 1, 5, 0, 0x11, 1, 0, 8, 0xF7}
			rec.Line("answer of the Push", rec.Hex(b))
			paletteRespCh <- b
			i++
			return true
		}
		all, err := queryColorPalette()
		did(err)
		rec.Line("palette", len(all), all[127])
	})
	out("palette/no answer", func(t *testing.T) {
		do("an old answer waits", "01")
		paletteRespCh <- []byte{1}
		_, err := queryColorPalette()
		did(err)
	})
	out("palette/wrong answer", func(t *testing.T) {
		do("the answer after 1 ms", "f0f7")
		go func() { time.Sleep(time.Millisecond); paletteRespCh <- []byte{0xF0, 0xF7} }()
		_, err := queryColorPalette()
		did(err)
	})
	out("palette/device gone", func(t *testing.T) {
		seq.Plan("write", syscall.ENODEV)
		_, err := queryColorPalette()
		did(err)
	})

	// The lights
	out("lights/clear all", func(t *testing.T) { clearAll(0) })
	out("lights/clear all but Settings", func(t *testing.T) { clearAll(CCSettings) })
	out("lights/clear, some stay", func(t *testing.T) {
		do("clearLEDsBut", CCHelp, []int{CCPlay, CCRecord}, false)
		clearLEDsBut(CCHelp, map[uint8]bool{CCPlay: true, CCRecord: true}, false)
	})
	out("lights/clear, pads stay", func(t *testing.T) { do("clearLEDsBut", 0, nil, true); clearLEDsBut(0, nil, true) })
	out("lights/press", func(t *testing.T) {
		trigger(85, 127)
		trigger(85, 127)
		for _, on := range []bool{true, false} {
			do("momentaryLED", 86, 11, on)
			momentaryLED(86, 11, on)
		}
		recConfig(102, LEDConfig{Mode: LEDModeExclusive, Group: "g"})
		recConfig(103, LEDConfig{Mode: LEDModeExclusive, Group: "g"})
		exclusive(102, 122)
		exclusive(103, 122)
		exclusive(20, 5)
	})
	out("lights/that move", func(t *testing.T) {
		for _, kind := range []string{"", LEDAnimOneShot, LEDAnimPulse, LEDAnimBlink, "?"} {
			for _, speed := range []string{LEDAnimSpeed24th, LEDAnimSpeed16th, LEDAnimSpeed8th, LEDAnimSpeedQuarter, LEDAnimSpeedHalf, ""} {
				do("sendLEDAnim", 85, kind, speed, 9, 127)
				sendLEDAnim(85, LEDConfig{AnimType: kind, AnimSpeed: speed, AnimColor: 9}, 127)
			}
		}
		do("sendLEDAnim", 85, LEDAnimBlink, LEDAnimSpeedHalf, 9, 0)
		sendLEDAnim(85, LEDConfig{AnimType: LEDAnimBlink, AnimSpeed: LEDAnimSpeedHalf, AnimColor: 9}, 0)
	})
	out("lights/bottom buttons", func(t *testing.T) { do("updateBotLEDs", "MidiPanel"); updateBotLEDs(newMidiPanel()) })

	// Presses into Live's own input
	for _, mode := range []uint32{0, CCSession} {
		out(fmt.Sprint("taps/lights come back, mode ", mode), func(t *testing.T) {
			recDevice(t, "seq_clients_device_v323.txt")
			do("lastModeCC", mode)
			lastModeCC.Store(mode)
			restore() // nothing was cleared
			cleared(true)
			restore()
		})
	}
	tap := func(d *deviceIO) { do("tapLive", CCMixerView); d.tapLive(CCMixerView) }
	help := func(d *deviceIO, held bool) { do("closeLiveHelp", held); d.closeLiveHelp(held) }
	out("taps/no Live", func(t *testing.T) {
		cleared(true)
		restore()
		d := &deviceIO{}
		help(d, true)
		tap(d)
		do("settleLive")
		settleLive()
	})
	out("taps/help and mixer", func(t *testing.T) {
		recDevice(t, "seq_clients_device_v323.txt")
		d := &deviceIO{}
		help(d, true)
		help(d, false)
		tap(d)
		recWait(time.Second)
	})

	out("remap", func(t *testing.T) {
		remapEnabled, remapOutClient, remapOutPort = true, 20, 1
		do("remap to", 20, 1)
		put := func(m MidiMapping) { do("mapping", m); remapMappings[srcKey(m.SrcType, m.SrcCh, m.SrcNum)] = m }
		put(MidiMapping{SrcType: "cc", SrcNum: 71, Relative: true, OutType: "cc", OutCh: 2, OutNum: 7, OutMax: 127})
		put(MidiMapping{SrcType: "cc", SrcNum: 85, OutType: "note", OutCh: 9, OutNum: 60, OutMin: 10, OutMax: 100})
		put(MidiMapping{SrcType: "note", SrcCh: 1, SrcNum: 36, OutType: "cc", OutNum: 64, OutMin: 127, OutMax: 0})
		for _, e := range [][4]int{{0, 71, 1, 0}, {0, 71, 5, 0}, {0, 71, 127, 0}, {0, 71, 100, 0}, {0, 85, 127, 0}, {0, 85, 0, 0}, {1, 36, 64, 1}, {1, 36, 0, 1}, {0, 1, 1, 0}} {
			kind := []string{"cc", "note"}[e[3]]
			rec.Line("remap", kind, e[0], e[1], e[2], applyRemap(kind, uint8(e[0]), uint8(e[1]), uint8(e[2])))
		}
		do("remap to", 0, 1)
		remapOutClient = 0
		rec.Line("no way out", applyRemap("cc", 0, 85, 127))
		do("remap only with intercept")
		remapRequireIntercept = true
		rec.Line("no intercept", applyRemap("cc", 0, 85, 127))
	})

	// Presses that light a button, and what the Shadow UI and Home send
	out("lights/buttons pressed while Live has none", func(t *testing.T) {
		do("intercept is on")
		midiFiltData[4] = 1
		recConfig(86, LEDConfig{Mode: LEDModeMomentary, Color: 11})
		recConfig(102, LEDConfig{Mode: LEDModeExclusive, Color: 122, Group: "g"})
		recConfig(103, LEDConfig{Mode: LEDModeExclusive, Color: 122, Group: "g"})
		recConfig(87, LEDConfig{Mode: LEDModeTrigger, Color: 9, AnimType: LEDAnimPulse, AnimSpeed: LEDAnimSpeed8th, AnimColor: 3})
		for _, v := range [][2]int{{85, 127}, {85, 0}, {85, 127}, {86, 127}, {86, 0}, {102, 127}, {103, 127}, {87, 127}, {71, 127}, {14, 127}, {85, 5}} {
			recComesIn(10, v[0], v[1])
		}
	})
	out("lights/device gone", func(t *testing.T) { // each is tried all the same
		do("each write fails", int(syscall.ENODEV))
		seq.Fail["write"] = make([]seq.Errno, 1000)
		for i := range seq.Fail["write"] {
			seq.Fail["write"][i] = syscall.ENODEV
		}
		clearAll(CCSettings)
		do("clearLEDsBut", CCHelp, nil, false)
		clearLEDsBut(CCHelp, nil, false)
		recConfig(102, LEDConfig{Mode: LEDModeExclusive, Group: "g", AnimType: LEDAnimPulse, AnimSpeed: LEDAnimSpeed8th})
		recConfig(103, LEDConfig{Mode: LEDModeExclusive, Group: "g"})
		exclusive(102, 122)
		exclusive(103, 122)
		do("lights that are on", []int{85}, "DELETE /api/midi/led/states")
		ledToggleState = map[uint8]uint8{85: 127}
		handleMidiLedStates(httptest.NewRecorder(), httptest.NewRequest("DELETE", "/", nil))
	})
	out("lights/FILTER and REFRESH held", func(t *testing.T) {
		bp := &BrowserPanel{}
		for _, v := range [][2]uint8{{CCScreenBot3, 127}, {CCScreenBot3, 0}, {CCScreenBot4, 0}, {CCScreenBot3, 1}} {
			do("BrowserPanel.HandleCC", v[0], v[1])
			bp.HandleCC(v[0], v[1])
		}
	})
	out("lights/Shadow UI ends", func(t *testing.T) { do("shadowUnregisterLEDs"); shadowUnregisterLEDs() })
	out("lights/Home sends only what changed", func(t *testing.T) {
		v := homeView{Entries: []homeEntry{{ID: "a", Label: "A", App: true, Running: true, Color: "red"}}}
		pads, ccs := homeLEDs(v)
		d := &deviceIO{pads: pads, ccs: ccs}
		do("homeShow, all lights are right", v)
		d.homeShow(v)
		rec.Line("do", "star")
		v.Entries[0].Star = true
		d.homeShow(v)
		do("homeShow, no light is known")
		d = &deviceIO{} // all: Go sends it in any order, so only the number of writes
		n := 0
		seq.OnWrite = func() bool { n++; return false }
		d.homeShow(v)
		seq.OnWrite = nil
		rec.Line("writes for all lights", n)
	})

	// Requests of the page and of hacks
	ask := func(h http.HandlerFunc, method, path, body string) {
		w := httptest.NewRecorder()
		if len(body) > 200 {
			rec.Line("do", method, path, fmt.Sprint(len(body), " bytes, ", rec.Hash([]byte(body))))
		} else {
			rec.Line("do", method, path, body)
		}
		h(w, httptest.NewRequest(method, path, strings.NewReader(body)))
		rec.Line("answer", w.Code, strings.TrimSpace(w.Body.String()))
	}
	out("requests/lights", func(t *testing.T) {
		for _, b := range []string{`{"type":"cc","cc":102,"value":127}`, `{"type":"note","channel":15,"note":36,"velocity":5}`, `{"type":"cc","cc":128}`, `{"type":"note","velocity":-1}`, `{"type":"x"}`, `{`} {
			ask(handleMidiLed, "POST", "/api/midi/led", b)
		}
		trigger(85, 127)
		ask(handleMidiLedStates, "DELETE", "/api/midi/led/states", "")
	})
	out("requests/ports", func(t *testing.T) {
		recDevice(t, "seq_clients_device_v323.txt")
		for _, w := range []bool{false, true} {
			p, err := enumMidiPorts(w)
			rec.Line("enumMidiPorts", w, p, err != nil)
		}
	})

	// Taking the buttons and the screen: MIDI and shared files in one order
	surfaceFlow := func(name string, f func(d *deviceIO)) {
		out("surface/"+name, func(t *testing.T) {
			recDevice(t, "seq_clients_device_v323.txt")
			dir := t.TempDir()
			recFiles(t, dir)
			writeFramebuf(t, dir)
			do("connect")
			shm.Ensure()
			ensureMidiFilt()
			ensureMidiPass()
			f(&deviceIO{})
			recWait(3 * time.Second)
			recFile(t, midiFiltFile)
			recFile(t, midiPassFile())
			px, _, _ := shm.ReadFrame()
			rec.Line("frame", rec.Hash(px))
			rec.Line("mode", shm.Mode())
		})
	}
	take := func(d *deviceIO, pass ...int) { do("take", pass); d.take(pass) }
	surfaceFlow("take all, give back", func(d *deviceIO) { take(d); do("release"); d.release() })
	surfaceFlow("take, pads and some buttons stay with Live", func(d *deviceIO) { take(d, CCPlay, CCRecord, 118, passPads) })
	surfaceFlow("take, then the pads go to Live", func(d *deviceIO) {
		take(d)
		pass := []int{passPads, CCNote, CCSession}
		do("setPass", pass)
		d.setPass(pass)
	})
	surfaceFlow("take it again", func(d *deviceIO) { take(d); take(d, 85) })
	surfaceFlow("requests of an old hack", func(d *deviceIO) {
		ask(handleMidiFilter, "POST", "/api/midi/filter", `{"enabled": true, "pass_cc": [85, 86, 88, -1]}`)
		ask(handleDisplayMode, "POST", "/api/display/mode", `{"mode": 2}`)
		ask(handleDisplayFrame, "POST", "/api/display/frame", strings.Repeat("ab", dispFrameB/2))
		ask(handleDisplayStatus, "GET", "/api/display/status", "")
		ask(handleDisplayMode, "POST", "/api/display/mode", `{"mode": 0}`)
		ask(handleMidiFilter, "POST", "/api/midi/filter", `{"enabled": false}`)
	})
	surfaceFlow("screen only", func(d *deviceIO) { take(d, 85); do("screenOnly"); d.screenOnly() })

	// The second client: it reads the lights of the Push app
	const output = "Client 128 : \"Push\" [User]\n  Port %d : \"Ableton Internal Output\" (RWe-)\n%s"
	list := func(port int, more string) string { return fmt.Sprintf(output, port, more) }
	lights := func(name string, opens int, f func(t *testing.T)) {
		flow("Device View/"+name, func(t *testing.T) {
			seq.Client = 130
			recPorts(t, "port 0", list(0, ""))
			d := &devViewState{appsAt: time.Now().Add(time.Hour)}
			end := recOpens(opens)
			do("watchLights")
			go d.watchLights()
			synctest.Wait()
			f(t)
			rec.Line("Push's view", d.pushKnown, d.pushDevice)
			<-end
		})
	}
	gone := func() {
		rec.Line("do", "device gone")
		seq.Plan("read", syscall.ENODEV)
		seq.Send(seq.Control(10, 0, 1, 1))
	}
	subscribed := list(0, "    Connecting To: 130:0\n")
	lights("reads", 2, func(t *testing.T) {
		recPorts(t, "subscribed", subscribed)
		for _, v := range [][2]int{{110, 127}, {110, 0}, {110, 14}, {111, 127}, {110, 64}} {
			seq.Send(seq.Control(10, 0, uint32(v[0]), int32(v[1])))
		}
		seq.Send(seq.Event(6, 128, 0, 0, 110, 127))
		seq.Send(seq.SysEx(seq.Payload(10)))
		recWait(11 * time.Second)
		gone()
	})
	lights("Push restarts, same number", 2, func(t *testing.T) { recWait(6 * time.Second); gone() })
	lights("EBUSY counts as subscribed", 2, func(t *testing.T) {
		seq.Plan("SUBSCRIBE_PORT", syscall.EBUSY)
		recWait(6 * time.Second)
		gone()
	})
	lights("refused, starts over", 2, func(t *testing.T) {
		seq.Plan("SUBSCRIBE_PORT", syscall.EINVAL)
		recWait(6 * time.Second)
	})
	lights("Push restarts, other port", 2, func(t *testing.T) { recPorts(t, "port 1", list(1, "")); recWait(6 * time.Second) })
	lights("one miss, then back", 2, func(t *testing.T) {
		recPorts(t, "none", "")
		recWait(6 * time.Second)
		recPorts(t, "subscribed", subscribed)
		recWait(10 * time.Second)
		gone()
	})
	lights("two misses", 2, func(t *testing.T) {
		recPorts(t, "none", "")
		recWait(21 * time.Second)
		recPorts(t, "port 0", list(0, ""))
	})
	flow("Device View/cannot start", func(t *testing.T) {
		recPorts(t, "port 0", list(0, ""))
		seq.Plan("open", syscall.ENOENT)
		seq.Plan("CREATE_PORT", syscall.ENOMEM)
		seq.Plan("SUBSCRIBE_PORT", syscall.EPERM)
		end := recOpens(4)
		do("watchLights")
		go (&devViewState{}).watchLights()
		<-end
	})
	rec.Stop()
}

// recOpens lets a loop that never ends stop at open number n. The channel closes then.
func recOpens(n int) <-chan struct{} {
	end := make(chan struct{})
	seq.OnOpen = func() {
		if n--; n == 0 {
			rec.Line("the test ends here")
			close(end)
			runtime.Goexit()
		}
	}
	return end
}
