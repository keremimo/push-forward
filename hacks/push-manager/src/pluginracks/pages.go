package pluginracks

// pages.go: hand-picked encoder pages for plugins where names do not say
// enough. Key: class ID. One line = one page of 8 on Push. A title the plugin
// does not have is skipped.

const vitalUID = "56535456697461766974616C00000000"

func vitalOsc(n string) []string {
	o := "Oscillator " + n + " "
	return []string{o + "Switch", o + "Level", o + "Wave Frame", o + "Transpose", o + "Tune", o + "Unison Voices", o + "Unison Detune", o + "Distortion Amount"}
}

var handPages = map[string][][]string{
	vitalUID: { // Envelope 1 is the amp envelope. Filters and effects start switched off.
		{"Filter 1 Switch", "Filter 1 Cutoff", "Filter 1 Resonance", "Filter 1 Drive", "Envelope 1 Attack", "Envelope 1 Decay", "Envelope 1 Sustain", "Envelope 1 Release"},
		vitalOsc("1"), vitalOsc("2"), vitalOsc("3"),
		{"Filter 2 Switch", "Filter 2 Cutoff", "Filter 2 Resonance", "Filter 2 Drive", "Envelope 2 Attack", "Envelope 2 Decay", "Envelope 2 Sustain", "Envelope 2 Release"},
		{"LFO 1 Frequency", "LFO 1 Tempo", "LFO 2 Frequency", "LFO 2 Tempo", "Sample Switch", "Sample Level", "Portamento Time", "Volume"},
		{"Distortion Switch", "Distortion Drive", "Chorus Switch", "Chorus Mix", "Delay Switch", "Delay Mix", "Reverb Switch", "Reverb Mix"},
		{"Delay Feedback", "Delay Tempo", "Reverb Size", "Reverb Decay Time", "Macro 1", "Macro 2", "Macro 3", "Macro 4"},
	},
}

// encoders: params for one class. Hand-picked pages first, else usable.
func encoders(cl Class) []Param {
	var out []Param
	for _, page := range handPages[cl.UID] {
		for _, title := range page {
			for _, p := range cl.Params {
				if p.Title == title && p.Flags&flagAuto != 0 {
					out = append(out, p)
					break
				}
			}
		}
	}
	if len(out) < minRoles {
		return usable(cl.Params)
	}
	return out
}
