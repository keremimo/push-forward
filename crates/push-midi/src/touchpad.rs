//! A region of the pads as a touchpad: what its pads say, as moves of a pointer, taps and presses.
//!
//! What the pads of a Push 3 say in MPE mode (recorded on one, 437 touches, `tests/pads/`):
//!
//! - A pad has a note as soon as skin lies on it, with pressure 0. A press is pressure on top.
//! - Up and down: controller 74 says the place on the pad, 0 at its bottom, 127 at its top. It comes
//!   right before the note, on the channel of the note. Over an edge it goes on without a jump.
//! - Sideways: pitch bend counts from where the finger landed, 1/48 of the range for one pad. It
//!   says nothing for about 41 ms after the note. Where on the pad the finger landed, nobody says.
//! - At an edge one pad goes up and 5 to 30 ms later the next one goes down.
//!
//! So sideways the place is known only when the finger goes over an edge: it is on that edge then.
//! From there the bend counts, and before the first bend the finger is taken to go on as fast as it
//! came. Both directions are one place, and the pointer glides after it: a diagonal is a line.
//!
//! Without MPE only the notes come. Then the pointer goes one pad for each pad.
//!
//! No clock and no device in here. The caller gives the time, so a test can play a recording.

/// What a pad of the Push said. Channels are 0-15.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pad {
    /// Note on with a velocity above 0.
    Press { note: u8, channel: u8 },
    /// Note off, or note on with velocity 0.
    Release { note: u8 },
    /// Pitch bend, -8192 to 8191: the finger of this channel moved sideways.
    Bend { channel: u8, value: i32 },
    /// Controller 74, 0 to 127: the finger of this channel is so far up its pad.
    Slide { channel: u8, value: u8 },
    /// How hard a finger presses, 0 to 127. `note`: some modes say the pad, MPE says the channel.
    Force {
        channel: u8,
        note: Option<u8>,
        value: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Out {
    /// In pixels. `dy` above 0 is up on the pads, away from the player.
    Move {
        dx: i32,
        dy: i32,
    },
    Tap,
    /// The finger presses firmly. `Up` comes later for sure, if `tick` is called.
    Down,
    Up,
}

/// First the button, then the way. Most of the time there is nothing.
pub type Outs = [Option<Out>; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Numbers {
    /// Pixels for the way from one pad to the next, before `slow` and `fast`.
    pub pad: i32,
    /// So far a finger may wander around the place where it landed before the pointer follows.
    /// A tap never moves the pointer.
    pub still: i32,
    /// The same for a finger that has just pressed: a finger rolls when it presses.
    pub drag: i32,
    /// A touch that stayed still is a tap if it was not longer than this, in milliseconds.
    pub tap_ms: u64,
    /// A finger that lands on the pad beside the one it left, not later than this, is still the
    /// same move. A tap waits this long, so that a quick slide over pads never clicks.
    pub join_ms: u64,
    /// Pitch bend for the way from one pad to the next.
    pub bend: i32,
    /// Controller 74 for the way from the bottom of a pad to its top.
    pub slide: i32,
    /// The pads say nothing about sideways for so long after a note.
    pub mute_ms: u64,
    /// The pointer is about so far behind the finger. It takes the stairs out of the way.
    pub glide_ms: f32,
    /// A slow finger moves the pointer by less, a fast one by more.
    pub slow: f32,
    pub fast: f32,
    /// A finger at rest that presses this hard holds the button. Below half of it lets go.
    pub press: u8,
}

impl Default for Numbers {
    fn default() -> Self {
        Numbers {
            pad: 120,
            still: 6,
            drag: 14,
            tap_ms: 200,
            join_ms: 100,
            // a pad is a semitone, the whole bend is 48 of them
            bend: 171,
            slide: 127,
            mute_ms: 41,
            glide_ms: 18.0,
            slow: 0.6,
            fast: 1.8,
            press: 45,
        }
    }
}

/// Pads per second of a slow finger, and of a fast one.
const SPEEDS: (f32, f32) = (2.0, 14.0);
/// So long a finger must be at rest before a press counts. A finger on its way presses too.
const REST_MS: u64 = 80;
/// The pressure must rise by this while the finger rests: a heavy finger that stops is no press.
const RISE: u8 = 25;
/// Controller 74 so long before the note is of this note. It comes in the same millisecond.
const FRESH_MS: u64 = 20;

/// The finger on the region.
#[derive(Clone, Copy, Debug)]
struct Finger {
    note: u8,
    channel: u8,
    since: u64,
    /// Sideways where the bend is 0. None: no bend yet.
    zero: Option<f32>,
    /// The pads said how far up it is.
    height: bool,
}

/// The finger that went up last.
#[derive(Clone, Copy, Debug)]
struct Gone {
    note: u8,
    since: u64,
    at: u64,
    /// It was a tap, if no finger lands beside it in time.
    tap: bool,
    bent: bool,
}

/// One touch, also over many pads. Places are in pads: 1.5 is the middle of the second one.
#[derive(Clone, Copy, Debug, Default)]
struct Way {
    /// Where the finger is, sideways and up.
    at: [f32; 2],
    /// Where the pointer is on its way there.
    shown: [f32; 2],
    /// Where the finger landed, or pressed.
    from: [f32; 2],
    /// Sideways on the pad is a guess: it went over no edge yet.
    guess: bool,
    /// The pointer follows. Else it can still be a tap.
    moves: bool,
    /// Sideways, in pads per millisecond, and when the pads said so last.
    speed: f32,
    told: u64,
    /// The last edge, and when.
    edge: Option<(f32, u64)>,
    /// At rest here since, and the lowest pressure since.
    rest: ([f32; 2], u64),
    low: u8,
    force: u8,
    /// Too light to hold the button, since.
    weak: Option<u64>,
}

pub struct Touchpad {
    column: u8,
    row: u8,
    width: u8,
    height: u8,
    numbers: Numbers,
    finger: Option<Finger>,
    gone: Option<Gone>,
    way: Way,
    /// The button is held by a press.
    down: bool,
    /// Controller 74 of each channel: the one for a note comes before the note.
    slides: [(u8, Option<u64>); 16],
    now: u64,
    /// Pads per second of the pointer.
    pace: f32,
    /// Parts of a pixel that are left.
    rest: [f32; 2],
}

/// Column and row of a pad, column 0 left, row 0 at the bottom. None: no pad.
fn place_of(note: u8) -> Option<(i32, i32)> {
    let pad = i32::from(note.checked_sub(36).filter(|n| *n < 64)?);
    Some((pad % 8, pad / 8))
}

/// The steps from one pad to the one beside it, also across a corner. None: not beside it.
fn beside(from: u8, to: u8) -> Option<(i32, i32)> {
    let ((c0, r0), (c1, r1)) = (place_of(from)?, place_of(to)?);
    let step = (c1 - c0, r1 - r0);
    (step != (0, 0) && step.0.abs() <= 1 && step.1.abs() <= 1).then_some(step)
}

fn far(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Way {
    /// The place gets another number, and nothing moves by it.
    fn shift(&mut self, n: usize, to: f32) {
        let by = to - self.at[n];
        for place in [
            &mut self.at,
            &mut self.shown,
            &mut self.from,
            &mut self.rest.0,
        ] {
            place[n] += by;
        }
    }
}

impl Touchpad {
    /// The pads of the region: `width` x `height` pads from `column`, `row`. Column 0 is the left
    /// one, row 0 the bottom one, as in `push_shm::Region`.
    pub fn new(column: u8, row: u8, width: u8, height: u8, numbers: Numbers) -> Touchpad {
        Touchpad {
            column,
            row,
            width,
            height,
            numbers,
            finger: None,
            gone: None,
            way: Way::default(),
            down: false,
            slides: [(0, None); 16],
            now: 0,
            pace: 0.0,
            rest: [0.0; 2],
        }
    }

    /// Is this the note of a pad of the region?
    pub fn has(&self, note: u8) -> bool {
        let inside = |at: i32, from: u8, len: u8| {
            (i32::from(from)..i32::from(from) + i32::from(len)).contains(&at)
        };
        place_of(note).is_some_and(|(c, r)| {
            inside(c, self.column, self.width) && inside(r, self.row, self.height)
        })
    }

    /// A finger is on the region.
    pub fn touched(&self) -> bool {
        self.finger.is_some()
    }

    /// `at`: milliseconds from any start, never back.
    pub fn hear(&mut self, at: u64, pad: Pad) -> Outs {
        self.go_on(at);
        let tap = match pad {
            Pad::Press { note, channel } if self.has(note) => self.press(note, channel),
            Pad::Press { .. } => None,
            Pad::Release { note } => self.release(note),
            Pad::Bend { channel, value } => {
                self.bent(channel, value);
                None
            }
            Pad::Slide { channel, value } => {
                self.slid(channel, value);
                None
            }
            Pad::Force {
                channel,
                note,
                value,
            } => {
                // channel 1 without a pad: all pads together, also those that Live plays
                let ours = |f: Finger| match note {
                    Some(note) => f.note == note,
                    None => f.channel == channel && channel != 0,
                };
                if self.finger.is_some_and(ours) {
                    self.way.force = value;
                    self.way.low = self.way.low.min(value);
                }
                None
            }
        };
        self.outs(tap)
    }

    /// Call it at least 50 times a second while the region is in use: the pointer glides, a tap is
    /// known only when no finger landed beside it in time, and a press must end.
    pub fn tick(&mut self, at: u64) -> Outs {
        self.go_on(at);
        let (now, join) = (self.now, self.numbers.join_ms);
        let due = |g: &mut Gone| g.tap && now.saturating_sub(g.at) > join;
        let tap = self.gone.take_if(due).map(|_| Out::Tap);
        self.outs(tap)
    }

    /// Time goes on: the finger and the pointer do too.
    fn go_on(&mut self, at: u64) {
        let by = at.saturating_sub(self.now);
        self.now = self.now.max(at);
        let part = (by as f32 / self.numbers.glide_ms.max(0.1)).min(50.0);
        if let Some(f) = self.finger.filter(|f| f.zero.is_none() && f.channel != 0) {
            // the pads say nothing yet: on with the speed it came with
            let left = (f.since + self.numbers.mute_ms).saturating_sub(self.now - by);
            self.way.at[0] += self.way.speed * by.min(left) as f32;
            self.keep_on_pad(f.note);
        }
        let limit = if self.down {
            self.numbers.drag
        } else {
            self.numbers.still
        };
        let px = self.numbers.pad.max(1) as f32;
        let way = &mut self.way;
        if !way.moves {
            way.moves = far(way.at, way.from) * px > limit as f32;
        }
        if far(way.at, way.rest.0) * px > self.numbers.still.max(1) as f32 {
            (way.rest, way.low) = ((way.at, self.now), way.force);
        }
        if !way.moves || by == 0 {
            return;
        }
        let share = 1.0 - (-part).exp();
        let old = way.shown;
        for n in 0..2 {
            let gap = way.at[n] - way.shown[n];
            // the last half pixel at once: else it would creep for ever
            way.shown[n] += if gap.abs() * px < 0.5 {
                gap
            } else {
                gap * share
            };
        }
        let speed = far(way.shown, old) * 1000.0 / by as f32;
        self.pace += (speed - self.pace) * (by as f32 / 30.0).min(1.0);
        let (slow, fast) = SPEEDS;
        let much = ((self.pace - slow) / (fast - slow)).clamp(0.0, 1.0);
        let gain = self.numbers.slow + (self.numbers.fast - self.numbers.slow) * much;
        for ((rest, new), old) in self.rest.iter_mut().zip(way.shown).zip(old) {
            *rest += (new - old) * px * gain;
        }
    }

    /// After an edge we know the pad's own borders: the finger is between them.
    fn keep_on_pad(&mut self, note: u8) {
        if let (false, Some((column, _))) = (self.way.guess, place_of(note)) {
            let left = column as f32;
            self.way.at[0] = self.way.at[0].clamp(left, left + 1.0);
        }
    }

    /// What there is to say now.
    fn outs(&mut self, tap: Option<Out>) -> Outs {
        let button = tap.or_else(|| self.button());
        let whole = self.rest.map(|r| r.trunc());
        for (rest, whole) in self.rest.iter_mut().zip(whole) {
            *rest -= whole;
        }
        let [dx, dy] = whole.map(|w| w as i32);
        [button, ((dx, dy) != (0, 0)).then_some(Out::Move { dx, dy })]
    }

    /// Does a press begin or end?
    fn button(&mut self) -> Option<Out> {
        let (now, press, join) = (self.now, self.numbers.press.max(2), self.numbers.join_ms);
        let way = &mut self.way;
        let since = |at: u64| now.saturating_sub(at);
        if self.down {
            let light = self.finger.is_none() || way.force < press / 2;
            // between two pads there is no pressure for a moment: a drag goes on over an edge
            let weak = light.then(|| way.weak.unwrap_or(now));
            way.weak = weak;
            if weak.is_none_or(|at| since(at) <= join) {
                return None;
            }
        } else {
            let firm = way.force >= press && way.force - way.low.min(way.force) >= RISE;
            if self.finger.is_none() || !firm || since(way.rest.1) < REST_MS {
                return None;
            }
        }
        self.down = !self.down;
        // the finger rolls now: the pointer waits until it really goes somewhere
        (way.moves, way.from, way.shown) = (false, way.at, way.at);
        (way.weak, way.low) = (None, way.force);
        Some(if self.down { Out::Down } else { Out::Up })
    }

    /// The speed sideways when the finger goes over an edge up or down, if it is still true.
    fn drift(&self, bent: bool) -> f32 {
        let old = self.now.saturating_sub(self.way.told) > 60;
        if bent && old { 0.0 } else { self.way.speed }
    }

    fn press(&mut self, note: u8, channel: u8) -> Option<Out> {
        let now = self.now;
        // from where the finger comes over: pad, since when, till when
        let old = match (self.finger, self.gone) {
            (Some(f), _) => Some((f.note, f.since, now, f.zero.is_some())),
            (None, Some(g)) if now.saturating_sub(g.at) <= self.numbers.join_ms => {
                Some((g.note, g.since, g.at, g.bent))
            }
            _ => None,
        };
        let step = old.and_then(|(from, ..)| beside(from, note));
        if step.is_none() && self.finger.is_some_and(|f| f.note != note) {
            return None; // a second finger somewhere else
        }
        let (column, row) = place_of(note)?;
        let (value, heard) = self.slides[usize::from(channel & 15)];
        let height = channel != 0 && heard.is_some_and(|at| now.saturating_sub(at) <= FRESH_MS);
        let up = row as f32
            + match height {
                true => self.up(value),
                false => 0.5,
            };
        let before = self.gone.take().is_some_and(|g| g.tap);
        self.finger = Some(Finger {
            note,
            channel,
            since: now,
            zero: None,
            height,
        });
        let (Some(step), Some((_, since, till, bent))) = (step, old) else {
            // a new touch. A tap before this one is sure now
            let at = [column as f32 + 0.5, up];
            let up = std::mem::take(&mut self.down);
            self.way = Way {
                at,
                shown: at,
                from: at,
                guess: true,
                rest: (at, now),
                ..Way::default()
            };
            (self.rest, self.pace) = ([0.0; 2], 0.0);
            return if up {
                Some(Out::Up)
            } else {
                before.then_some(Out::Tap)
            };
        };
        // one move goes on
        let stood = till.saturating_sub(since) as f32;
        let mute = self.numbers.mute_ms as f32;
        let drift = self.drift(bent);
        let way = &mut self.way;
        way.force = 0;
        way.at[1] = up;
        if step.0 == 0 {
            way.speed = drift;
            way.at[0] += drift * now.saturating_sub(till) as f32;
        } else {
            // the finger is on the edge between the two, that is sure
            let edge = (column - step.0.min(0)) as f32;
            let to = step.0 as f32;
            if way.guess {
                // where it landed on the first pad, nobody said. What it went there before the
                // pads said something, it went as fast as after it
                let went = (way.at[0] - way.from[0]) * to;
                let all = match bent && stood > mute + 1.0 {
                    true => (went * stood / (stood - mute))
                        .clamp(went.min(1.0), 1.0)
                        .max(0.0),
                    false => 0.5,
                };
                way.shift(0, edge - (all - went) * to);
                way.speed = all * to / stood.max(10.0);
            } else if let Some((last, at)) = way.edge {
                way.speed = (edge - last) / now.saturating_sub(at).max(10) as f32;
            }
            (way.at[0], way.guess, way.edge, way.told) = (edge, false, Some((edge, now)), now);
        }
        way.moves = true;
        self.keep_on_pad(note);
        None
    }

    fn release(&mut self, note: u8) -> Option<Out> {
        let finger = self.finger.take_if(|f| f.note == note)?;
        // a tap before this one that still waits: both count
        let before = self.gone.take().is_some_and(|g| g.tap);
        let short = self.now.saturating_sub(finger.since) <= self.numbers.tap_ms;
        self.gone = Some(Gone {
            note,
            since: finger.since,
            at: self.now,
            tap: !self.way.moves && !self.down && short,
            bent: finger.zero.is_some(),
        });
        before.then_some(Out::Tap)
    }

    /// A value of controller 74 as a part of the pad.
    fn up(&self, value: u8) -> f32 {
        (f32::from(value) / self.numbers.slide.max(1) as f32).min(1.0)
    }

    fn slid(&mut self, channel: u8, value: u8) {
        self.slides[usize::from(channel & 15)] = (value, Some(self.now));
        let up = self.up(value);
        // channel 1 is the touch strip, and all pads at once without MPE: no place of one finger
        let finger = self
            .finger
            .as_mut()
            .filter(|f| f.channel == channel && channel != 0);
        let Some(finger) = finger else { return };
        let Some((_, row)) = place_of(finger.note) else {
            return;
        };
        let to = row as f32 + up;
        match std::mem::replace(&mut finger.height, true) {
            true => self.way.at[1] = to,
            // the first word only says where the finger landed
            false => self.way.shift(1, to),
        }
    }

    fn bent(&mut self, channel: u8, value: i32) {
        let by = value as f32 / self.numbers.bend.max(1) as f32;
        let finger = self
            .finger
            .as_mut()
            .filter(|f| f.channel == channel && channel != 0);
        let Some(finger) = finger else { return };
        let old = self.way.at[0];
        let first = finger.zero.is_none();
        let zero = *finger.zero.get_or_insert(old - by);
        let note = finger.note;
        self.way.at[0] = zero + by;
        self.keep_on_pad(note);
        if !first {
            let time = self.now.saturating_sub(self.way.told).max(4) as f32;
            let speed = (self.way.at[0] - old) / time;
            self.way.speed += (speed - self.way.speed) * 0.4;
        }
        self.way.told = self.now;
    }
}

#[cfg(test)]
mod tests;
