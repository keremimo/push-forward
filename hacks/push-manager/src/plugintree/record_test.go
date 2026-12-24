package plugintree

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

// What Rust must write and say too. RECORD=1 writes it. Without: Go still gives it.
const recorded = "../../daemon/src/folders/recorded.json"

type (
	// In: a file, then maybe one plugin more. Text: the file after it
	recordFile struct {
		In     string
		Path   []string
		Plugin string
		Text   string
	}
	recordBad struct{ In, Error string }
)

func toRecord(t *testing.T) (files []recordFile, bad []recordBad) {
	p := filepath.Join(t.TempDir(), "f.json")
	for _, r := range []recordFile{
		{In: ""}, // no file
		{In: `{"folders":[]}`},
		{In: `{"folders":[{"name":"Fx","plugins":[],"folders":[]},{"name":"Fx"}]}`},
		{In: `{"more":1,"folders":[{"folders":[{"name":"Hall","plugins":["Big","Größe"]}],"name":"Reverb","plugins":["A","A"]},{"name":"Top"}]}`},
		{In: `{"folders":[{"name":"A & <B> \"c\" \\ ~","plugins":["x <&> y","a\u2028b\u2029\t\u0001\u007f\b\f","日本 😀","\/"]}]}`},
		{In: `{"folders":[{"name":"A","folders":[{"name":"B"}]}]}`, Path: []string{"A", "B", "C"}, Plugin: "P & Q"},
	} {
		_ = os.Remove(p)
		if r.In != "" {
			if err := os.WriteFile(p, []byte(r.In), 0o644); err != nil {
				t.Fatal(err)
			}
		}
		c, err := Load(p)
		if err == nil && r.Plugin != "" {
			err = c.Add(r.Path, r.Plugin)
		}
		if err == nil {
			err = Save(p, c)
		}
		if err != nil {
			t.Fatalf("%s: %v", r.In, err)
		}
		text, _ := os.ReadFile(p)
		r.Text = string(text)
		files = append(files, r)
	}
	for _, name := range []string{"", " a", "a ", "a/b", "café", "日本 😀", "a\"\\/b", "\a\b\f\n\r\t\v\x00\x1f\x7f", "\u2028", "0123456789012345678901234567890123456789x"} {
		c := Config{Folders: []Folder{{Name: name}}}
		bad = append(bad, recordBad{name, c.Validate().Error()})
	}
	return files, bad
}

func TestRecorded(t *testing.T) {
	files, bad := toRecord(t)
	var now bytes.Buffer
	enc := json.NewEncoder(&now)
	enc.SetIndent("", " ")
	if err := enc.Encode(map[string]any{"files": files, "bad": bad}); err != nil {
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
	if !bytes.Equal(was, now.Bytes()) {
		t.Error("Go gives something else than recorded for Rust. RECORD=1 writes it again")
	}
}
