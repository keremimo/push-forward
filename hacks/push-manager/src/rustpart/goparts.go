package rustpart

import (
	"errors"
	"io"
	"io/fs"
	"os"
	"slices"
	"strings"
	"syscall"
)

// goParts reads the file go-parts: slices that the user wants from Go. One name
// a line, or "all", in small or capital letters. # starts a comment. It is the
// emergency switch: written in any editor, it must work.
func goParts(path string, logf func(string, ...any)) map[string]bool {
	chosen := map[string]bool{}
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NONBLOCK, 0) // a pipe would stop our start
	if errors.Is(err, fs.ErrNotExist) {
		return chosen
	}
	var text []byte
	if err == nil {
		defer f.Close()
		var st os.FileInfo
		if st, err = f.Stat(); err == nil && !st.Mode().IsRegular() {
			err = errors.New("it is no plain file")
		}
		if err == nil {
			text, err = io.ReadAll(io.LimitReader(f, 64<<10))
		}
	}
	if err != nil {
		logf("parts: go-parts not read: %v", err)
		return chosen
	}
	for line := range strings.Lines(strings.TrimPrefix(string(text), "\ufeff")) {
		name, _, _ := strings.Cut(line, "#")
		switch name = strings.ToLower(strings.TrimSpace(name)); {
		case name == "":
		case name == "all":
			for _, s := range known {
				chosen[s] = true
			}
		case slices.Contains(known, name):
			chosen[name] = true
		default:
			logf("parts: go-parts: %.40q is not known (%s, all)", name, strings.Join(known, ", "))
		}
	}
	return chosen
}
