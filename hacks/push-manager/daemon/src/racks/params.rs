//! Which parameters come first.

use crate::helpers::{Class, Param};
use regex_lite::Regex;

const AUTO: i32 = 1;
const READ_ONLY: i32 = 2;
const HIDDEN: i32 = 16;
const PROGRAM: i32 = 1 << 15;
const BYPASS: i32 = 1 << 16;

/// Up to here the plugin's own order is good enough. Also the most of it.
const SHORT: usize = 32;
/// Fewer found: names that we do not know, so the plugin's order.
const FEW: usize = 8;

/// Empty slots ("M1: -", "FX A1 -"), placeholders, lists of MIDI CC.
const JUNK: &str =
    r"^\s*$|[\s:]-\s*$|^(reserved|unused|dummy|empty|n/a)[\s_]*\d*$|\bmidi ?cc\b|^cc ?\d+";
/// Changes the preset, by its name.
const PRESET: &str = r"^(preset|program|patch)( (select|number|no\.?|change))?$";

/// One encoder's job: never these, then what we want, best first.
type Role<'a> = (&'a str, &'a [&'a str]);

const NOT_AMP: &str = "shape|curve|slope|lfo|mod|filter|vcf|pitch|sync";
const NOT_SHAPE: &str = "shape|curve|slope|lfo|mod";
const NOT_CUTOFF: &str = "key|track|type|lfo|vel";

/// Filter, amp envelope. One list is one page on Push.
const FIRST: [Role; 8] = [
    (NOT_CUTOFF, &["(filter|vcf|flt).*(cutoff|freq)", "cutoff"]),
    (
        "link|type|lfo",
        &[r"(filter|vcf|flt).*(reso|\bq\b)", r"\breso"],
    ),
    (
        "type|attack|decay|sustain|release|vel|key",
        &[
            r"(filter|vcf|flt).*\b(f?eg|env\w*)\b",
            r"\benv\w* (amount|amt|depth)",
        ],
    ),
    ("type|mode", &["drive", "distort|saturat"]),
    (NOT_AMP, &[r"\b(amp|vca|volume)\b.*attack", "attack"]),
    (NOT_AMP, &[r"\b(amp|vca|volume)\b.*decay", "decay"]),
    (NOT_AMP, &[r"\b(amp|vca|volume)\b.*sustain", "sustain"]),
    (NOT_AMP, &[r"\b(amp|vca|volume)\b.*release", "release"]),
];

/// N: which one.
const OSCILLATOR: [Role; 8] = [
    ("lfo|mod|env|bend", &[r"\bosc\w* ?N\b.*(type|algo)"]),
    ("lfo|mod|env|bend", &[r"\bosc\w* ?N\b.*octave"]),
    (
        "lfo|mod|env|bend",
        &[r"\bosc\w* ?N\b.*(pitch|semi|coarse|tune\b)"],
    ),
    (
        "lfo|mod|env|bend",
        &[r"\bosc\w* ?N\b.*(shape|wave|table|pos)"],
    ),
    ("lfo|mod|env|bend", &[r"\bosc\w* ?N\b.*(width|pulse|pw)"]),
    ("lfo|mod|env|bend", &[r"\bosc\w* ?N\b.*(sub|width)"]),
    ("lfo|mod|env|bend", &[r"\bosc\w* ?N\b.*sync"]),
    (
        "lfo|mod|env|bend|voices",
        &[r"\bosc\w* ?N\b.*detune", r"\bosc\w* ?N\b.*(fine|unison)"],
    ),
];

/// Mixer, then filter envelope and second filter.
const MIDDLE: [Role; 16] = [
    (
        "lfo|mod|env|sub",
        &[r"\bosc\w* ?[1a]\b.*(volume|level|gain)"],
    ),
    (
        "lfo|mod|env|sub",
        &[r"\bosc\w* ?[2b]\b.*(volume|level|gain)"],
    ),
    (
        "lfo|mod|env|sub",
        &[r"\bosc\w* ?[3c]\b.*(volume|level|gain)"],
    ),
    ("lfo|mod|env", &["noise.*(volume|level|gain)"]),
    ("lfo|mod|env", &["noise.*(colou?r|tone|type)"]),
    (
        "mute|solo|route",
        &[r"\bring\b.*(volume|level|gain)", r"\bring\b"],
    ),
    ("lfo|mod|env|osc|key", &[r"\bpan(ning)?\b"]),
    ("lfo|mod|env|osc", &[r"\bwidth\b", "stereo|spread"]),
    (NOT_SHAPE, &["(filter|vcf|flt).*attack"]),
    (NOT_SHAPE, &["(filter|vcf|flt).*decay"]),
    (NOT_SHAPE, &["(filter|vcf|flt).*sustain"]),
    (NOT_SHAPE, &["(filter|vcf|flt).*release"]),
    ("lfo|sub|env", &["(filter|vcf|flt)( ?1)? (type|mode)"]),
    (
        "lfo|osc",
        &["(filter|vcf|flt).*(key ?track|keyf|key follow)"],
    ),
    (NOT_CUTOFF, &["(filter|vcf|flt) ?2.*(cutoff|freq)"]),
    ("link|type|lfo", &[r"(filter|vcf|flt) ?2.*(reso|\bq\b)"]),
];

const LFO: [Role; 4] = [
    ("", &[r"^(?:a |b )?lfo ?N\b.*(type|shape|wave)"]),
    ("sync|type", &[r"^(?:a |b )?lfo ?N\b.*(rate|speed|freq)"]),
    ("", &[r"^(?:a |b )?lfo ?N\b.*(ampl|amount|depth|level)"]),
    ("", &[r"^(?:a |b )?lfo ?N\b.*(deform|phase|delay)"]),
];

/// The rest of the voice, output.
const LAST: [Role; 8] = [
    ("mode|type", &["portamento|glide"]),
    ("lfo", &[r"play ?mode|voice ?mode|\bmono\b"]),
    ("lfo|env|osc|filter", &[r"\bfm (depth|amount|amt)"]),
    ("", &[r"high ?pass|\bhpf?\b|low ?cut"]),
    ("filter|osc|lfo", &["^(?:a |b )?feedback"]),
    ("", &["osc drift|^(?:a |b )?(drift|analog)"]),
    ("", &["filter (balance|mix)"]),
    (
        "lfo|mod|env|osc|noise|vel",
        &[
            "(global|master|main|output).*(volume|level|gain)",
            "^volume$",
        ],
    ),
];

/// Pages by hand for plugins where names do not say enough. A title that the plugin does not have is
/// skipped.
const VITAL: &str = "56535456697461766974616C00000000";
/// Envelope 1 is the amp envelope. Filters and effects start switched off.
const VITAL_FIRST: [&str; 8] = [
    "Filter 1 Switch",
    "Filter 1 Cutoff",
    "Filter 1 Resonance",
    "Filter 1 Drive",
    "Envelope 1 Attack",
    "Envelope 1 Decay",
    "Envelope 1 Sustain",
    "Envelope 1 Release",
];
const VITAL_OSCILLATOR: [&str; 8] = [
    "Switch",
    "Level",
    "Wave Frame",
    "Transpose",
    "Tune",
    "Unison Voices",
    "Unison Detune",
    "Distortion Amount",
];
const VITAL_REST: [&str; 32] = [
    "Filter 2 Switch",
    "Filter 2 Cutoff",
    "Filter 2 Resonance",
    "Filter 2 Drive",
    "Envelope 2 Attack",
    "Envelope 2 Decay",
    "Envelope 2 Sustain",
    "Envelope 2 Release",
    //
    "LFO 1 Frequency",
    "LFO 1 Tempo",
    "LFO 2 Frequency",
    "LFO 2 Tempo",
    "Sample Switch",
    "Sample Level",
    "Portamento Time",
    "Volume",
    //
    "Distortion Switch",
    "Distortion Drive",
    "Chorus Switch",
    "Chorus Mix",
    "Delay Switch",
    "Delay Mix",
    "Reverb Switch",
    "Reverb Mix",
    //
    "Delay Feedback",
    "Delay Tempo",
    "Reverb Size",
    "Reverb Decay Time",
    "Macro 1",
    "Macro 2",
    "Macro 3",
    "Macro 4",
];

fn by_hand(uid: &str) -> Vec<String> {
    if uid != VITAL {
        return Vec::new();
    }
    let oscillators = ["1", "2", "3"].into_iter().flat_map(|n| {
        let title = move |what| format!("Oscillator {n} {what}");
        VITAL_OSCILLATOR.into_iter().map(title)
    });
    let first = VITAL_FIRST.into_iter().map(String::from);
    let rest = VITAL_REST.into_iter().map(String::from);
    first.chain(oscillators).chain(rest).collect()
}

/// All patterns. Made for one run: they need memory, and runs are rare.
pub struct Picker {
    junk: Regex,
    preset: Regex,
    roles: Vec<(Option<Regex>, Vec<Regex>)>,
}

impl Picker {
    pub fn new() -> Picker {
        let pattern = |text: &str| Regex::new(&format!("(?i){text}")).expect("tested");
        let pages: [(&[Role], &str); 8] = [
            (&FIRST, ""),
            (&OSCILLATOR, "[1a]"),
            (&OSCILLATOR, "[2b]"),
            (&OSCILLATOR, "[3c]"),
            (&MIDDLE, ""),
            (&LFO, "[1a]?"),
            (&LFO, "[2b]"),
            (&LAST, ""),
        ];
        let roles = pages.iter().flat_map(|(page, n)| {
            page.iter().map(move |(not, want)| {
                let want = want.iter().map(|w| pattern(&w.replace('N', n)));
                ((!not.is_empty()).then(|| pattern(not)), want.collect())
            })
        });
        Picker {
            junk: pattern(JUNK),
            preset: pattern(PRESET),
            roles: roles.collect(),
        }
    }

    /// Those of a class, encoder 1 first.
    pub fn encoders<'a>(&self, class: &'a Class) -> Vec<&'a Param> {
        let all = &class.params;
        let find = |title: String| all.iter().find(|p| p.title == title && p.flags & AUTO != 0);
        let found: Vec<_> = by_hand(&class.uid).into_iter().filter_map(find).collect();
        if found.len() < FEW {
            return self.usable(all);
        }
        found
    }

    /// The one that changes the preset is first. A short list keeps the plugin's order, a long one (a
    /// synth with hundreds) is picked by role.
    fn usable<'a>(&self, all: &'a [Param]) -> Vec<&'a Param> {
        let mut out = self.selectable(all);
        if out.len() > SHORT {
            let picked = self.by_role(&out);
            if picked.len() < FEW {
                out.truncate(SHORT);
            } else {
                out = picked;
            }
        }
        if let Some(preset) = self.preset(all) {
            out.retain(|p| p.id != preset.id);
            out.insert(0, preset);
        }
        out
    }

    /// Names that say nothing go too, unless nothing else is left.
    fn selectable<'a>(&self, all: &'a [Param]) -> Vec<&'a Param> {
        let not = READ_ONLY | HIDDEN | PROGRAM | BYPASS;
        let all = all.iter().filter(|p| p.flags & (AUTO | not) == AUTO);
        let all: Vec<_> = all.collect();
        let named = all.iter().filter(|p| !self.junk.is_match(&p.title));
        let named: Vec<_> = named.copied().collect();
        if named.is_empty() { all } else { named }
    }

    /// By its flag, else by its name. Most plugins have none.
    fn preset<'a>(&self, all: &'a [Param]) -> Option<&'a Param> {
        let good = |p: &&Param| p.flags & (AUTO | READ_ONLY | HIDDEN | BYPASS) == AUTO;
        let mut good = all.iter().filter(good);
        let by_flag = good.clone().find(|p| p.flags & PROGRAM != 0);
        by_flag.or_else(|| good.find(|p| self.preset.is_match(&p.title)))
    }

    fn by_role<'a>(&self, all: &[&'a Param]) -> Vec<&'a Param> {
        let mut used = vec![false; all.len()];
        let mut out = Vec::new();
        for (not, want) in &self.roles {
            let fits = |want: &Regex, title: &str| {
                want.is_match(title) && !not.as_ref().is_some_and(|not| not.is_match(title))
            };
            let found = want
                .iter()
                .find_map(|want| (0..all.len()).find(|&n| !used[n] && fits(want, &all[n].title)));
            if let Some(n) = found {
                used[n] = true;
                out.push(all[n]);
            }
        }
        out
    }
}
