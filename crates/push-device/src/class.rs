//! What Live shall know of a device before it loads one: its name, its parameters, its pages.

use crate::block::MAX_PARAMS;
use md5::{Digest, Md5};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// MIDI in, sound out.
    Instrument,
    /// Sound in and out, and MIDI in.
    Effect,
    /// MIDI in and out, and silence. An instrument for Live: another track takes its notes with "MIDI From".
    Midi,
    /// MIDI in and out, no sound. Live 13.0b25 takes it for an audio effect, so it is of no use yet.
    MidiEffect,
}

impl Kind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Instrument => "instrument",
            Kind::Effect => "effect",
            Kind::Midi => "midi",
            Kind::MidiEffect => "midifx",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Range {
    Float(f64, f64),
    Int(i32, i32),
    List(Vec<String>),
    /// An empty place on a page of Push. You never hear of it.
    Blank,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub range: Range,
    /// Behind the value. With "%", 0 to 1 shows as 0 to 100.
    pub unit: String,
    /// Of the value as in C, for example `%.1f`. Empty: Live's plugin picks one.
    pub format: String,
    /// Where a new device starts, from 0 to 1. Live sends it into the device when it loads one.
    pub start: f64,
}

impl Param {
    /// `start` is a value of the range: the one that your engine really starts with.
    pub fn float(name: &str, from: f64, to: f64, start: f64) -> Self {
        let part = if to > from {
            (start - from) / (to - from)
        } else {
            0.
        };
        Self::new(name, Range::Float(from, to), part)
    }

    pub fn int(name: &str, from: i32, to: i32, start: i32) -> Self {
        let part = if to > from {
            (f64::from(start) - f64::from(from)) / (f64::from(to) - f64::from(from))
        } else {
            0.
        };
        Self::new(name, Range::Int(from, to), part)
    }

    /// `start`: number of the choice.
    pub fn list(name: &str, choices: &[&str], start: usize) -> Self {
        let last = choices.len().saturating_sub(1).max(1);
        let choices = choices.iter().map(|&c| c.into()).collect();
        Self::new(name, Range::List(choices), start as f64 / last as f64)
    }

    fn new(name: &str, range: Range, start: f64) -> Self {
        Self {
            name: name.into(),
            range,
            unit: String::new(),
            format: String::new(),
            start: start.clamp(0., 1.),
        }
    }

    pub fn unit(mut self, unit: &str) -> Self {
        self.unit = unit.into();
        self
    }

    /// From Live's 0 to 1 to a value of the range, as Live shows it. Number of the choice for a list.
    pub fn value(&self, part: f32) -> f64 {
        let part = f64::from(part);
        match &self.range {
            Range::Float(from, to) => from + part * (to - from),
            Range::Int(from, to) => {
                (f64::from(*from) + part * (f64::from(*to) - f64::from(*from))).round()
            }
            Range::List(all) => (part * all.len().saturating_sub(1) as f64).round(),
            Range::Blank => 0.,
        }
    }

    fn json(&self) -> Value {
        let (kind, min, max) = match &self.range {
            Range::Float(a, b) => ("float", *a, *b),
            Range::Int(a, b) => ("int", f64::from(*a), f64::from(*b)),
            Range::List(all) => ("enum", 0., all.len().saturating_sub(1) as f64),
            Range::Blank => ("pad", 0., 0.),
        };
        let mut v =
            json!({"name": self.name, "type": kind, "min": min, "max": max, "default": self.start});
        if let Range::List(all) = &self.range {
            v["options"] = json!(all);
        }
        for (key, text) in [("unit", &self.unit), ("format", &self.format)] {
            if !text.is_empty() {
                v[key] = json!(text);
            }
        }
        v
    }
}

/// One kind of device that Live can load.
#[derive(Clone, Debug, PartialEq)]
pub struct Class {
    /// 32 hex digits. Live saves it in each Set: never changes.
    pub(crate) uid: String,
    pub name: String,
    pub kind: Kind,
    /// Your own name for it.
    pub id: String,
    /// Folder in Push's browser. Empty: the maker of the plugin.
    pub folder: String,
    pub(crate) params: Vec<Param>,
    pub(crate) banks: Vec<Vec<usize>>,
}

impl Class {
    /// `space` (your add-on), `kind` and `id` together name the device in the Sets of the user: never change one of
    /// them. `banks`: numbers of `params`, one list for each page of Push, or more than one page if it is over 8. What is
    /// in no bank comes at the end.
    pub fn new(
        space: &str,
        kind: Kind,
        id: &str,
        name: &str,
        params: Vec<Param>,
        banks: &[&[usize]],
    ) -> Self {
        let sum = Md5::digest(format!("{space}:{}:{id}", kind.name()));
        let mut c = Self {
            uid: sum.iter().map(|b| format!("{b:02X}")).collect(),
            name: name.into(),
            kind,
            id: id.into(),
            folder: String::new(),
            params,
            banks: banks.iter().map(|b| b.to_vec()).collect(),
        };
        c.fill_pages();
        c
    }

    /// Push shows 8 parameters at a time, in the order of the rack. So a bank of 5 would share its page with 3 of the
    /// next one: it gets blanks, each a parameter of its own. One that is listed twice would have two values in Live: it
    /// stays in its first bank.
    pub(crate) fn fill_pages(&mut self) {
        let mut seen = vec![false; self.params.len()];
        let mut banks = std::mem::take(&mut self.banks);
        for bank in &mut banks {
            bank.retain(|&i| seen.get_mut(i).is_some_and(|s| !std::mem::replace(s, true)));
        }
        banks.retain(|b| !b.is_empty());
        let rest = (0..seen.len()).filter(|&i| !seen[i] && self.params[i].range != Range::Blank);
        banks.extend(rest.collect::<Vec<_>>().chunks(8).map(<[usize]>::to_vec));
        if let Some((_, full)) = banks.split_last_mut() {
            for bank in full {
                while bank.len() % 8 != 0 {
                    bank.push(self.params.len());
                    self.params.push(Param::new("", Range::Blank, 0.));
                }
            }
        }
        self.banks = banks;
    }

    pub fn uid(&self) -> &str {
        &self.uid
    }

    /// Yours first, in your order, then the blanks.
    pub fn params(&self) -> &[Param] {
        &self.params
    }

    /// What the plugin would refuse.
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.name.is_empty() {
            return Err(format!("device {:?} has no name", self.id));
        }
        if self.params.len() > MAX_PARAMS {
            return Err(format!(
                "{}: {} parameters with the blanks, {MAX_PARAMS} is the most",
                self.name,
                self.params.len()
            ));
        }
        Ok(())
    }

    pub(crate) fn json(&self) -> Value {
        let mut v = json!({
            "uid": self.uid, "name": self.name, "kind": self.kind.name(), "banks": self.banks,
            "params": self.params.iter().map(Param::json).collect::<Vec<_>>(),
        });
        for (key, text) in [("ref", &self.id), ("folder", &self.folder)] {
            if !text.is_empty() {
                v[key] = json!(text);
            }
        }
        v
    }
}
