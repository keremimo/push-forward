package pluginracks

// selectparams.go: which parameters land on the encoders.

import "regexp"

const (
	maxMapped = 16
	shortList = 32 // up to here the plugin's own order is good enough
	minRoles  = 8  // fewer roles found = names we do not know, use plugin order
)

// junk: empty slots ("M1: -", "FX A1 -"), placeholders, MIDI CC lists.
var junk = regexp.MustCompile(`(?i)^\s*$|[\s:]-\s*$|^(reserved|unused|dummy|empty|n/a)[\s_]*\d*$|\bmidi ?cc\b|^cc ?\d+`)

// role: one encoder's job. First pattern that hits wins; not = never these.
type role struct {
	want []*regexp.Regexp
	not  *regexp.Regexp
}

func newRole(not string, want ...string) role {
	r := role{}
	if not != "" {
		r.not = regexp.MustCompile(`(?i)` + not)
	}
	for _, w := range want {
		r.want = append(r.want, regexp.MustCompile(`(?i)`+w))
	}
	return r
}

const notAmpEnv = `shape|curve|slope|lfo|mod|filter|vcf|pitch|sync`

// roles, in encoder order. First 8 = Push's first page: filter, then amp envelope.
var roles = []role{
	newRole(`key|track|type|lfo|vel`, `(filter|vcf|flt).*(cutoff|freq)`, `cutoff`),
	newRole(`link|type|lfo`, `(filter|vcf|flt).*(reso|\bq\b)`, `\breso`),
	newRole(`type|attack|decay|sustain|release|vel|key`, `(filter|vcf|flt).*\b(f?eg|env\w*)\b`, `\benv\w* (amount|amt|depth)`),
	newRole(`type|mode`, `drive`, `distort|saturat`),
	newRole(notAmpEnv, `\b(amp|vca|volume)\b.*attack`, `attack`),
	newRole(notAmpEnv, `\b(amp|vca|volume)\b.*decay`, `decay`),
	newRole(notAmpEnv, `\b(amp|vca|volume)\b.*sustain`, `sustain`),
	newRole(notAmpEnv, `\b(amp|vca|volume)\b.*release`, `release`),
	newRole(`lfo|mod|env`, `\bosc\w* ?[1a]\b.*(shape|wave|table|pos)`, `(wave|shape)`),
	newRole(`voices|lfo`, `\bosc\w* ?[1a]\b.*detune`, `detune`),
	newRole(`lfo|mod|env|bend`, `\bosc\w* ?[2b]\b.*(pitch|semi|coarse|tune)`),
	newRole(`lfo|mod|env|sub`, `\bosc\w* ?[1a]\b.*(volume|level|gain)`),
	newRole(`lfo|mod|env|sub`, `\bosc\w* ?[2b]\b.*(volume|level|gain)`),
	newRole(`sync|type`, `\blfo ?[1a]?\b.*(rate|speed|freq)`),
	newRole(`mode|type`, `portamento|glide`),
	newRole(`lfo|mod|env|osc|noise|vel`, `(global|master|main|output).*(volume|level|gain)`, `^volume$`),
}

// selectable: automatable, not hidden, not read-only, not bypass, not program
// change. Junk names go too, unless nothing else is left.
func selectable(ps []Param) []Param {
	var all, named []Param
	for _, p := range ps {
		if p.Flags&flagAuto == 0 || p.Flags&(flagReadOnly|flagHidden|flagProgram|flagBypass) != 0 {
			continue
		}
		all = append(all, p)
		if !junk.MatchString(p.Title) {
			named = append(named, p)
		}
	}
	if len(named) == 0 {
		return all
	}
	return named
}

func byRole(ps []Param) []Param {
	var out []Param
	used := map[int]bool{}
	for _, r := range roles {
	search:
		for _, re := range r.want {
			for i, p := range ps {
				if used[i] || !re.MatchString(p.Title) || (r.not != nil && r.not.MatchString(p.Title)) {
					continue
				}
				used[i] = true
				out = append(out, p)
				break search
			}
		}
	}
	return out
}

// usable: at most 16 params for the encoders. A short list keeps the plugin's
// order. A long one (a synth with hundreds) is picked by role.
func usable(ps []Param) []Param {
	ps = selectable(ps)
	if len(ps) > shortList {
		if got := byRole(ps); len(got) >= minRoles {
			return got
		}
	}
	if len(ps) > maxMapped {
		ps = ps[:maxMapped]
	}
	return ps
}
