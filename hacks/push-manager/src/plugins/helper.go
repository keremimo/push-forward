package plugins

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"time"

	"push-manager/pluginracks"
)

const (
	helperDir   = "/data/push-hack/plugins/helper"
	presetsTime = 5 * time.Minute
)

// Helper runs one plugin_job.py command. Returns its JSON line. Fake in tests.
type Helper interface {
	Run(timeout time.Duration, args ...string) ([]byte, error)
}

// ExecHelper runs the embedded scripts as user ableton. Device only.
type ExecHelper struct {
	Dir string // default helperDir
	run func(timeout time.Duration, argv []string) ([]byte, error)
}

var scriptsMu sync.Mutex

// install writes scripts that differ. Gives path of plugin_job.py.
func (h ExecHelper) install() (string, error) {
	scriptsMu.Lock()
	defer scriptsMu.Unlock()
	dir := h.Dir
	if dir == "" {
		dir = helperDir
	}
	for name, data := range scripts() {
		p := filepath.Join(dir, name)
		if cur, err := os.ReadFile(p); err == nil && bytes.Equal(cur, data) {
			continue
		}
		if err := writeSynced(p, data); err != nil {
			return "", err
		}
	}
	return filepath.Join(dir, jobScript), nil
}

func (h ExecHelper) Run(timeout time.Duration, args ...string) ([]byte, error) {
	script, err := h.install()
	if err != nil {
		return nil, err
	}
	run := h.run
	if run == nil {
		run = pluginracks.RunAs
	}
	// -I: no user site-packages, no PYTHON* env
	out, err := run(timeout, append([]string{"python3", "-I", script}, args...))
	if err != nil {
		var said struct{ Error string }
		if json.Unmarshal(out, &said) == nil && said.Error != "" {
			return nil, errors.New(said.Error)
		}
		return nil, err
	}
	return out, nil
}

func (s *Store) ask(into any, args ...string) error {
	out, err := s.Helper.Run(presetsTime, args...)
	if err != nil {
		return err
	}
	if err := json.Unmarshal(out, into); err != nil {
		return fmt.Errorf("bad helper output: %v", err)
	}
	return nil
}

var (
	hexDigest  = regexp.MustCompile(`^[0-9a-f]{64}$`)
	hexClassID = regexp.MustCompile(`^[0-9A-F]{32}$`)
)

type badFile struct{ File, Why string }

// Converted: presets of one class, ready for AddPack.
type Converted struct {
	Dir              string // "" when Files is 0
	Files, Same, Bad int

	shares  []string          // paths of Same files, ours or not
	digests map[string]string // file in Dir -> digest
}

// Convert turns presets under src into .vstpreset files under out, by class
// ID. Skips what the User Library has. A file that cannot be read has no
// class: it counts for the only class, else under key "" (never a class).
func (s *Store) Convert(src, glob, out string) (map[string]*Converted, error) {
	have, err := s.digests()
	if err != nil {
		return nil, err
	}
	res, _, err := s.convert(src, glob, out, have)
	return res, err
}

// digests of all presets in the User Library -> path. Slow: reads all of it.
func (s *Store) digests() (map[string]string, error) {
	// a half pack in the User Library must not count as presets the user has
	s.mu.Lock()
	_, err := s.loadFinished()
	s.mu.Unlock()
	if err != nil {
		return nil, err
	}
	var got struct{ Digests map[string]string }
	if err := s.ask(&got, "digests", s.Library); err != nil {
		return nil, err
	}
	if got.Digests == nil {
		got.Digests = map[string]string{}
	}
	return got.Digests, nil
}

// convert: have is what digests gave.
func (s *Store) convert(src, glob, out string, have map[string]string) (map[string]*Converted, []badFile, error) {
	known, err := writeKnown(filepath.Dir(out), have)
	if err != nil {
		return nil, nil, err
	}
	defer os.Remove(known)
	args := []string{"convert", src, out}
	if glob != "" {
		args = append(args, "--glob="+glob)
	}
	var got struct {
		Made []struct {
			File    string
			ClassID string `json:"class_id"`
			Digest  string
		}
		SameIDs map[string]int      `json:"same_ids"`
		Known   map[string][]string // class -> digests in have
		Bad     []badFile
	}
	if err := s.ask(&got, append(args, "--known="+known)...); err != nil {
		return nil, nil, err
	}
	res := map[string]*Converted{}
	of := func(id string) *Converted {
		if res[id] == nil {
			res[id] = &Converted{}
		}
		return res[id]
	}
	for _, m := range got.Made {
		dir := filepath.Join(out, m.ClassID)
		if !hexClassID.MatchString(m.ClassID) || filepath.Dir(m.File) != dir {
			return nil, nil, fmt.Errorf("bad helper output: file %q, class %q", m.File, m.ClassID)
		}
		c := of(m.ClassID)
		c.Dir = dir
		c.Files++
		if m.Digest != "" {
			if c.digests == nil {
				c.digests = map[string]string{}
			}
			c.digests[filepath.Base(m.File)] = m.Digest
		}
	}
	for id, n := range got.SameIDs {
		if !hexClassID.MatchString(id) {
			return nil, nil, fmt.Errorf("bad helper output: class %q", id)
		}
		c := of(id)
		c.Same = n
		for _, d := range got.Known[id] {
			if path := have[d]; path != "" {
				c.shares = append(c.shares, path)
			}
		}
	}
	if n := len(got.Bad); n > 0 {
		only := ""
		if len(res) == 1 {
			for only = range res {
			}
		}
		of(only).Bad = n
	}
	return res, got.Bad, nil
}

// writeKnown: digests, one per line, in a new file user ableton can read.
func writeKnown(dir string, digests map[string]string) (string, error) {
	var b strings.Builder
	for d := range digests {
		if hexDigest.MatchString(d) {
			b.WriteString(d + "\n")
		}
	}
	f, err := os.CreateTemp(dir, "known-*.txt")
	if err != nil {
		return "", err
	}
	_, err = f.WriteString(b.String())
	if err = errors.Join(err, f.Chmod(0o644), f.Close()); err != nil {
		os.Remove(f.Name())
		return "", err
	}
	return f.Name(), nil
}

// Try loads c's files in the plugin. Bad ones are deleted and counted.
func (s *Store) Try(bundle, classID string, c *Converted) error {
	if c.Files == 0 {
		return nil
	}
	var got struct{ Bad []badFile }
	if err := s.ask(&got, "try", bundle, classID, c.Dir); err != nil {
		return err
	}
	if len(got.Bad) == 0 {
		return nil
	}
	dir, err := s.openJob(c.Dir)
	if err != nil {
		return err
	}
	defer dir.Close()
	for _, b := range got.Bad {
		if err := dir.Remove(b.File); err != nil {
			return err
		}
		c.Files--
		c.Bad++
	}
	if c.Files == 0 {
		c.Dir = ""
	}
	return nil
}
