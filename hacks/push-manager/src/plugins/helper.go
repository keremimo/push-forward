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
}

// Convert turns presets under src into .vstpreset files under out, by class
// ID. Skips what the User Library has. A file that cannot be read has no
// class: it counts for the only class, else under key "" (never a class).
func (s *Store) Convert(src, glob, out string) (map[string]*Converted, error) {
	res, _, err := s.convert(src, glob, out)
	return res, err
}

func (s *Store) convert(src, glob, out string) (map[string]*Converted, []badFile, error) {
	// a half pack in the User Library must not count as presets the user has
	s.mu.Lock()
	_, err := s.loadFinished()
	s.mu.Unlock()
	if err != nil {
		return nil, nil, err
	}
	var have struct{ Digests map[string]string }
	if err := s.ask(&have, "digests", s.Library); err != nil {
		return nil, nil, err
	}
	known, err := writeKnown(filepath.Dir(out), have.Digests)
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
		}
		SameIDs map[string]int `json:"same_ids"`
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
	}
	for id, n := range got.SameIDs {
		if !hexClassID.MatchString(id) {
			return nil, nil, fmt.Errorf("bad helper output: class %q", id)
		}
		of(id).Same = n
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
