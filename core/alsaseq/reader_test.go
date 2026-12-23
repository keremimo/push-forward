package alsaseq

import (
	"bytes"
	"slices"
	"testing"
)

type recordingHandler struct {
	fixed  []uint8
	varlen []uint8
}

func (h *recordingHandler) Fixed(evType uint8, src Addr, data []byte) {
	h.fixed = append(h.fixed, evType)
}

func (h *recordingHandler) VarLen(evType uint8, src Addr, payload []byte) {
	h.varlen = append(h.varlen, evType)
}

func fixedEvent(evType uint8) []byte {
	ev := make([]byte, EventSize)
	ev[EventOffType] = evType
	return ev
}

// sysExEvent: SysEx as kernel gives it on read. Payload filled with zeros up
// to multiple of 28. ext.len = payload only, no filling.
func sysExEvent(payload []byte) []byte {
	filled := (len(payload) + EventSize - 1) / EventSize * EventSize
	ev := make([]byte, EventSize+filled)
	ev[EventOffType] = EvSysEx
	ev[EventOffFlags] = FlagVarLen
	n := uint32(len(payload))
	ev[EventOffData] = byte(n)
	ev[EventOffData+1] = byte(n >> 8)
	ev[EventOffData+2] = byte(n >> 16)
	ev[EventOffData+3] = byte(n >> 24)
	copy(ev[EventSize:], payload)
	return ev
}

// TestWalkFixedVarlenFixed is automation's regression test: a SysEx event
// in the middle of the stream must not desync the fixed-event decode that
// follows it. automation's own event walker had no varlen branch and would
// misinterpret the SysEx payload bytes as fixed-length event headers,
// corrupting every event after it until a lucky buffer-boundary realignment.
func TestWalkFixedVarlenFixed(t *testing.T) {
	var buf []byte
	buf = append(buf, fixedEvent(EvController)...)
	buf = append(buf, fixedEvent(EvController)...)
	buf = append(buf, sysExEvent([]byte{0xF0, 0x00, 0x21, 0x1D, 0xF7})...)
	buf = append(buf, fixedEvent(EvNoteOn)...)

	h := &recordingHandler{}
	Walk(buf, h)

	wantFixed := []uint8{EvController, EvController, EvNoteOn}
	if len(h.fixed) != len(wantFixed) {
		t.Fatalf("fixed events = %v, want %v (SysEx desynced the decode)", h.fixed, wantFixed)
	}
	for i, ev := range wantFixed {
		if h.fixed[i] != ev {
			t.Errorf("fixed[%d] = %d, want %d", i, h.fixed[i], ev)
		}
	}
	if len(h.varlen) != 1 || h.varlen[0] != EvSysEx {
		t.Fatalf("varlen events = %v, want [EvSysEx]", h.varlen)
	}
}

func sysExPayload(n int) []byte {
	p := bytes.Repeat([]byte{0x11}, n)
	p[0], p[n-1] = 0xF0, 0xF7
	return p
}

// Buttons right behind SysEx in one read must arrive. Kernel does not
// write the filling, old bytes of last read stay there: try zeros and junk.
func TestWalkEventsBehindSysEx(t *testing.T) {
	for _, n := range []int{10, 28, 29} {
		for _, fill := range []byte{0, 0xFF} {
			payload := sysExPayload(n)
			buf := sysExEvent(payload)
			for i := EventSize + n; i < len(buf); i++ {
				buf[i] = fill
			}
			for _, cc := range []byte{49, 85} {
				ev := fixedEvent(EvController)
				ev[EventOffData+4] = cc
				buf = append(buf, ev...)
			}

			var ccs []byte
			var got [][]byte
			Walk(buf, &funcHandler{
				fixed: func(evType uint8, src Addr, data []byte) {
					if evType != EvController {
						t.Errorf("SysEx %d, filling %#x: made-up event type %d", n, fill, evType)
					}
					ccs = append(ccs, data[4])
				},
				varlen: func(evType uint8, src Addr, p []byte) { got = append(got, p) },
			})
			if !slices.Equal(ccs, []byte{49, 85}) {
				t.Errorf("SysEx %d, filling %#x: controllers = %v, want [49 85]", n, fill, ccs)
			}
			if len(got) != 1 || !bytes.Equal(got[0], payload) {
				t.Errorf("SysEx %d, filling %#x: payloads = %x, want only %x", n, fill, got, payload)
			}
		}
	}
}

// Kernel always fills. If filling is missing at buffer end: still delivered.
func TestWalkLastSysExWithoutFilling(t *testing.T) {
	payload := sysExPayload(10)
	buf := append(fixedEvent(EvController), sysExEvent(payload)[:EventSize+len(payload)]...)

	var got [][]byte
	Walk(buf, &funcHandler{varlen: func(evType uint8, src Addr, p []byte) { got = append(got, p) }})
	if len(got) != 1 || !bytes.Equal(got[0], payload) {
		t.Errorf("payloads = %x, want only %x", got, payload)
	}
}

func TestWalkSrcAddrPassedThrough(t *testing.T) {
	ev := fixedEvent(EvNoteOn)
	ev[EventOffSrcClient] = 16
	ev[EventOffSrcPort] = 0

	var gotSrc Addr
	h := &funcHandler{
		fixed: func(evType uint8, src Addr, data []byte) { gotSrc = src },
	}
	Walk(ev, h)
	if gotSrc != (Addr{Client: 16, Port: 0}) {
		t.Errorf("src = %+v, want {16 0}", gotSrc)
	}
}

func TestWalkIncompleteVarLenDropped(t *testing.T) {
	full := sysExEvent([]byte{0xF0, 0xF7})
	truncated := full[:EventSize+1] // missing last payload byte

	h := &recordingHandler{}
	Walk(truncated, h)
	if len(h.varlen) != 0 {
		t.Errorf("incomplete trailing varlen event should be dropped, got %v", h.varlen)
	}
}

type funcHandler struct {
	fixed  func(evType uint8, src Addr, data []byte)
	varlen func(evType uint8, src Addr, payload []byte)
}

func (h *funcHandler) Fixed(evType uint8, src Addr, data []byte) {
	if h.fixed != nil {
		h.fixed(evType, src, data)
	}
}
func (h *funcHandler) VarLen(evType uint8, src Addr, payload []byte) {
	if h.varlen != nil {
		h.varlen(evType, src, payload)
	}
}
