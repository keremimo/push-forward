package pluginracks

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/federico-pepe/ableton-push-hack/core/livedevice"
)

// What Rust must give too: racks and parameter files byte for byte, choice of
// encoders, names. RECORD=1 writes it. Without: Go still gives it.
const recorded = "../../daemon/src/racks/testdata/recorded.json"

type (
	knob struct {
		ID   uint32
		List bool
	}
	recordRack struct {
		UID, Name string
		Effect    bool
		Knobs     []knob
		Size      int
		SHA256    string
	}
	recordConfig struct {
		UID, Name string
		Effect    bool
		Params    []Param
		Text      string
	}
	// Params: flags, tab, title. Number in the list = ID. Want: titles
	recordEncoders struct {
		UID    string
		Params []string
		Want   []string
	}
	recordName struct{ In, Safe, ASCII, Vendor, Path string }
	recordList struct {
		Files, Folders []string
		Text           string
	}
	recordAll struct {
		Racks    []recordRack
		Configs  []recordConfig
		Encoders []recordEncoders
		Names    []recordName
		List     recordList
		State    string
		Cache    string
	}
)

func someKnobs(n int) []knob {
	ks := []knob{}
	for i := range n {
		ks = append(ks, knob{uint32(i) * 33554431, i%3 == 1})
	}
	return ks
}

func racksToRecord(t *testing.T) (out []recordRack) {
	const uid = "56535456697461766974616C00000000"
	for _, r := range []recordRack{
		{UID: uid, Name: "Vital"},
		{UID: uid, Name: "Vital", Effect: true},
		{UID: "ABCDEF019182736455463728190A0B0C", Name: "One", Knobs: someKnobs(1)},
		{UID: "abcdef019182736455463728190a0b0c", Name: "One", Effect: true, Knobs: someKnobs(1)},
		{UID: uid, Name: "Many", Knobs: someKnobs(128)},
		{UID: uid, Name: "Many", Effect: true, Knobs: someKnobs(128)},
		{UID: "FFFFFFFF80000000000000007FFFFFFF", Name: `A & B "quoted" <tag> 'x'`, Knobs: someKnobs(8)},
		{UID: "FFFFFFFF80000000000000007FFFFFFF", Name: `A & B "quoted" <tag> &amp;`, Effect: true},
		{UID: strings.Repeat("0", 32), Name: "", Knobs: someKnobs(64)},
		{UID: strings.Repeat("9", 32), Name: "@F0@ @NAME@ $1", Effect: true, Knobs: someKnobs(33)},
	} {
		in := livedevice.Rack{UID: r.UID, Name: r.Name, Effect: r.Effect}
		for _, k := range r.Knobs {
			in.Params = append(in.Params, livedevice.RackParam{ID: k.ID, Enum: k.List})
		}
		xml, err := livedevice.RenderRack(in)
		if err != nil {
			t.Fatal(err)
		}
		sum := sha256.Sum256([]byte(xml))
		r.Size, r.SHA256 = len(xml), hex.EncodeToString(sum[:])
		out = append(out, r)
	}
	return out
}

func configsToRecord(t *testing.T) (out []recordConfig) {
	titles := []string{"Mix", `Size "L" & <R>`, "Größe", "a\u2028b\tc\\", "x\x01\x7f\b\f"}
	for i, name := range []string{"My Verb", "a/b;c,d?e", "$&+=:@ -_.~!*'()", "Hall & <Größe> 100%", `Q"\`} {
		c := recordConfig{UID: "565354734D617376616C68616C6C6173", Name: name, Effect: i%2 == 0}
		for n := range 1 + 3*i {
			c.Params = append(c.Params, Param{ID: uint32(n) * 1431655765, Title: titles[n%len(titles)]})
		}
		kind := map[bool]string{true: "effect", false: "instrument"}[c.Effect]
		data, err := renderConfig(c.UID, kind, c.Name, c.Params)
		if err != nil {
			t.Fatal(err)
		}
		c.Text = string(data)
		out = append(out, c)
	}
	return out
}

func encodersToRecord(t *testing.T) (out []recordEncoders) {
	add := func(uid string, ps []Param) {
		r := recordEncoders{UID: uid, Want: titles(encoders(Class{UID: uid, Params: ps}))}
		for _, p := range ps {
			r.Params = append(r.Params, fmt.Sprintf("%d\t%s", p.Flags, p.Title))
		}
		out = append(out, r)
	}
	surge, vital := fromTSV(t, "testdata/surge-params.tsv"), fromTSV(t, "testdata/vital-params.tsv")
	add("", surge)
	add(vitalUID, vital)
	add("", vital)           // by role
	add(vitalUID, vital[:9]) // too few by hand
	flags := named("Mix", "Bypass", "Hidden", "Meter", "Fixed", "Prog", "Preset")
	for i, f := range []int32{1, 1 | flagBypass, 1 | flagHidden, 1 | flagReadOnly, 0, 1 | flagProgram, 1} {
		flags[i].Flags = f
	}
	add("", flags)
	add("", named("Mix", "Patch Volume", "PATCH number", "Program"))
	add("", named("Slot -", "", "MIDI CC 7", "cc 12", "unused_3", "N/A", "a:-"))
	// Two that fit one encoder: which one wins
	add("", named("Unison Spread", "Osc 1 Fine", "Osc 1 Detune", "Saturation", "Drive", "Attack", "Amp Attack", "Decay", "VCA Decay",
		"Cutoff", "Filter Freq", "Resonance", "VCF Q", "Env Depth", "Filter Env", "Width", "Osc 2 Unison", "Osc 2 Detune", "Volume", "Master Gain",
		"Ring", "Ring Level", "Sustain", "Volume Sustain", "Release", "Amp Release", "K1", "K2", "K3", "K4", "K5", "K6", "K7", "K8"))
	// Names as synths have them, in many mixes
	var all []string
	for _, a := range []string{"Osc 1", "Osc2", "OSC B", "Oscillator A", "Osc 3", "LFO 1", "LFO2", "B LFO", "Filter", "VCF 2",
		"Flt 1", "Amp Env", "Filter EG", "Master", "Noise", "Ring", "Sub Osc", "FM", "Mono", "Hi-Pass", "Glide", "Größe"} {
		for _, b := range []string{"Cutoff", "Reso", "Q", "Attack", "Decay", "Sustain", "Release", "Level", "Type", "Rate", "Depth", "Detune",
			"Fine", "Octave", "Semi", "Wave", "PW", "Sync", "Key Track", "Env Amount", "Color", "Pan", "Width", "Volume", "Mix", "-", "Drive"} {
			all = append(all, a+" "+b)
		}
	}
	for k := range 6 {
		var some []string
		for i := range all {
			if n := (i*37 + k*11) % len(all); n%7 == k {
				some = append(some, all[n])
			}
		}
		add("", named(some...))
	}
	return out
}

func namesToRecord() (out []recordName) {
	for _, s := range []string{"Vital", "", ".", "..", "...", " ", " a ", "a/b", "../..", `a\b`, "Größe", "日本", "a\nb", "a\tb", "x.y (2)-_", "/",
		"Valhalla DSP, LLC", "Acme Inc.", "Acme Inc", "Foo GmbH", "Foo, Ltd.", "Foo,  Ltd.", "Foo LLC LLC", "LLC", " LLC", ", LLC", "FooLLC", "Foo Inc..",
		"Surge Synth Team", "u-he", "😀 x", "a\x7fb"} {
		out = append(out, recordName{s, safeName(s), asciiOnly(s), liveVendor(s), configPath(s, "P "+s)})
	}
	return out
}

func toRecord(t *testing.T) recordAll {
	all := recordAll{Racks: racksToRecord(t), Configs: configsToRecord(t), Encoders: encodersToRecord(t), Names: namesToRecord()}
	all.List.Files = []string{"Acme/A.adg", "Acme/A (2).adg", "Größe/<&>.adg", "Acme Two/A.adg"}
	all.List.Folders = []string{"Acme", "Größe", "Acme Two", "Acme/Deep"}
	m := manifest{files: map[string]bool{}, dirs: map[string]bool{}}
	for _, f := range all.List.Files {
		m.files[f] = true
	}
	for _, d := range all.List.Folders {
		m.dirs[d] = true
	}
	dir := t.TempDir()
	if err := saveManifest(dir, m, [2]int{-1, -1}); err != nil {
		t.Fatal(err)
	}
	text, err := os.ReadFile(filepath.Join(dir, Manifest))
	if err != nil {
		t.Fatal(err)
	}
	all.List.Text = string(text)

	e := newEnv(t)
	e.withConfigs()
	for i, n := range []string{"Größe & <1>", "B"} {
		e.add([]string{uidA, uidB}[i], n, "Acme", "effect", Param{ID: 7, Title: "Mix <&>", Flags: 1, List: true})
		e.run.plugins[i].Vendor = "Acme"
	}
	if r := Sync(e.cfg); r.Written != 4 {
		t.Fatalf("%+v", r)
	}
	text, _ = os.ReadFile(e.cfg.ConfigState)
	all.State = string(text)
	known := map[string]cacheEntry{
		"/v/B.vst3": {MTime: 1766530000123456789, Info: e.run.infos[e.run.plugins[1].Path]},
		"/v/A.vst3": {MTime: -1, Info: Info{Classes: []Class{{UID: uidA}}}},
		"/v/0.vst3": {},
	}
	text, _ = json.Marshal(known)
	all.Cache = string(text)
	return all
}

func TestRecorded(t *testing.T) {
	var now bytes.Buffer
	enc := json.NewEncoder(&now)
	enc.SetIndent("", " ")
	if err := enc.Encode(toRecord(t)); err != nil {
		t.Fatal(err)
	}
	if os.Getenv("RECORD") != "" {
		if err := os.WriteFile(recorded, now.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	was, err := os.ReadFile(recorded)
	if err != nil {
		t.Skip("no source of the Rust part here")
	}
	if !slices.Equal(was, now.Bytes()) {
		t.Error("Go gives something else than recorded for Rust. RECORD=1 writes it again")
	}
}
