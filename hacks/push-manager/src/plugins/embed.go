package plugins

import (
	_ "embed"

	"push-manager/pluginracks"
)

//go:embed helper/formats.py
var formatsPy []byte

//go:embed helper/unpack.py
var unpackPy []byte

//go:embed helper/plugin_job.py
var pluginJobPy []byte

const jobScript = "plugin_job.py"

func scripts() map[string][]byte {
	return map[string][]byte{
		"formats.py":     formatsPy,
		"unpack.py":      unpackPy,
		jobScript:        pluginJobPy,
		"plugin_info.py": pluginracks.HelperScript(),
	}
}
