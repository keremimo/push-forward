package plugins

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// What the Rust part must do the same: bytes of state.json, hashes, names.
// PUSH_TEST_RECORD=1 writes them, else they are compared.
const recordDir = "../../daemon/src/plugins/testdata"

func recordedBytes(t *testing.T, name string, data []byte) {
	t.Helper()
	file := filepath.Join(recordDir, name)
	if os.Getenv("PUSH_TEST_RECORD") != "" {
		if err := os.WriteFile(file, data, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	if was, err := os.ReadFile(file); err != nil || !bytes.Equal(was, data) {
		t.Errorf("%s differs: %v", name, err)
	}
}

func recordJSON(t *testing.T, name string, what any) {
	t.Helper()
	data, err := json.MarshalIndent(what, "", " ")
	if err != nil {
		t.Fatal(err)
	}
	recordedBytes(t, name, append(data, '\n'))
}

func TestRecordStates(t *testing.T) {
	const in, wait = "/data/.vst3/", "/data/push-hack/plugins/staged/"
	const presets = "/data/Music/Ableton/User Library/Plugin Presets/"
	h := func(s string) string { return hashOf([]byte(s)) }
	vital1 := func(phase string) Plugin {
		return Plugin{ID: "vital", Name: "Vital", Version: "1.5.5", Phase: phase,
			Bundles: map[string]string{in + "Vital.vst3": h("one"), in + "Vital FX.vst3": h("fx")},
			Classes: map[string]string{vital: "Vital.vst3", surge: "Vital FX.vst3"}}
	}
	only := func(p Plugin, change func(*Plugin)) State { change(&p); return State{Plugins: []Plugin{p}} }
	pack := func(name, source string, files ...string) Pack {
		p := Pack{Plugin: "Vital", ClassID: vital, Name: name, Source: source, Files: map[string]string{}}
		for _, f := range files {
			p.Files[presets+"Vital/"+name+"/"+f] = h(f)
		}
		return p
	}
	same, shares, gone := pack("Factory", "recipe"), pack("Mine", "user", "B.vstpreset", "A.vstpreset"), pack("Old", "recipe", "x.vstpreset")
	same.Same, same.Bad = 50, 2
	shares.Same, shares.Shares = 2, []string{presets + "Vital/Factory/One.vstpreset", presets + "Vital/Factory/Two.vstpreset"}
	gone.Removing = true
	odd := pack("a \"b\" \\ <c> & d\u2028\u2029\t\x01\x7f", "user", "Bass - \"Ö\".vstpreset")

	for name, st := range map[string]State{
		"empty":    {},
		"restart":  only(vital1("restart"), func(*Plugin) {}),
		"ready":    only(vital1("ready"), func(*Plugin) {}),
		"removing": only(vital1("removing"), func(p *Plugin) { p.Was = "restart" }),
		"staged": only(vital1("staged"), func(p *Plugin) {
			p.Version = "2"
			p.Bundles[wait+"Vital.vst3"] = h("two")
			p.Drop = []string{in + "Vital FX.vst3"}
		}),
		"dropped": only(vital1("ready"), func(p *Plugin) { p.Drop = []string{in + "Vital FX.vst3"} }),
		"pending": {Plugins: []Plugin{vital1("ready")}, Packs: []Pack{shares}, Pending: &Pending{"Vital", "Mine", "Mine.push-hack-new"}},
		"shares":  {Packs: []Pack{same, shares}},
		"sets":    only(vital1("ready"), func(p *Plugin) { p.RemovedPacks = []string{"Factory", "muted.io (2)"} }),
		"leaving": {Packs: []Pack{gone, shares}},
		"quotes":  {Packs: []Pack{odd}},
		"umlauts": {Plugins: []Plugin{{ID: "user--rnek", Name: "Örnek Süß 音", Phase: "ready", Bundles: map[string]string{in + "Örnek Süß 音.vst3": h("ö")}, Classes: map[string]string{}}}},
	} {
		s := &Store{Dir: t.TempDir()}
		if err := s.save(st); err != nil {
			t.Fatal(err)
		}
		data, err := os.ReadFile(s.stateFile())
		if err != nil {
			t.Fatal(err)
		}
		recordedBytes(t, "state-"+name+".json", data)
	}
}

func TestRecordHashes(t *testing.T) {
	type file struct {
		Path string `json:"path"`
		Data string `json:"data"`
		Mode int    `json:"mode"`
	}
	type tree struct {
		Name    string   `json:"name"`
		Folders []string `json:"folders"`
		Files   []file   `json:"files"`
		Hash    string   `json:"hash"`
	}
	const so = "Contents/x86_64-linux/a.so"
	trees := []tree{
		{Name: "one file", Files: []file{{so, "one", 0o755}}},
		{Name: "empty file", Files: []file{{so, "", 0o644}}},
		// by bytes: "a.c" < "a/b", "B" < "a", and umlauts last
		{Name: "order", Files: []file{{"a/b", "1", 0o644}, {"a.c", "2", 0o644}, {"B", "3", 0o644}, {"é", "4", 0o644}, {"z", "5", 0o644}}},
		{Name: "spaces", Files: []file{{" a b /c  d", "x", 0o644}, {"line\nbreak", "y", 0o644}}},
		{Name: "umlauts", Files: []file{{"Süß/Örnek 音.txt", "ö", 0o644}}},
		{Name: "empty folder", Folders: []string{"nothing/in/it"}, Files: []file{{so, "one", 0o755}}},
		{Name: "other modes", Files: []file{{so, "one", 0o600}}},
		{Name: "nothing"},
	}
	for i := range trees {
		tr := &trees[i]
		dir := t.TempDir()
		for _, f := range tr.Folders {
			if err := os.MkdirAll(filepath.Join(dir, f), 0o755); err != nil {
				t.Fatal(err)
			}
		}
		for _, f := range tr.Files {
			path := filepath.Join(dir, f.Path)
			if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(path, []byte(f.Data), os.FileMode(f.Mode)); err != nil {
				t.Fatal(err)
			}
		}
		var err error
		if tr.Hash, err = hashTree(dir); err != nil {
			t.Fatal(err)
		}
	}
	if trees[0].Hash != trees[5].Hash || trees[0].Hash != trees[6].Hash {
		t.Error("folders and modes count")
	}
	recordJSON(t, "hashes.json", trees)
}

func TestRecordNames(t *testing.T) {
	type clean struct {
		In  []byte `json:"in"` // not always UTF-8
		Out string `json:"out"`
	}
	type free struct {
		Base  string   `json:"base"`
		Taken []string `json:"taken"`
		Out   string   `json:"out"`
	}
	var got struct {
		Clean []clean `json:"clean"`
		Free  []free  `json:"free"`
	}
	for _, in := range []string{
		"Factory", "../../etc", "a/b\\c", "...hidden", "", "..", ".", "/", " ", "\u00a0x\u3000",
		".push-hack-new", "Pack.push-hack-new", "Pack.PUSH-hack-NEW.push-hack-new ", "a\x00b\nc\x7f\u0085d",
		" . x ", "\xff", "a\xff\xfe\xfdb", "\xc3", "ö\xc3\xc3ö\xe2\x82", "\xed\xa0\x80x", "Bäss 1.5", "音 \u2028 色", "\u200bx", "x.\u00a0",
		strings.Repeat("ö", 200), strings.Repeat("a", 199) + "ö", strings.Repeat("a", 186) + ".push-hack-newer",
		strings.Repeat("a", 186) + ".push-hack-new", strings.Repeat(". ", 300) + "x", strings.Repeat("a", 198) + " b c",
	} {
		out := cleanName(in)
		got.Clean = append(got.Clean, clean{[]byte(in), out})
	}
	many := []string{"P"}
	for n := 2; n < 12; n++ {
		many = append(many, "P ("+string(rune('0'+n))+")")
	}
	long := strings.Repeat("ö", 100)
	for _, f := range []free{
		{Base: "P"}, {Base: "P", Taken: []string{"p"}}, {Base: "P", Taken: []string{"P"}}, {Base: "P", Taken: []string{"P", "P (2)", "P (4)"}},
		{Base: "P (2)", Taken: []string{"P (2)"}}, {Base: "P", Taken: many[:9]}, {Base: long, Taken: []string{long}},
		{Base: strings.Repeat("a", 195) + " bcd", Taken: []string{strings.Repeat("a", 195) + " bcd"}}, {Base: "Ö ä", Taken: []string{"Ö ä"}},
		{Base: strings.Repeat("a", 200), Taken: []string{strings.Repeat("a", 200), strings.Repeat("a", 196) + " (2)"}},
	} {
		f.Out = freeName(f.Base, func(n string) bool { return slices.Contains(f.Taken, n) })
		got.Free = append(got.Free, f)
	}
	if n := len(got.Clean) + len(got.Free); n != 40 {
		t.Errorf("%d names", n)
	}
	recordJSON(t, "names.json", got)
}
