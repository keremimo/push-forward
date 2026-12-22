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

// fromTSV: flags, tab, title. One parameter per line.
func fromTSV(t *testing.T, file string) []Param {
	data, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	var ps []Param
	for i, l := range strings.Split(strings.TrimSpace(string(data)), "\n") {
		f, name, _ := strings.Cut(l, "\t")
		n, _ := strconv.Atoi(f)
		ps = append(ps, Param{ID: uint32(i), Title: name, Flags: int32(n)})
	}
	return ps
}

// Every hand-picked title exists in Vital 1.5.5, and none is there twice.
func TestVitalPages(t *testing.T) {
	got := titles(encoders(Class{UID: vitalUID, Params: fromTSV(t, "testdata/vital-params.tsv")}))
	var want []string
	seen := map[string]bool{}
	for _, page := range handPages[vitalUID] {
		if len(page) != 8 {
			t.Errorf("page of %d: %q", len(page), page)
		}
		for _, n := range page {
			if seen[n] {
				t.Errorf("twice: %s", n)
			}
			seen[n] = true
			want = append(want, n)
		}
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got  %q\nwant %q", got, want)
	}
}

// Real names from Surge XT 1.3.4: empty macros and FX slots come first.
func TestUsableSurge(t *testing.T) {
	ps := fromTSV(t, "testdata/surge-params.tsv")
	want := []string{ // one line = one page on Push
		"A Filter 1 Cutoff", "A Filter 1 Resonance", "A Filter 1 FEG Mod Amount", "A Waveshaper Drive", "A Amp EG Attack", "A Amp EG Decay", "A Amp EG Sustain", "A Amp EG Release",
		"A Osc 1 Type", "A Osc 1 Octave", "A Osc 1 Pitch", "A Osc 1 Shape", "A Osc 1 Width 1", "A Osc 1 Width 2", "A Osc 1 Sync", "A Osc 1 Unison Detune",
		"A Osc 2 Type", "A Osc 2 Octave", "A Osc 2 Pitch", "A Osc 2 Shape", "A Osc 2 Width 1", "A Osc 2 Width 2", "A Osc 2 Sync", "A Osc 2 Unison Detune",
		"A Osc 3 Type", "A Osc 3 Octave", "A Osc 3 Pitch", "A Osc 3 Shape", "A Osc 3 Width 1", "A Osc 3 Width 2", "A Osc 3 Sync", "A Osc 3 Unison Detune",
		"A Osc 1 Volume", "A Osc 2 Volume", "A Osc 3 Volume", "A Noise Volume", "A Noise Color", "A Ring Modulation 1x2 Volume", "A Pan", "A Width",
		"A Filter EG Attack", "A Filter EG Decay", "A Filter EG Sustain", "A Filter EG Release", "A Filter 1 Type", "A Filter 1 Keytrack", "A Filter 2 Cutoff", "A Filter 2 Resonance",
		"A LFO 1 Type", "A LFO 1 Rate", "A LFO 1 Amplitude", "A LFO 1 Phase", "A LFO 2 Type", "A LFO 2 Rate", "A LFO 2 Amplitude", "A LFO 2 Phase",
		"A Portamento", "A Play Mode", "A FM Depth", "A Highpass", "A Feedback", "A Osc Drift", "A Filter Balance", "Global Volume",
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
	if len(got) != 32 || got[0] != "Knob 0" || got[31] != "Knob 31" {
		t.Fatalf("%q", got)
	}
}

// The parameter that changes the preset goes first, once.
func TestUsablePresetFirst(t *testing.T) {
	byFlag := named("Mix", "Size", "Prog")
	byFlag[2].Flags |= flagProgram
	if got := titles(usable(byFlag)); !reflect.DeepEqual(got, []string{"Prog", "Mix", "Size"}) {
		t.Fatalf("%q", got)
	}
	if got := titles(usable(named("Mix", "Preset", "Size"))); !reflect.DeepEqual(got, []string{"Preset", "Mix", "Size"}) {
		t.Fatalf("%q", got)
	}
	if got := titles(usable(named("Mix", "Patch Volume"))); got[0] != "Mix" {
		t.Fatalf("%q", got)
	}
}
