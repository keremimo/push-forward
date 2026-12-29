//! Push Hack Harmony: how one add-on tells others what it plays (key, scale, chord), and how a follower names a chord
//! from plain notes. The messages and the rules for both sides: docs/harmony-sync.md. Nothing is opened in here.
//!
//! Notes of an octave are 0 to 11, from C. A set of them is a mask: bit n is n semitones above the key or the root.

use push_midi::{Addr, Event, Got, kind};
use std::collections::VecDeque;
use std::time::Duration;

/// What a sender plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Harmony {
    /// 0 to 11. None: not known, also below.
    pub key: Option<u8>,
    /// Mask above `key`. 0: not known.
    pub scale: u16,
    pub root: Option<u8>,
    /// Mask above `root`. 0: not known.
    pub chord: u16,
    /// The lowest note.
    pub bass: Option<u8>,
    /// It sounds now.
    pub playing: bool,
    /// It sounds when Live starts to play.
    pub armed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Harmony {
        harmony: Harmony,
        /// It is true so many MIDI clocks after the message, 24 for a quarter note. At most [`LATEST`].
        after: u16,
    },
    /// Still here, nothing new. About once a second.
    Alive,
    /// The sender stops.
    Bye,
    /// Of a newer version.
    Other(u8),
}

pub const LATEST: u16 = (1 << 14) - 1;
/// SysEx for tests and research, "PH", version 1.
const START: [u8; 5] = [0xF0, 0x7D, 0x50, 0x48, 1];
const ALL: u16 = 0xFFF;

impl Message {
    /// With F0 and F7, for `sysex` of `push_midi::Out`.
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = START.to_vec();
        match *self {
            Message::Harmony { harmony: h, after } => {
                let note = |n: Option<u8>| n.filter(|&n| n < 12).unwrap_or(0x7F);
                let two = |v: u16| [(v >> 7) as u8, v as u8 & 0x7F];
                let ([s, cale], [c, hord]) = (two(h.scale & ALL), two(h.chord & ALL));
                let [a, fter] = two(after.min(LATEST));
                let flags = u8::from(h.playing) | u8::from(h.armed) << 1;
                b.extend([
                    1,
                    note(h.key),
                    s,
                    cale,
                    note(h.root),
                    c,
                    hord,
                    note(h.bass),
                    a,
                    fter,
                    flags,
                ]);
            }
            Message::Alive => b.push(2),
            Message::Bye => b.push(3),
            Message::Other(kind) => b.push(kind & 0x7F),
        }
        b.push(0xF7);
        b
    }

    /// None: not ours, or broken.
    pub fn read(b: &[u8]) -> Option<Self> {
        let body = b.strip_prefix(&START)?.strip_suffix(&[0xF7])?;
        if body.iter().any(|&b| b > 0x7F) {
            return None;
        }
        Some(match *body {
            // a newer version can have more behind
            [1, key, s, cale, root, c, hord, bass, a, fter, flags, ..] => {
                let note = |n: u8| (n < 12).then_some(n);
                let two = |a: u8, b: u8| u16::from(a) << 7 | u16::from(b);
                Message::Harmony {
                    harmony: Harmony {
                        key: note(key),
                        scale: two(s, cale) & ALL,
                        root: note(root),
                        chord: two(c, hord) & ALL,
                        bass: note(bass),
                        playing: flags & 1 != 0,
                        armed: flags & 2 != 0,
                    },
                    after: two(a, fter),
                }
            }
            [] | [1, ..] => return None,
            [2, ..] => Message::Alive,
            [3, ..] => Message::Bye,
            [kind, ..] => Message::Other(kind),
        })
    }
}

impl Harmony {
    /// Follow only a sender that plays, or will.
    pub fn live(&self) -> bool {
        self.playing || self.armed
    }

    /// Notes that fit now, as a mask above the root. The sender's scale if the whole chord is in it, else the mode that
    /// goes with this kind of chord.
    pub fn scale_of_chord(&self) -> u16 {
        let Some(root) = self.root else {
            return self.scale;
        };
        if let Some(key) = self.key.filter(|_| self.scale != 0) {
            let own = seen_from(from_c(self.scale, key), root);
            if own & self.chord == self.chord {
                return own;
            }
        }
        let has = |n| has(self.chord, n);
        match () {
            () if has(3) && has(6) && has(9) && !has(10) => DIMINISHED,
            () if has(3) && has(6) => LOCRIAN,
            () if has(4) && has(8) => WHOLE_TONES,
            () if has(3) && has(8) => MINOR,
            () if has(3) => DORIAN,
            () if has(4) && has(6) && !has(5) => LYDIAN,
            () if has(10) => MIXOLYDIAN,
            () => MAJOR,
        }
    }
}

pub const MAJOR: u16 = 0xAB5;
pub const MINOR: u16 = 0x5AD;
const MIXOLYDIAN: u16 = 0x6B5;
const DORIAN: u16 = 0x6AD;
const LOCRIAN: u16 = 0x56B;
const LYDIAN: u16 = 0xAD5;
const WHOLE_TONES: u16 = 0x555;
const DIMINISHED: u16 = 0xB6D;

/// `mask`, which is from C, as it is above `root`.
pub fn seen_from(mask: u16, root: u8) -> u16 {
    let (mask, root) = (mask & ALL, u16::from(root % 12));
    (mask >> root | mask << (12 - root)) & ALL
}

/// The other way: from C.
pub fn from_c(mask: u16, root: u8) -> u16 {
    seen_from(mask, 12 - root % 12)
}

/// Any octave of `n` semitones.
pub fn has(mask: u16, n: u8) -> bool {
    mask >> (n % 12) & 1 == 1
}

/// The third of a chord, 4 or 3. A sus chord has 5 or 2 in its place.
pub fn third(chord: u16) -> Option<u8> {
    [4, 3, 5, 2].into_iter().find(|&n| has(chord, n))
}

/// 7, or 6 (diminished), or 8 (augmented).
pub fn fifth(chord: u16) -> Option<u8> {
    [7, 6, 8].into_iter().find(|&n| has(chord, n))
}

/// 10 or 11. Else 9: a sixth has the same place.
pub fn seventh(chord: u16) -> Option<u8> {
    [10, 11, 9].into_iter().find(|&n| has(chord, n))
}

/// ASCII, for the screen.
pub fn note_name(note: u8) -> &'static str {
    [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ][usize::from(note % 12)]
}

const fn m(notes: &[u8]) -> u16 {
    let (mut mask, mut i) = (0, 0);
    while i < notes.len() {
        mask |= 1 << notes[i];
        i += 1;
    }
    mask
}

/// If two fit as well, the earlier one gives the name.
const SHAPES: [(u16, &str); 34] = [
    (m(&[0, 4, 7]), ""),
    (m(&[0, 3, 7]), "m"),
    (m(&[0, 4, 7, 10]), "7"),
    (m(&[0, 3, 7, 10]), "m7"),
    (m(&[0, 4, 7, 11]), "maj7"),
    (m(&[0, 7]), "5"),
    (m(&[0, 5, 7]), "sus4"),
    (m(&[0, 2, 7]), "sus2"),
    (m(&[0, 3, 6]), "dim"),
    (m(&[0, 4, 8]), "aug"),
    (m(&[0, 3, 6, 10]), "m7b5"),
    (m(&[0, 3, 6, 9]), "dim7"),
    (m(&[0, 4, 7, 9]), "6"),
    (m(&[0, 3, 7, 9]), "m6"),
    (m(&[0, 2, 4, 7]), "add9"),
    (m(&[0, 2, 3, 7]), "madd9"),
    (m(&[0, 2, 4, 7, 10]), "9"),
    (m(&[0, 2, 3, 7, 10]), "m9"),
    (m(&[0, 2, 4, 7, 11]), "maj9"),
    (m(&[0, 5, 7, 10]), "7sus4"),
    (m(&[0, 3, 7, 11]), "mMaj7"),
    (m(&[0, 2, 4, 7, 9]), "6/9"),
    (m(&[0, 4, 8, 10]), "7#5"),
    (m(&[0, 4, 6, 10]), "7b5"),
    (m(&[0, 1, 4, 7, 10]), "7b9"),
    (m(&[0, 3, 4, 7, 10]), "7#9"),
    (m(&[0, 4, 6, 7, 11]), "maj7#11"),
    (m(&[0, 2, 5, 7, 10]), "11"),
    (m(&[0, 2, 3, 5, 7, 10]), "m11"),
    (m(&[0, 4, 7, 9, 10]), "13"),
    // without a fifth
    (m(&[0, 4, 10]), "7"),
    (m(&[0, 3, 10]), "m7"),
    (m(&[0, 4, 11]), "maj7"),
    (m(&[0]), ""),
];

/// "Am7", "C/E". Notes that make no chord we know: only the root.
pub fn name(root: u8, chord: u16, bass: Option<u8>) -> String {
    let shape = SHAPES.iter().find(|s| s.0 == chord & ALL);
    named(root, shape.map_or("", |s| s.1), bass)
}

fn named(root: u8, kind: &str, bass: Option<u8>) -> String {
    let bass = bass.filter(|&b| b != root).map(note_name);
    let low = bass.map(|b| format!("/{b}")).unwrap_or_default();
    format!("{}{kind}{low}", note_name(root))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    pub root: u8,
    /// All notes that were played, above `root`.
    pub mask: u16,
    pub bass: u8,
    pub name: String,
}

/// The chord of MIDI notes, in any order. Each of them is tried as the root of each kind of chord. The lowest note wins if
/// two fit as well: C E G A is C6 above C, and Am7 above A. None: no notes.
pub fn detect(notes: &[u8]) -> Option<Chord> {
    let bass = notes.iter().min()? % 12;
    let set = notes.iter().fold(0, |set, n| set | 1 << (n % 12));
    let mut best = (i32::MIN, 0, 0, "");
    for root in (0..12).filter(|&r| has(set, r)) {
        let mask = seen_from(set, root);
        for (i, &(shape, kind)) in SHAPES.iter().enumerate() {
            let count = |m: u16| m.count_ones() as i32;
            let fit =
                count(mask & shape) * 100 - count(mask & !shape) * 70 - count(shape & !mask) * 50;
            let fit = fit - i as i32 + if root == bass { 60 } else { 0 };
            if fit > best.0 {
                best = (fit, root, mask, kind);
            }
        }
    }
    let (_, root, mask, kind) = best;
    Some(Chord {
        root,
        mask,
        bass,
        name: named(root, kind, Some(bass)),
    })
}

/// Chords out of notes: a hand is not on all keys at once. Waits until no new note came for [`Grouper::WINDOW`], then takes
/// all of that time and what is still held. To let go changes nothing. `at`: any clock, for example `now` of `App::on`.
#[derive(Clone, Debug, Default)]
pub struct Grouper {
    held: Vec<u8>,
    group: Vec<u8>,
    /// The newest note. None: the group is named.
    newest: Option<Duration>,
    last: Option<Chord>,
}

impl Grouper {
    pub const WINDOW: Duration = Duration::from_millis(30);

    pub fn note_on(&mut self, note: u8, at: Duration) {
        if self.newest.is_none() {
            self.group.clone_from(&self.held);
        }
        for list in [&mut self.held, &mut self.group] {
            if !list.contains(&note) {
                list.push(note);
            }
        }
        self.newest = Some(at);
    }

    pub fn note_off(&mut self, note: u8) {
        self.held.retain(|&n| n != note);
    }

    /// A new chord, once. Ask every few milliseconds.
    pub fn due(&mut self, now: Duration) -> Option<Chord> {
        self.newest
            .take_if(|at| now.saturating_sub(*at) >= Self::WINDOW)?;
        let chord = detect(&self.group);
        if chord == self.last {
            return None;
        }
        self.last.clone_from(&chord);
        chord
    }

    pub fn last(&self) -> Option<&Chord> {
        self.last.as_ref()
    }
}

/// How much each note belongs to a key, from C (Krumhansl and Kessler).
const PROFILES: [(u16, [f64; 12]); 2] = [
    (
        MAJOR,
        [
            6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
        ],
    ),
    (
        MINOR,
        [
            6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
        ],
    ),
];

/// Guesses the key from chords, for a source that sends only notes. It forgets slowly.
#[derive(Clone, Debug, Default)]
pub struct KeyFinder {
    notes: [f64; 12],
    chords: usize,
}

impl KeyFinder {
    pub fn add(&mut self, root: u8, chord: u16, bass: Option<u8>) {
        for (n, v) in self.notes.iter_mut().enumerate() {
            *v = *v * 0.85 + f64::from(u8::from(has(from_c(chord, root), n as u8)));
        }
        for n in [Some(root), bass].into_iter().flatten() {
            self.notes[usize::from(n % 12)] += 0.5;
        }
        self.chords += 1;
    }

    /// Key and [`MAJOR`] or [`MINOR`]. None: less than three chords, or no key fits well.
    pub fn key(&self) -> Option<(u8, u16)> {
        let (key, scale, fit) = self.best();
        (self.chords >= 3 && fit >= 0.6).then_some((key, scale))
    }

    fn best(&self) -> (u8, u16, f64) {
        let mut best = (0, 0, -2.);
        for key in 0..12 {
            for (scale, profile) in &PROFILES {
                let fit = alike(&self.notes, profile, key);
                if fit > best.2 {
                    best = (key, *scale, fit);
                }
            }
        }
        best
    }
}

/// 1: the same shape, 0: nothing in common.
fn alike(notes: &[f64; 12], profile: &[f64; 12], key: u8) -> f64 {
    let middle = |v: &[f64; 12]| v.iter().sum::<f64>() / 12.;
    let (a, b) = (middle(notes), middle(profile));
    let (mut ab, mut aa, mut bb) = (0., 0., 0.);
    for (i, p) in profile.iter().enumerate() {
        let (x, y) = (notes[(i + usize::from(key)) % 12] - a, p - b);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa == 0. || bb == 0. {
        0.
    } else {
        ab / (aa * bb).sqrt()
    }
}

/// A sender that says nothing for so long is gone.
const GONE: Duration = Duration::from_secs(3);
/// No clock for so long: Live stands, or sends us none. More than one clock at 20 beats a minute.
const NO_CLOCK: Duration = Duration::from_millis(500);
/// One clock at 120 beats a minute.
const CLOCK: Duration = Duration::from_micros(20_833);

#[derive(Clone, Copy, Debug)]
struct Announced {
    /// Clocks until it is true.
    left: u16,
    /// When it is, if there is no clock.
    at: Duration,
    harmony: Harmony,
}

/// What one sender plays.
#[derive(Clone, Debug)]
struct Sender {
    from: Addr,
    heard: Duration,
    now: Harmony,
    /// The nearest first.
    next: VecDeque<Announced>,
}

impl Sender {
    /// What is true by now comes in.
    fn take(&mut self, due: impl Fn(&Announced) -> bool) {
        while let Some(a) = self.next.front().filter(|a| due(a)) {
            self.now = a.harmony;
            self.next.pop_front();
        }
    }
}

/// Whom to follow, and what they play now. It follows the first one that plays, for as long as that one plays, or the one
/// that the user chose. Give it all that `push_midi::listen_all` gives.
#[derive(Clone, Debug, Default)]
pub struct Follower {
    all: Vec<Sender>,
    chosen: Option<Addr>,
    /// Now, if nobody is chosen.
    of: Option<Addr>,
    /// The last clock.
    clock: Option<Duration>,
}

impl Follower {
    /// Takes our messages and Live's clock out of what the listener gives.
    pub fn got(&mut self, got: &Got<'_>, now: Duration) {
        match got {
            Got::Event(Event::SysEx { from, bytes }) => {
                if let Some(m) = Message::read(bytes) {
                    self.hear(*from, m, now);
                }
            }
            Got::Event(Event::Fixed { kind, .. }) if *kind == kind::CLOCK => self.clock(now),
            Got::Event(_) => {}
            // it can be another program now, or its last words are lost
            Got::Connected { from } => self.all.retain(|s| s.from != *from),
            Got::Lost => self.all.clear(),
        }
    }

    /// `now`: since any moment, for all calls the same.
    pub fn hear(&mut self, from: Addr, m: Message, now: Duration) {
        self.forget(now);
        let clock = self.clocks(now);
        let at = self.all.iter().position(|s| s.from == from);
        match (m, at) {
            (Message::Bye, Some(at)) => _ = self.all.remove(at),
            (Message::Harmony { harmony, after }, at) => {
                let at = at.unwrap_or_else(|| {
                    self.all.push(Sender {
                        from,
                        heard: now,
                        now: Harmony::default(),
                        next: VecDeque::new(),
                    });
                    self.all.len() - 1
                });
                let s = &mut self.all[at];
                s.heard = now;
                // what was announced for later than this is not true any more
                let due = now + CLOCK * after.into();
                s.next
                    .retain(|a| if clock { a.left < after } else { a.at < due });
                if after == 0 {
                    s.now = harmony;
                } else {
                    s.next.push_back(Announced {
                        left: after,
                        at: due,
                        harmony,
                    });
                }
            }
            (_, Some(at)) => self.all[at].heard = now,
            (_, None) => {}
        }
    }

    /// For each clock of Live, before you play what is due then. Live sends it only to a port that has Sync on in Push's
    /// MIDI settings. Without it, what a sender announces comes by the time, as at 120 beats a minute.
    pub fn clock(&mut self, now: Duration) {
        self.clock = Some(now);
        for s in &mut self.all {
            s.next
                .iter_mut()
                .for_each(|a| a.left = a.left.saturating_sub(1));
            s.take(|a| a.left == 0);
        }
    }

    /// Only this one from now on, also while it is silent. None: again the first that plays. A sender that starts again can
    /// have another address: look for its name in `push_midi::ports` at each `Got::Connected`.
    pub fn choose(&mut self, sender: Option<Addr>) {
        self.chosen = sender;
    }

    /// Who plays, and what. None: nobody to follow.
    pub fn now(&mut self, now: Duration) -> Option<(Addr, Harmony)> {
        self.forget(now);
        let plays = |a: Addr| self.all.iter().find(|s| s.from == a && s.now.live());
        let s = match (self.chosen, self.of.and_then(plays)) {
            (Some(a), _) => plays(a),
            (None, Some(s)) => Some(s),
            (None, None) => self.all.iter().find(|s| s.now.live()),
        };
        let found = s.map(|s| (s.from, s.now));
        if self.chosen.is_none() {
            self.of = found.map(|f| f.0);
        }
        found
    }

    /// Live's clock comes.
    fn clocks(&self, now: Duration) -> bool {
        self.clock
            .is_some_and(|c| now.saturating_sub(c) <= NO_CLOCK)
    }

    fn forget(&mut self, now: Duration) {
        self.all.retain(|s| now.saturating_sub(s.heard) < GONE);
        if !self.clocks(now) {
            self.all.iter_mut().for_each(|s| s.take(|a| a.at <= now));
        }
    }
}

#[cfg(test)]
#[path = "harmony_tests.rs"]
mod tests;
