package plugins

import (
	"errors"
	"path/filepath"
	"slices"
)

// Windows plugins are only in the Rust part (daemon/src/plugins/windows.rs). While it does not run, we
// leave theirs as they are: none comes in, none goes out, but one that the user removes goes.

// windowsMark: in Contents/ of a bundle that the Rust part made around a Windows plugin.
const windowsMark = "push-hack-windows"

// ErrWindows: for the user.
var ErrWindows = errors.New("Windows plugins do not work, because a part of Push Manager does not run. Restart the Push.")

// IsWindows: the recipe of a Windows plugin.
func (r Recipe) IsWindows() bool { return r.Package.System == "windows" }

func (s *Store) isWindows(p Plugin) bool {
	for path := range p.Bundles {
		for _, dir := range []string{s.VST3Dir, s.staged()} {
			if exists(filepath.Join(dir, filepath.Base(path), "Contents", windowsMark)) {
				return true
			}
		}
	}
	return false
}

// staysOut: a Windows plugin that is not in now.
func (s *Store) staysOut(p Plugin) bool { return p.Phase == phaseStaged && s.isWindows(p) }

// Moving: st without the plugins that a restart does not touch.
func (s *Store) Moving(st State) State {
	st.Plugins = slices.DeleteFunc(slices.Clone(st.Plugins), s.staysOut)
	return st
}
