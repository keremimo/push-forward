package rustpart

import (
	"errors"
	"io"
	"io/fs"
	"os"
	"slices"
	"strings"
)

// goParts reads the file go-parts: slices that the user wants from Go. One name
// a line, or "all". # starts a comment.
func goParts(path string, logf func(string, ...any)) map[string]bool {
	chosen := map[string]bool{}
	f, err := os.Open(path)
	if errors.Is(err, fs.ErrNotExist) {
		return chosen
	}
	var text []byte
	if err == nil {
		defer f.Close()
		text, err = io.ReadAll(io.LimitReader(f, 64<<10))
	}
	if err != nil {
		logf("parts: go-parts not read: %v", err)
		return chosen
	}
	for line := range strings.Lines(string(text)) {
		name, _, _ := strings.Cut(line, "#")
		switch name = strings.TrimSpace(name); {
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
