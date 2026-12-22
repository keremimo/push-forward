package pluginracks

// selectparams.go: which parameters land on the encoders.

import "regexp"

const (
	shortList = 32 // up to here the plugin's own order is good enough; also the cap for it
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

const envWord = `\b(f?eg|env\w*)\b`

func osc(n string) []role {
	o := `\bosc\w* ?` + n + `\b.*`
	not := `lfo|mod|env|bend`
	return []role{
		newRole(not, o+`(type|algo)`),
		newRole(not, o+`octave`),
		newRole(not, o+`(pitch|semi|coarse|tune\b)`),
		newRole(not, o+`(shape|wave|table|pos)`),
		newRole(not, o+`(width|pulse|pw)`),
		newRole(not, o+`(sub|width)`),
		newRole(not, o+`sync`),
		newRole(not+`|voices`, o+`detune`, o+`(fine|unison)`),
	}
}

func lfo(n string) []role {
	l := `^(?:a |b )?lfo ?` + n + `\b.*`
	return []role{
		newRole(``, l+`(type|shape|wave)`),
		newRole(`sync|type`, l+`(rate|speed|freq)`),
		newRole(``, l+`(ampl|amount|depth|level)`),
		newRole(``, l+`(deform|phase|delay)`),
	}
}

func join(pages ...[]role) []role {
	var out []role
	for _, p := range pages {
		out = append(out, p...)
	}
	return out
}

// roles, in encoder order, one page of 8 after the other. A role the plugin
// does not have is skipped, so later pages move up.
var roles = join(
	[]role{ // filter, amp envelope
		newRole(`key|track|type|lfo|vel`, `(filter|vcf|flt).*(cutoff|freq)`, `cutoff`),
		newRole(`link|type|lfo`, `(filter|vcf|flt).*(reso|\bq\b)`, `\breso`),
		newRole(`type|attack|decay|sustain|release|vel|key`, `(filter|vcf|flt).*`+envWord, `\benv\w* (amount|amt|depth)`),
		newRole(`type|mode`, `drive`, `distort|saturat`),
		newRole(notAmpEnv, `\b(amp|vca|volume)\b.*attack`, `attack`),
		newRole(notAmpEnv, `\b(amp|vca|volume)\b.*decay`, `decay`),
		newRole(notAmpEnv, `\b(amp|vca|volume)\b.*sustain`, `sustain`),
		newRole(notAmpEnv, `\b(amp|vca|volume)\b.*release`, `release`),
	},
	osc(`[1a]`), osc(`[2b]`), osc(`[3c]`),
	[]role{ // mixer
		newRole(`lfo|mod|env|sub`, `\bosc\w* ?[1a]\b.*(volume|level|gain)`),
		newRole(`lfo|mod|env|sub`, `\bosc\w* ?[2b]\b.*(volume|level|gain)`),
		newRole(`lfo|mod|env|sub`, `\bosc\w* ?[3c]\b.*(volume|level|gain)`),
		newRole(`lfo|mod|env`, `noise.*(volume|level|gain)`),
		newRole(`lfo|mod|env`, `noise.*(colou?r|tone|type)`),
		newRole(`mute|solo|route`, `\bring\b.*(volume|level|gain)`, `\bring\b`),
		newRole(`lfo|mod|env|osc|key`, `\bpan(ning)?\b`),
		newRole(`lfo|mod|env|osc`, `\bwidth\b`, `stereo|spread`),
	},
	[]role{ // filter envelope, second filter
		newRole(`shape|curve|slope|lfo|mod`, `(filter|vcf|flt).*attack`),
		newRole(`shape|curve|slope|lfo|mod`, `(filter|vcf|flt).*decay`),
		newRole(`shape|curve|slope|lfo|mod`, `(filter|vcf|flt).*sustain`),
		newRole(`shape|curve|slope|lfo|mod`, `(filter|vcf|flt).*release`),
		newRole(`lfo|sub|env`, `(filter|vcf|flt)( ?1)? (type|mode)`),
		newRole(`lfo|osc`, `(filter|vcf|flt).*(key ?track|keyf|key follow)`),
		newRole(`key|track|type|lfo|vel`, `(filter|vcf|flt) ?2.*(cutoff|freq)`),
		newRole(`link|type|lfo`, `(filter|vcf|flt) ?2.*(reso|\bq\b)`),
	},
	lfo(`[1a]?`), lfo(`[2b]`),
	[]role{ // the rest of the voice, output
		newRole(`mode|type`, `portamento|glide`),
		newRole(`lfo`, `play ?mode|voice ?mode|\bmono\b`),
		newRole(`lfo|env|osc|filter`, `\bfm (depth|amount|amt)`),
		newRole(``, `high ?pass|\bhpf?\b|low ?cut`),
		newRole(`filter|osc|lfo`, `^(?:a |b )?feedback`),
		newRole(``, `osc drift|^(?:a |b )?(drift|analog)`),
		newRole(``, `filter (balance|mix)`),
		newRole(`lfo|mod|env|osc|noise|vel`, `(global|master|main|output).*(volume|level|gain)`, `^volume$`),
	},
)

// presetName: a parameter that changes the preset, by name.
var presetName = regexp.MustCompile(`(?i)^(preset|program|patch)( (select|number|no\.?|change))?$`)

// presetParam: the parameter that changes the preset. Most plugins have none.
func presetParam(ps []Param) (Param, bool) {
	for _, byFlag := range []bool{true, false} {
		for _, p := range ps {
			if p.Flags&flagAuto == 0 || p.Flags&(flagReadOnly|flagHidden|flagBypass) != 0 {
				continue
			}
			if (byFlag && p.Flags&flagProgram != 0) || (!byFlag && presetName.MatchString(p.Title)) {
				return p, true
			}
		}
	}
	return Param{}, false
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

// usable: params for the encoders. The preset parameter is first when there is
// one. A short list keeps the plugin's order. A long one (a synth with
// hundreds) is picked by role.
func usable(all []Param) []Param {
	ps := selectable(all)
	out := ps
	if len(ps) > shortList {
		out = byRole(ps)
		if len(out) < minRoles {
			out = ps[:shortList]
		}
	}
	pre, ok := presetParam(all)
	if !ok {
		return out
	}
	first := []Param{pre}
	for _, p := range out {
		if p.ID != pre.ID {
			first = append(first, p)
		}
	}
	return first
}
