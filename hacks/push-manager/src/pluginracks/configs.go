package pluginracks

// configs.go: Live's own default parameter list per plugin (Default.appc).
// Live reads it each time the plugin loads, so Push shows the parameters
// with no rack around the plugin. One file per plugin, fixed path, so no
// "(2)" names: user file there = user wins.

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"strings"
)

const (
	configDir   = "Plug-In Configurations/VST3s"
	configFile  = "Default.appc"
	slotsPerRow = 4
)

// Same pattern as in the Live binary: folder name drops the company suffix.
var companySuffix = regexp.MustCompile(`^(.*?)(?:,? +(GmbH|Ltd\.|Inc\.?|LLC))?$`)

func liveVendor(v string) string {
	if m := companySuffix.FindStringSubmatch(v); m != nil {
		return m[1]
	}
	return v
}

// configPath: where Live looks, relative to Defaults. "" when a name cannot
// be a folder.
func configPath(vendor, name string) string {
	v := liveVendor(vendor)
	for _, s := range []string{v, name} {
		if s == "" || strings.Trim(s, ".") == "" || strings.ContainsAny(s, "/\\\x00") {
			return ""
		}
	}
	return path.Join(configDir, v, name, configFile)
}

type appcParam struct {
	Name string `json:"name"`
	ID   uint32 `json:"id"`
	X    int    `json:"x-slot"`
	Y    int    `json:"y-slot"`
}

type appcGroup struct {
	Name       string      `json:"name"`
	Parameters []appcParam `json:"parameters"`
}

type appcMPE struct {
	Zone  int `json:"zone-type"`
	First int `json:"first-note-channel"`
	Last  int `json:"last-note-channel"`
}

type appcDoc struct {
	ID       string      `json:"id"`
	Version  string      `json:"version"`
	DeviceID string      `json:"device-id"`
	MPE      bool        `json:"mpe-enabled"`
	MPESet   appcMPE     `json:"mpe-settings"`
	Groups   []appcGroup `json:"groups"`
}

func renderConfig(uid, kind, name string, ps []Param) ([]byte, error) {
	if len(uid) != 32 {
		return nil, fmt.Errorf("bad plugin id %q", uid)
	}
	u := strings.ToLower(uid)
	typ := "instr"
	if kind == "effect" {
		typ = "audiofx"
	}
	g := appcGroup{Name: "Default", Parameters: []appcParam{}}
	for i, p := range ps {
		g.Parameters = append(g.Parameters, appcParam{p.Title, p.ID, i / slotsPerRow, i % slotsPerRow})
	}
	return json.MarshalIndent(appcDoc{
		ID: "application/vnd.ableton.plugin-configuration", Version: "1.0",
		DeviceID: fmt.Sprintf("device:vst3:%s:%s-%s-%s-%s-%s?n=%s", typ,
			u[:8], u[8:12], u[12:16], u[16:20], u[20:], url.PathEscape(name)),
		MPESet: appcMPE{0, 1, 15}, Groups: []appcGroup{g},
	}, "", "    ")
}

// wantConfig: one file. data nil = plugin not readable now, keep what is there.
type wantConfig struct {
	rel, name string
	data      []byte
}

// configState: what this package made. Files: path -> SHA-256 of our bytes,
// so a file the user put over ours is seen as the user's.
type configState struct {
	Files map[string]string `json:"files"`
	Dirs  map[string]bool   `json:"dirs"`
}

func loadConfigState(file string) (configState, error) {
	s := configState{}
	data, err := os.ReadFile(file)
	if err == nil {
		err = json.Unmarshal(data, &s)
	} else if errors.Is(err, os.ErrNotExist) {
		err = nil
	}
	if s.Files == nil {
		s.Files = map[string]string{}
	}
	if s.Dirs == nil {
		s.Dirs = map[string]bool{}
	}
	for f := range s.Files {
		if !insideConfigDir(f) {
			delete(s.Files, f)
		}
	}
	for d := range s.Dirs {
		if d != path.Dir(configDir) && d != configDir && !insideConfigDir(d) {
			delete(s.Dirs, d)
		}
	}
	return s, err
}

func insideConfigDir(p string) bool {
	return path.Clean(p) == p && strings.HasPrefix(p, configDir+"/")
}

func hashOf(b []byte) string { h := sha256.Sum256(b); return hex.EncodeToString(h[:]) }

// syncConfigs makes the parameter files match wants. No wants = remove all.
func syncConfigs(cfg Config, wants []wantConfig, res *Result) {
	if cfg.ConfigRoot == "" {
		return
	}
	st, err := loadConfigState(cfg.ConfigState)
	if err != nil {
		res.fail("%s: %v", cfg.ConfigState, err)
		return
	}
	root, owner := cfg.ConfigRoot, ownerOf(cfg.ConfigRoot)
	keep := map[string]bool{}
	for _, w := range wants {
		if w.rel == "" || keep[w.rel] {
			continue
		}
		keep[w.rel] = true
		if w.data == nil {
			continue
		}
		full := filepath.Join(root, w.rel)
		if err := parentsPlain(root, w.rel); err != nil {
			res.fail("%s: %v", w.name, err)
			continue
		}
		if fi, err := os.Lstat(full); err == nil {
			cur, err := os.ReadFile(full)
			if !fi.Mode().IsRegular() || err != nil {
				continue
			}
			if bytes.Equal(cur, w.data) {
				st.Files[w.rel] = hashOf(cur)
				continue
			}
			if st.Files[w.rel] != hashOf(cur) {
				delete(st.Files, w.rel) // user's file
				continue
			}
		}
		if err := mkdirSafe(root, path.Dir(w.rel), owner, st.Dirs); err != nil {
			res.fail("%s: %v", w.name, err)
			continue
		}
		if err := writeAtomic(full, w.data, 0o644); err != nil {
			res.fail("%s: %v", w.name, err)
			continue
		}
		chown(full, owner)
		st.Files[w.rel] = hashOf(w.data)
		res.Written++
	}
	for f, h := range st.Files {
		if keep[f] {
			continue
		}
		if err := parentsPlain(root, f); err != nil {
			res.fail("%s: %v", f, err)
			continue
		}
		if cur, err := os.ReadFile(filepath.Join(root, f)); err == nil && hashOf(cur) == h {
			ok, err := removeFile(root, f)
			if err != nil {
				res.fail("%s: %v", f, err)
				continue
			}
			if ok {
				res.Removed++
			}
		}
		delete(st.Files, f)
	}
	pruneDirs(root, st.Dirs, res)
	if len(st.Files) == 0 && len(st.Dirs) == 0 {
		_ = os.Remove(cfg.ConfigState)
		return
	}
	data, _ := json.MarshalIndent(st, "", "  ")
	if err := writeAtomic(cfg.ConfigState, data, 0o644); err != nil {
		res.fail("%s: %v", cfg.ConfigState, err)
	}
}
