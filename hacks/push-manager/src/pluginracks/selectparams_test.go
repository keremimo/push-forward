package pluginracks

import (
	"fmt"
	"os"
	"reflect"
	"strconv"
	"strings"
	"testing"
)

func titles(ps []Param) []string {
	out := []string{}
	for _, p := range ps {
		out = append(out, p.Title)
	}
	return out
}

func named(names ...string) []Param {
	var ps []Param
	for i, n := range names {
		ps = append(ps, Param{ID: uint32(i), Title: n, Flags: flagAuto})
	}
	return ps
}

// Real names from Surge XT 1.3.4: empty macros and FX slots come first.
func TestUsableSurge(t *testing.T) {
	data, err := os.ReadFile("testdata/surge-params.tsv")
	if err != nil {
		t.Fatal(err)
	}
	var ps []Param
	for i, l := range strings.Split(strings.TrimSpace(string(data)), "\n") {
		f, name, _ := strings.Cut(l, "\t")
		n, _ := strconv.Atoi(f)
		ps = append(ps, Param{ID: uint32(i), Title: name, Flags: int32(n)})
	}
	want := []string{
		"A Filter 1 Cutoff", "A Filter 1 Resonance", "A Filter 1 FEG Mod Amount", "A Waveshaper Drive",
		"A Amp EG Attack", "A Amp EG Decay", "A Amp EG Sustain", "A Amp EG Release",
		"A Osc 1 Shape", "A Osc 1 Unison Detune", "A Osc 2 Pitch", "A Osc 1 Volume",
		"A Osc 2 Volume", "A LFO 1 Rate", "A Portamento", "Global Volume",
	}
	if got := titles(usable(ps)); !reflect.DeepEqual(got, want) {
		t.Fatalf("got  %q\nwant %q", got, want)
	}
}

func TestUsableShortListKeepsOrder(t *testing.T) {
	got := titles(usable(named("Mix", "Delay_Ms", "Feedback", "M1: -", "FX A1 -", "Reserved1", "Unused", "MIDI CC 1", "Cutoff")))
	if want := []string{"Mix", "Delay_Ms", "Feedback", "Cutoff"}; !reflect.DeepEqual(got, want) {
		t.Fatalf("%q", got)
	}
}

// All names junk: better those than nothing.
func TestUsableOnlyJunk(t *testing.T) {
	if got := usable(named("Slot -", "Slot -")); len(got) != 2 {
		t.Fatalf("%v", got)
	}
}

// Many parameters with names we do not know: plugin order.
func TestUsableUnknownNames(t *testing.T) {
	var n []string
	for i := 0; i < 60; i++ {
		n = append(n, fmt.Sprintf("Knob %d", i))
	}
	got := titles(usable(named(n...)))
	if len(got) != 16 || got[0] != "Knob 0" || got[15] != "Knob 15" {
		t.Fatalf("%q", got)
	}
}
