// record: what livedevice and harmony do, as text for the tests of the Rust crates. One JSON array in each
// line. Run in core/: go run ./cmd/record
package main

import (
	"bytes"
	"compress/gzip"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"hash/fnv"
	"io"
	"io/fs"
	"math/rand/v2"
	"os"
	"path/filepath"
	"time"

	"github.com/federico-pepe/ableton-push-hack/core/harmony"
	"github.com/federico-pepe/ableton-push-hack/core/livedevice"
)

func must(err error) {
	if err != nil {
		panic(err)
	}
}

type file struct{ bytes.Buffer }

func (f *file) line(all ...any) {
	e := json.NewEncoder(f)
	e.SetEscapeHTML(false)
	must(e.Encode(all))
}

func hash(b []byte) string {
	h := fnv.New64a()
	h.Write(b)
	return fmt.Sprintf("%016x", h.Sum64())
}

func main() {
	var d, h file
	devices(&d)
	tunes(&h)
	must(os.WriteFile("../crates/push-device/tests/rec/devices.txt", d.Bytes(), 0o644))
	must(os.WriteFile("../crates/push-app/src/rec/harmony.txt", h.Bytes(), 0o644))
}

// ---- livedevice

func params(n int, types ...string) []livedevice.Param {
	out := []livedevice.Param{}
	for i := range n {
		p := livedevice.Param{Name: fmt.Sprintf("P %d", i), Type: types[i%len(types)], Max: 1, Default: float64(i%5) / 4}
		if p.Type == "enum" {
			p.Options, p.Max = []string{"SINE", "A&B <x>", "\"q\""}, 2
		}
		if p.Type == "int" {
			p.Min, p.Max = -24, 24
		}
		out = append(out, p)
	}
	return out
}

func devices(f *file) {
	for _, u := range [][3]string{{"schwung-vst3", "instrument", "braids"}, {"push-hack-ldexample", "instrument", "sine"},
		{"push-hack-ldexample", "effect", "gain"}, {"push-hack-ldexample", "midi", "octave"}, {"", "", ""}, {"a:b", "midifx", "\u00e9"}} {
		f.line("uid", u[0], u[1], u[2], livedevice.ClassUID(u[0], u[1], u[2]))
	}
	all := []*livedevice.Class{
		{Name: "Plain", Kind: "instrument", Params: params(3, "float"), Banks: [][]int{{0, 1}, {2}}},
		{Name: "No banks", Kind: "effect", Params: params(11, "float", "int", "enum")},
		{Name: "None & <all> \"q\" / x", Kind: "effect", Folder: "My/Folder", Params: params(0, "float")},
		{Name: "Odd banks", Kind: "midi", Category: "Instrument|Tools", Ref: "odd", Params: params(13, "enum", "float"),
			Banks: [][]int{{0, 1, 2}, {3, 4, 5, 6, 7, 8, 9, 10, 11}, {0, 3}, {-1, 99, 12}}},
		{Name: "Many", Kind: "instrument", Folder: "Deep", Params: params(200, "float", "enum"), Banks: [][]int{{199, 0}, {5}}},
		{Name: "Full pages", Kind: "instrument", Params: params(24, "int"), Banks: [][]int{{0, 1, 2, 3, 4, 5, 6, 7}, {8, 9, 10, 11, 12, 13, 14, 15}, {16}}},
		{Name: "Only MIDI", Kind: "midifx", Params: params(1, "float")},
		{Name: "\u00dcber.synth (2)-x", Kind: "instrument", Params: []livedevice.Param{{Name: "Cut", Key: "cut", Role: "main", Type: "float", Min: 20, Max: 20000, Unit: "Hz", Format: "%.1f", Default: 0.123}}, Banks: [][]int{{0}}},
	}
	for _, c := range all {
		c.UID = livedevice.ClassUID("rec", c.Kind, c.Name)
		f.line("class", c)
		livedevice.PadBanks(c)
		must(c.Check())
		f.line("padded", c)
		xml, err := livedevice.RenderPreset(c)
		must(err)
		f.line("rack", hash([]byte(xml)))
	}
	f.line("folders", livedevice.PresetFolders("/p", "The Vendor", all))
	dir, err := os.MkdirTemp("", "")
	must(err)
	defer os.RemoveAll(dir)
	n, err := livedevice.WritePresets(dir+"/p", "The Vendor", all)
	must(err)
	f.line("written", n)
	so := dir + "/livedevice.so"
	must(os.WriteFile(so, []byte("ELF"), 0o755))
	path, cfg, _, err := livedevice.InstallBundle(dir+"/vst3", "My Hack", so, livedevice.BundleConfig{Vendor: "Me & You", Socket: "/s", Presets: []string{"/p/a"}})
	must(err)
	_, err = livedevice.WriteClasses(cfg.Classes, path, all)
	must(err)
	must(filepath.WalkDir(dir, func(p string, e fs.DirEntry, err error) error {
		must(err)
		if e.IsDir() || p == so {
			return nil
		}
		data, err := os.ReadFile(p)
		must(err)
		st, _ := e.Info()
		name, _ := filepath.Rel(dir, p)
		if filepath.Ext(p) == ".adg" {
			z, err := gzip.NewReader(bytes.NewReader(data))
			must(err)
			xml, err := io.ReadAll(z)
			must(err)
			f.line("file", name, st.Mode().Perm(), hash(xml))
			return nil
		}
		f.line("file", name, st.Mode().Perm(), string(bytes.ReplaceAll(data, []byte(dir), []byte("DIR"))))
		return nil
	}))
}

// ---- harmony

func tunes(f *file) {
	rng := rand.New(rand.NewPCG(1, 2))
	pick := func() int {
		if rng.IntN(5) == 0 {
			return harmony.None
		}
		return rng.IntN(12)
	}
	some := func() harmony.Harmony {
		h := harmony.Harmony{Key: pick(), Scale: rng.IntN(1 << 12), Root: pick(), Chord: rng.IntN(1 << 12), Bass: pick(), Playing: rng.IntN(2) == 0, Armed: rng.IntN(2) == 0}
		if rng.IntN(3) == 0 {
			h.Scale = []int{harmony.ScaleMajor, harmony.ScaleMinor, 0}[rng.IntN(3)]
		}
		return h
	}
	line := func(h harmony.Harmony) []any {
		return []any{h.Key, h.Scale, h.Root, h.Chord, h.Bass, h.Playing, h.Armed}
	}
	var names, found []string
	var thirds, fifths, sevenths, modes []int
	or := func(i int, ok bool) int {
		if !ok {
			return -1
		}
		return i
	}
	for m := range 1 << 12 {
		names = append(names, harmony.Name(0, m, -1))
		var notes []int
		for i := range 12 {
			if m>>i&1 == 1 {
				notes = append(notes, 48+i)
			}
		}
		c, _ := harmony.Detect(notes)
		found = append(found, c.Name)
		thirds = append(thirds, or(harmony.Third(m)))
		fifths = append(fifths, or(harmony.Fifth(m)))
		sevenths = append(sevenths, or(harmony.Seventh(m)))
		modes = append(modes, harmony.ChordScale(harmony.Harmony{Key: harmony.None, Root: 0, Chord: m}))
	}
	f.line("names", names)       // of root C and each mask, no bass
	f.line("detected", found)    // C3 and up, each mask
	f.line("thirds", thirds)     // of each mask, -1: none
	f.line("fifths", fifths)     // the same
	f.line("sevenths", sevenths) // the same
	f.line("modes", modes)       // ChordScale of each mask on C without a key
	for range 300 {
		h, d := some(), rng.IntN(harmony.MaxDelta+1)
		f.line("message", line(h), d, hex.EncodeToString(harmony.Encode(h, d)))
		f.line("scale", line(h), harmony.ChordScale(h))
	}
	f.line("message", line(harmony.Harmony{}), harmony.MaxDelta+5, hex.EncodeToString(harmony.Encode(harmony.Harmony{}, harmony.MaxDelta+5)))
	for _, t := range []int{harmony.TypeAlive, harmony.TypeBye} {
		f.line("short", t, hex.EncodeToString(harmony.EncodeType(t)))
	}
	for range 400 { // what another one sends: cut, longer, a byte changed
		b := harmony.Encode(some(), rng.IntN(harmony.MaxDelta+1))
		switch rng.IntN(4) {
		case 0:
			b = b[:rng.IntN(len(b))]
		case 1:
			b = append(b[:5+rng.IntN(len(b)-5)], 0xF7)
		case 2:
			b = append(b[:len(b)-1], byte(rng.IntN(128)), 0xF7)
		default:
			b[rng.IntN(len(b))] = byte(rng.IntN(256))
		}
		m, ok := harmony.Decode(b)
		if !ok {
			f.line("read", hex.EncodeToString(b), nil)
			continue
		}
		f.line("read", hex.EncodeToString(b), []any{m.Type, line(m.Harmony), m.Delta})
	}
	for range 300 {
		var notes []int
		for range 1 + rng.IntN(7) {
			notes = append(notes, 24+rng.IntN(80))
		}
		c, _ := harmony.Detect(notes)
		f.line("chord", notes, c.Root, c.Mask, c.Bass, c.Name, harmony.Name(c.Root, c.Mask, c.Bass))
	}
	for range 100 { // chords of one key, some with a wrong one
		var k harmony.KeyFinder
		key, steps := rng.IntN(12), []int{0, 2, 4, 5, 7, 9}
		var in [][]int
		for range 1 + rng.IntN(9) {
			root := (key + steps[rng.IntN(6)]) % 12
			mask := []int{0x91, 0x89, 0x491, 0x489}[rng.IntN(4)]
			bass := pick()
			in = append(in, []int{root, mask, bass})
			k.Add(root, mask, bass)
		}
		a, s, sure, ok := k.Key()
		f.line("key", in, a, s, fmt.Sprintf("%.9f", sure), ok)
	}
	for range 40 { // someone plays: [ms, note, on], and what Due says each 10 ms: [ms, name]
		var g harmony.Grouper
		var in, out [][]any
		held := map[int]bool{}
		start := time.Unix(0, 0)
		for ms := 0; ms < 600; ms += 10 {
			for rng.IntN(3) == 0 {
				n := 48 + rng.IntN(14)
				if held[n] {
					g.NoteOff(n)
					delete(held, n)
				} else {
					g.NoteOn(n, start.Add(time.Duration(ms)*time.Millisecond))
					held[n] = true
				}
				in = append(in, []any{ms, n, held[n]})
			}
			if c, ok := g.Due(start.Add(time.Duration(ms) * time.Millisecond)); ok {
				out = append(out, []any{ms, c.Name})
			}
		}
		f.line("played", in, out)
	}
}
