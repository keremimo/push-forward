//! Buttons, pads and knobs as another CC or note, to a port that the user chose. As Go's remap.go.

use super::{Push, lock};
use push_midi::Addr;
use push_midi::buttons::{clamp, decode_rel, scale};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Clone, PartialEq, Debug)]
pub struct Rule {
    /// "cc" or "note"
    pub from: String,
    pub from_ch: u8,
    pub from_number: u8,
    /// a knob: it says how far it turned
    pub relative: bool,
    pub to: String,
    pub to_ch: u8,
    pub to_number: u8,
    pub low: u8,
    pub high: u8,
    pub name: String,
}

#[derive(Default)]
pub struct Remap(pub Mutex<Rules>);

#[derive(Clone, Default)]
pub struct Rules {
    pub all: BTreeMap<String, Rule>,
    /// Where each knob stands.
    pub at: BTreeMap<String, i32>,
    pub on: bool,
    /// Only while the intercept is on.
    pub only_intercept: bool,
    pub client: u8,
    pub port: u8,
}

pub fn key(from: &str, ch: u8, number: u8) -> String {
    format!("{from}:{ch}:{number}")
}

impl Rule {
    pub fn key(&self) -> String {
        key(&self.from, self.from_ch, self.from_number)
    }

    pub fn json(&self) -> Value {
        let mut out = json!({
            "src_type": self.from,
            "src_ch": self.from_ch,
            "src_num": self.from_number,
            "relative": self.relative,
            "out_type": self.to,
            "out_ch": self.to_ch,
            "out_num": self.to_number,
            "out_min": self.low,
            "out_max": self.high,
        });
        if !self.name.is_empty() {
            out["name"] = json!(self.name);
        }
        out
    }

    /// Err: a value has another type.
    pub fn read(f: &super::http::Fields) -> Result<Rule, super::http::Type> {
        Ok(Rule {
            from: f.text("src_type")?,
            from_ch: f.byte("src_ch")?,
            from_number: f.byte("src_num")?,
            relative: f.yes("relative")?,
            to: f.text("out_type")?,
            to_ch: f.byte("out_ch")?,
            to_number: f.byte("out_num")?,
            low: f.byte("out_min")?,
            high: f.byte("out_max")?,
            name: f.text("name")?,
        })
    }
}

impl Rules {
    pub fn rules_json(&self) -> Value {
        let all = self.all.iter().map(|(k, r)| (k.clone(), r.json()));
        Value::Object(all.collect::<Map<_, _>>())
    }

    /// Where to, and what: note or CC, channel, number, value.
    fn turn(&mut self, key: &str, value: u8) -> Option<(Addr, bool, u8, u8, u8)> {
        let rule = self.all.get(key)?;
        let note = rule.to == "note";
        let out = if rule.relative {
            let at = self.at.entry(key.into()).or_default();
            *at = clamp(*at + decode_rel(value), rule.low.into(), rule.high.into());
            *at as u8
        } else if note && value == 0 {
            0 // let go
        } else {
            scale(value, rule.low, rule.high)
        };
        let to = Addr {
            client: self.client,
            port: self.port,
        };
        // 0: no port chosen
        (self.client != 0).then_some((to, note, rule.to_ch, rule.to_number, out))
    }
}

impl Push {
    pub(super) fn remap(&self, from: &str, ch: u8, number: u8, value: u8) {
        let out = {
            let mut rules = lock(&self.remap.0);
            if !rules.on || rules.all.is_empty() || (rules.only_intercept && !self.intercept()) {
                return;
            }
            rules.turn(&key(from, ch, number), value)
        };
        let _ = match out {
            Some((to, true, ch, note, value)) => self.midi.note_to(to, ch, note, value),
            Some((to, false, ch, cc, value)) => self.midi.cc_to(to, ch, cc, value),
            None => Ok(()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(relative: bool, to: &str) -> Rules {
        let rule = Rule {
            from: "cc".into(),
            from_ch: 0,
            from_number: 71,
            relative,
            to: to.into(),
            to_ch: 2,
            to_number: 9,
            low: 10,
            high: 100,
            name: String::new(),
        };
        Rules {
            all: [(rule.key(), rule)].into(),
            client: 20,
            ..Rules::default()
        }
    }

    fn values(r: &mut Rules, all: &[u8]) -> Vec<u8> {
        all.iter()
            .map(|v| r.turn("cc:0:71", *v).unwrap().4)
            .collect()
    }

    #[test]
    fn values_go_from_low_to_high() {
        assert_eq!(
            values(&mut rules(false, "cc"), &[0, 64, 127]),
            [10, 55, 100]
        );
        assert_eq!(values(&mut rules(false, "note"), &[0, 127]), [0, 100]);
        // a knob: from the low end, never outside
        assert_eq!(
            values(&mut rules(true, "cc"), &[1, 5, 127, 127, 63, 63]),
            [10, 15, 14, 13, 76, 100]
        );
    }

    #[test]
    fn no_port_or_no_rule() {
        let mut r = rules(false, "cc");
        assert_eq!(r.turn("cc:0:72", 5), None);
        r.client = 0;
        assert_eq!(r.turn("cc:0:71", 5), None);
    }
}
