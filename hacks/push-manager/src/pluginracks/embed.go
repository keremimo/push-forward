package pluginracks

import _ "embed"

//go:embed plugin_info.py
var helperPy []byte

// HelperScript: plugin_info.py, for package plugins.
func HelperScript() []byte { return helperPy }
