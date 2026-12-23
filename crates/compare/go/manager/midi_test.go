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
	recPorts(t, name, string(b))
}

func recPorts(t *testing.T, name, text string) {
	f := filepath.Join(t.TempDir(), "clients")
	if err := os.WriteFile(f, []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
	rec.Line("ports are", name)
	alsaseq.RecClients(f)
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
			initMidiOut()
			f(t)
		})
	}

	flow("start/out", func(t *testing.T) { initMidiOut(); did(sendSeqCC(0, 1, 2)) })
	flow("start/no device", func(t *testing.T) {
		seq.Fail["open"] = []seq.Errno{syscall.ENOENT}
		initMidiOut()
		did(sendSeqCC(0, 1, 2))
		did(sendSeqNote(0, 1, 2))
		did(sendSeqSysEx([]byte{0xF0, 0xF7}))
		midiForwardEnabled = true
		forwardSeqEvent(6, make([]byte, 12))
		tapAppButton(alsaseq.Addr{Client: 128}, 49)
	})
	flow("start/no port", func(t *testing.T) {
		seq.Fail["CREATE_PORT"] = []seq.Errno{syscall.ENOMEM}
		initMidiOut()
	})

	// The reader: from the start to the end of one connection
	reader := func(name string, before, during func(t *testing.T)) {
		flow("reader/"+name, func(t *testing.T) {
			before(t)
			done := make(chan error, 1)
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
		seq.Fail["read"] = []seq.Errno{syscall.ENODEV}
		seq.Send(seq.Control(10, 0, 49, 127))
	}
	reader("no list of ports", nothing, stop)
	for _, f := range []string{"seq_clients_bare.txt", "seq_clients_usb_attached.txt", "seq_clients_device_v323.txt"} {
		reader(f, func(t *testing.T) { recDevice(t, f) }, stop)
	}
	reader("another port is chosen", nothing, func(t *testing.T) {
		subscribeMidiPort(24, 1)
		synctest.Wait()
		did(sendSeqCC(0, 1, 2))
	})
	reader("no device", func(t *testing.T) { seq.Fail["open"] = []seq.Errno{syscall.ENOENT} }, nothing)
	reader("no port", func(t *testing.T) { seq.Fail["CREATE_PORT"] = []seq.Errno{syscall.ENOMEM} }, nothing)
	reader("refused", func(t *testing.T) { seq.Fail["SUBSCRIBE_PORT"] = []seq.Errno{syscall.EPERM} }, nothing)
	flow("reader/tries again each 5 s", func(t *testing.T) {
		seq.Fail["open"] = []seq.Errno{syscall.ENOENT, syscall.EBUSY}
		seq.Fail["SUBSCRIBE_PORT"] = []seq.Errno{syscall.ENODEV}
		end := recOpens(4)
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
			start := time.Now()
			waitForBootSettle()
			rec.Line("waited ms", time.Since(start).Milliseconds())
			alsaseq.RecUptime(f)
			start = time.Now()
			alsaseq.WaitForBootSettle()
			rec.Line("waited ms", time.Since(start).Milliseconds())
			recUptime = filepath.Join(t.TempDir(), "nothing")
			alsaseq.RecUptime(recUptime)
			waitForBootSettle()
			alsaseq.WaitForBootSettle()
		})
	}

	out("send/one of each", func(t *testing.T) {
		did(sendSeqCC(0, 102, 127))
		did(sendSeqCC(15, 0, 0))
		did(sendSeqNote(0, 36, 11))
		did(sendSeqSysEx([]byte{0xF0, 1, 2, 0xF7}))
	})
	out("send/device gone", func(t *testing.T) {
		seq.Fail["write"] = []seq.Errno{syscall.ENODEV, syscall.ENXIO, syscall.EINVAL}
		did(sendSeqCC(0, 102, 127))
		did(sendSeqNote(0, 36, 11))
		did(sendSeqSysEx([]byte{0xF0, 1, 2, 0xF7}))
	})
	out("palette/answers", func(t *testing.T) {
		i := 0
		seq.OnWrite = func() bool { // the Push answers each question
			paletteRespCh <- []byte{0xF0, 0, 0x21, 0x1D, 1, 1, 4, byte(i), byte(i), 1, 5, 0, 0x11, 1, 0, 8, 0xF7}
			i++
			return true
		}
		all, err := queryColorPalette()
		did(err)
		rec.Line("palette", len(all), all[127])
	})
	out("palette/no answer", func(t *testing.T) { paletteRespCh <- []byte{1}; _, err := queryColorPalette(); did(err) })
	out("palette/wrong answer", func(t *testing.T) {
		go func() { time.Sleep(time.Millisecond); paletteRespCh <- []byte{0xF0, 0xF7} }()
		_, err := queryColorPalette()
		did(err)
	})
	out("palette/device gone", func(t *testing.T) {
		seq.Fail["write"] = []seq.Errno{syscall.ENODEV}
		_, err := queryColorPalette()
		did(err)
	})

	// The lights
	out("lights/clear all", func(t *testing.T) { clearAllLEDs(0) })
	out("lights/clear all but Settings", func(t *testing.T) { clearAllLEDs(CCSettings) })
	out("lights/clear, some stay", func(t *testing.T) { clearLEDsBut(CCHelp, map[uint8]bool{CCPlay: true, CCRecord: true}, false) })
	out("lights/clear, pads stay", func(t *testing.T) { clearLEDsBut(0, nil, true) })
	out("lights/press", func(t *testing.T) {
		triggerLED(85, 127)
		triggerLED(85, 127)
		momentaryLED(86, 11, true)
		momentaryLED(86, 11, false)
		ledConfigs[102] = LEDConfig{Mode: LEDModeExclusive, Group: "g"}
		ledConfigs[103] = LEDConfig{Mode: LEDModeExclusive, Group: "g"}
		exclusiveLED(102, 122)
		exclusiveLED(103, 122)
		exclusiveLED(20, 5)
	})
	out("lights/that move", func(t *testing.T) {
		for _, kind := range []string{"", LEDAnimOneShot, LEDAnimPulse, LEDAnimBlink, "?"} {
			for _, speed := range []string{LEDAnimSpeed24th, LEDAnimSpeed16th, LEDAnimSpeed8th, LEDAnimSpeedQuarter, LEDAnimSpeedHalf, ""} {
				rec.Line("do", "sendLEDAnim", kind, speed)
				sendLEDAnim(85, LEDConfig{AnimType: kind, AnimSpeed: speed, AnimColor: 9}, 127)
			}
		}
		sendLEDAnim(85, LEDConfig{AnimType: LEDAnimBlink, AnimSpeed: LEDAnimSpeedHalf, AnimColor: 9}, 0)
	})
	out("lights/bottom buttons", func(t *testing.T) { updateBotLEDs(newMidiPanel()) })

	// Presses into Live's own input
	for _, mode := range []uint32{0, CCSession} {
		out(fmt.Sprint("taps/lights come back, mode ", mode), func(t *testing.T) {
			recDevice(t, "seq_clients_device_v323.txt")
			lastModeCC.Store(mode)
			restorePushLEDs() // nothing was cleared
			ledsCleared.Store(true)
			restorePushLEDs()
			repaintLivePads()
		})
	}
	out("taps/no Live", func(t *testing.T) {
		ledsCleared.Store(true)
		restorePushLEDs()
		repaintLivePads()
		d := &deviceIO{}
		d.closeLiveHelp(true)
		d.tapLive(CCMixerView)
		settleLive()
	})
	out("taps/help and mixer", func(t *testing.T) {
		recDevice(t, "seq_clients_device_v323.txt")
		d := &deviceIO{}
		d.closeLiveHelp(true)
		d.closeLiveHelp(false)
		d.tapLive(CCMixerView)
		time.Sleep(time.Second)
	})

	out("remap", func(t *testing.T) {
		remapEnabled, remapOutClient, remapOutPort = true, 20, 1
		put := func(m MidiMapping) { remapMappings[srcKey(m.SrcType, m.SrcCh, m.SrcNum)] = m }
		put(MidiMapping{SrcType: "cc", SrcNum: 71, Relative: true, OutType: "cc", OutCh: 2, OutNum: 7, OutMax: 127})
		put(MidiMapping{SrcType: "cc", SrcNum: 85, OutType: "note", OutCh: 9, OutNum: 60, OutMin: 10, OutMax: 100})
		put(MidiMapping{SrcType: "note", SrcCh: 1, SrcNum: 36, OutType: "cc", OutNum: 64, OutMin: 127, OutMax: 0})
		for _, e := range [][4]int{{0, 71, 1, 0}, {0, 71, 5, 0}, {0, 71, 127, 0}, {0, 71, 100, 0}, {0, 85, 127, 0}, {0, 85, 0, 0}, {1, 36, 64, 1}, {1, 36, 0, 1}, {0, 1, 1, 0}} {
			kind := []string{"cc", "note"}[e[3]]
			rec.Line("remap", kind, e[0], e[1], e[2], applyRemap(kind, uint8(e[0]), uint8(e[1]), uint8(e[2])))
		}
		remapOutClient = 0
		rec.Line("no way out", applyRemap("cc", 0, 85, 127))
		remapRequireIntercept = true
		rec.Line("no intercept", applyRemap("cc", 0, 85, 127))
	})

	// Presses that light a button, and what the Shadow UI and Home send
	out("lights/buttons pressed while Live has none", func(t *testing.T) {
		midiFiltData[4] = 1
		ledConfigs[86] = LEDConfig{Mode: LEDModeMomentary, Color: 11}
		ledConfigs[102] = LEDConfig{Mode: LEDModeExclusive, Color: 122, Group: "g"}
		ledConfigs[103] = LEDConfig{Mode: LEDModeExclusive, Color: 122, Group: "g"}
		ledConfigs[87] = LEDConfig{Mode: LEDModeTrigger, Color: 9, AnimType: LEDAnimPulse, AnimSpeed: LEDAnimSpeed8th, AnimColor: 3}
		for _, v := range [][2]int{{85, 127}, {85, 0}, {85, 127}, {86, 127}, {86, 0}, {102, 127}, {103, 127}, {87, 127}, {71, 127}, {14, 127}, {85, 5}} {
			alsaseq.Walk(seq.Control(10, 0, uint32(v[0]), int32(v[1])), midiSeqHandler{})
			synctest.Wait()
		}
	})
	out("lights/device gone", func(t *testing.T) { // each is tried all the same
		seq.Fail["write"] = make([]seq.Errno, 1000)
		for i := range seq.Fail["write"] {
			seq.Fail["write"][i] = syscall.ENODEV
		}
		clearAllLEDs(CCSettings)
		clearLEDsBut(CCHelp, nil, false)
		ledConfigs[102] = LEDConfig{Mode: LEDModeExclusive, Group: "g", AnimType: LEDAnimPulse, AnimSpeed: LEDAnimSpeed8th}
		ledConfigs[103] = LEDConfig{Mode: LEDModeExclusive, Group: "g"}
		exclusiveLED(102, 122)
		exclusiveLED(103, 122)
		ledToggleState = map[uint8]uint8{85: 127}
		handleMidiLedStates(httptest.NewRecorder(), httptest.NewRequest("DELETE", "/", nil))
	})
	out("lights/FILTER and REFRESH held", func(t *testing.T) {
		bp := &BrowserPanel{}
		for _, v := range [][2]uint8{{CCScreenBot3, 127}, {CCScreenBot3, 0}, {CCScreenBot4, 0}, {CCScreenBot3, 1}} {
			bp.HandleCC(v[0], v[1])
		}
	})
	out("lights/Shadow UI ends", func(t *testing.T) { shadowUnregisterLEDs() })
	out("lights/Home sends only what changed", func(t *testing.T) {
		v := homeView{Entries: []homeEntry{{ID: "a", Label: "A", App: true, Running: true, Color: "red"}}}
		pads, ccs := homeLEDs(v)
		d := &deviceIO{pads: pads, ccs: ccs}
		d.homeShow(v)
		rec.Line("do", "star")
		v.Entries[0].Star = true
		d.homeShow(v)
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
		triggerLED(85, 127)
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
			shm.Ensure()
			ensureMidiFilt()
			ensureMidiPass()
			f(&deviceIO{})
			time.Sleep(3 * time.Second)
			recFile(t, midiFiltFile)
			recFile(t, midiPassFile())
			px, _, _ := shm.ReadFrame()
			rec.Line("frame", rec.Hash(px))
			rec.Line("mode", shm.Mode())
		})
	}
	surfaceFlow("take all, give back", func(d *deviceIO) { d.take(nil); rec.Line("do", "release"); d.release() })
	surfaceFlow("take, pads and some buttons stay with Live", func(d *deviceIO) { d.take([]int{CCPlay, CCRecord, 118, passPads}) })
	surfaceFlow("take, then the pads go to Live", func(d *deviceIO) {
		d.take(nil)
		rec.Line("do", "setPass")
		d.setPass([]int{passPads, CCNote, CCSession})
	})
	surfaceFlow("take it again", func(d *deviceIO) { d.take(nil); rec.Line("do", "take"); d.take([]int{85}) })
	surfaceFlow("requests of an old hack", func(d *deviceIO) {
		ask(handleMidiFilter, "POST", "/api/midi/filter", `{"enabled": true, "pass_cc": [85, 86, 88, -1]}`)
		ask(handleDisplayMode, "POST", "/api/display/mode", `{"mode": 2}`)
		ask(handleDisplayFrame, "POST", "/api/display/frame", strings.Repeat("ab", dispFrameB/2))
		ask(handleDisplayStatus, "GET", "/api/display/status", "")
		ask(handleDisplayMode, "POST", "/api/display/mode", `{"mode": 0}`)
		ask(handleMidiFilter, "POST", "/api/midi/filter", `{"enabled": false}`)
	})
	surfaceFlow("screen only", func(d *deviceIO) { d.take([]int{85}); rec.Line("do", "screenOnly"); d.screenOnly() })

	// The second client: it reads the lights of the Push app
	const output = "Client 128 : \"Push\" [User]\n  Port %d : \"Ableton Internal Output\" (RWe-)\n%s"
	list := func(port int, more string) string { return fmt.Sprintf(output, port, more) }
	lights := func(name string, opens int, f func(t *testing.T)) {
		flow("Device View/"+name, func(t *testing.T) {
			seq.Client = 130
			recPorts(t, "port 0", list(0, ""))
			d := &devViewState{appsAt: time.Now().Add(time.Hour)}
			end := recOpens(opens)
			go d.watchLights()
			synctest.Wait()
			f(t)
			rec.Line("Push's view", d.pushKnown, d.pushDevice)
			<-end
		})
	}
	gone := func() {
		rec.Line("do", "device gone")
		seq.Fail["read"] = []seq.Errno{syscall.ENODEV}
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
		time.Sleep(11 * time.Second)
		gone()
	})
	lights("Push restarts, same number", 2, func(t *testing.T) { time.Sleep(6 * time.Second); gone() })
	lights("EBUSY counts as subscribed", 2, func(t *testing.T) {
		seq.Fail["SUBSCRIBE_PORT"] = []seq.Errno{syscall.EBUSY}
		time.Sleep(6 * time.Second)
		gone()
	})
	lights("refused, starts over", 2, func(t *testing.T) {
		seq.Fail["SUBSCRIBE_PORT"] = []seq.Errno{syscall.EINVAL}
		time.Sleep(6 * time.Second)
	})
	lights("Push restarts, other port", 2, func(t *testing.T) { recPorts(t, "port 1", list(1, "")); time.Sleep(6 * time.Second) })
	lights("one miss, then back", 2, func(t *testing.T) {
		recPorts(t, "none", "")
		time.Sleep(6 * time.Second)
		recPorts(t, "subscribed", subscribed)
		time.Sleep(10 * time.Second)
		gone()
	})
	lights("two misses", 2, func(t *testing.T) {
		recPorts(t, "none", "")
		time.Sleep(21 * time.Second)
		recPorts(t, "port 0", list(0, ""))
	})
	flow("Device View/cannot start", func(t *testing.T) {
		recPorts(t, "port 0", list(0, ""))
		seq.Fail["open"] = []seq.Errno{syscall.ENOENT}
		seq.Fail["CREATE_PORT"] = []seq.Errno{syscall.ENOMEM}
		seq.Fail["SUBSCRIBE_PORT"] = []seq.Errno{syscall.EPERM}
		end := recOpens(4)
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
