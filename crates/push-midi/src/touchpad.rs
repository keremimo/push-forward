//! A region of the pads as a touchpad: what its pads say, as moves of a pointer, taps and presses.
//!
//! What the pads of a Push 3 say in MPE mode (recorded on one, `tests/pads/`):
//!
//! - A pad has a note as soon as skin lies on it, with pressure 0. A finger that points presses with
//!   up to 75 of 127, a tap with up to 55. A firm press goes to 127.
//! - Up and down: controller 74 says the place of the finger, 0 to 127. It counts only on the middle
//!   72 of 100 parts of the way from one pad to the next. On the rest it stays 0 or 127: there the
//!   pads are blind. It comes right before the note, on the channel of the note.
//! - Sideways: pitch bend, 1/48 of the range for one pad. A new pad says 0 after 41 ms and counts
//!   from where the finger is then. Before that it is blind. And it says late what it counts: the
//!   next word comes about 25 ms later, and for a fast finger the numbers run behind, then catch up.
//! - At an edge one pad goes up and the next one goes down, in the same millisecond or up to 70 ms
//!   later.
//! - A finger rolls when it lands, taps or presses: up to 14 of controller 74, and no move is meant.
//!
//! So nobody knows where on the pads the finger is. Known is how far it went, while the pads see it.
//! The pointer goes that far, and a slow one never for another reason: no place is put right with a
//! hop. Where the pads are blind (a new pad sideways, the edge between two rows, the time between two
//! pads) the finger is taken to go on as fast as it came, for a short time and a short way. A finger
//! in the air moves nothing. All of it comes to the pointer in about 12 ms, not at once: the pads talk
//! in bursts.
//!
//! A fast finger leaves a pad before the pad says anything about sideways. Then one thing is still
//! sure: from one edge to the next is one pad. The pointer of a fast finger gets what is missing of
//! that, and takes its speed from it.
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
    /// So far a finger may roll around the place where it landed before the pointer follows, in
    /// the same pixels. What it went until then is not made up for. A tap never moves the pointer.
    pub still: i32,
    /// The same for a finger that has just pressed or let go.
    pub drag: i32,
    /// A touch that stayed in place is a tap if it was not longer than this, in milliseconds.
    pub tap_ms: u64,
    /// A finger that lands on the pad beside the one it left, not later than this, is still the
    /// same move.
    pub join_ms: u64,
    /// Pitch bend for the way from one pad to the next.
    pub bend: i32,
    /// Controller 74 from one end of what it sees to the other.
    pub slide: i32,
    /// The part of the way from one pad to the next, up or down, that controller 74 sees.
    pub band: f32,
    /// A new pad says nothing about sideways for so long.
    pub mute_ms: u64,
    /// A slow finger moves the pointer by less, a fast one by more.
    pub slow: f32,
    pub fast: f32,
    /// A finger that presses this hard holds the button. Below half of it lets go.
    pub press: u8,
}

impl Default for Numbers {
    fn default() -> Self {
        Numbers {
            pad: 120,
            still: 10,
            drag: 14,
            tap_ms: 200,
            join_ms: 100,
            // a pad is a semitone, the whole bend is 48 of them
            bend: 171,
            slide: 127,
            band: 0.72,
            mute_ms: 41,
            slow: 0.6,
            fast: 2.4,
            press: 110,
        }
    }
}

/// Pads per second of a slow finger, and of a fast one.
const SPEEDS: (f32, f32) = (1.0, 7.0);
/// A tap is sure when no finger landed beside it for so long.
const TAP_WAIT: u64 = 60;
/// Controller 74 so long before the note is of this note. It comes in the same millisecond.
const FRESH_MS: u64 = 20;
/// The speed of the finger is what it went in about this time.
const SPEED_MS: f32 = 20.0;
/// A way that the pads see and that says nothing for so long: the finger slows down there.
const QUIET_MS: u64 = 40;
/// After so long without a word nobody knows in what time the next step was gone: it says no speed.
const STALE_MS: u64 = 60;
/// The speed that sets `slow` and `fast` follows this fast: the pointer must not jerk.
const PACE_MS: f32 = 10.0;
/// What the finger went comes to the pointer in about this time, not at once.
const GLIDE_MS: f32 = 12.0;
/// After a new pad's first bend, which is 0, the next one comes this late at most if the finger moves.
const AFTER_MS: u64 = 40;
/// A pad this long after its first bend still runs behind: its last steps say no speed. The speed
/// is what it counted in all, and less of that the younger it is.
const YOUNG_MS: u64 = 80;
/// What the pointer went ahead of a new pad is forgotten after so long: the finger did stop there.
const LEAD_MS: u64 = 150;
/// A new pad that began to count and says no more: the finger slows down, to nothing in about this
/// time. A finger that stops right behind an edge must not send the pointer on.
const FADE_MS: f32 = 25.0;
/// Sideways on a new pad: blind for this long more than `mute_ms` at most, and so many pads at most.
const MUTE_MORE: u64 = 60;
const MUTE_WAY: f32 = 0.8;
/// In the time between two pads the finger goes this far at most.
const GAP_WAY: f32 = 0.4;
/// Between two rows the pointer goes on for this long at most.
const BLIND_MS: f32 = 180.0;
/// Pads per second. Slower than the first: the finger can stop anywhere, no guess. From the second
/// on: for the whole time.
const SURE: (f32, f32) = (0.3, 1.5);
/// And this much further than the pads are blind, for a finger that is larger or smaller.
const BLIND_MORE: f32 = 1.25;
/// Two edges, one after the other and not further apart than this, are one sweep.
const EDGE_MS: u64 = 500;
/// A first pad that a finger left after less than this, and that said nothing about sideways: the
/// finger landed somewhere on it, half a pad from the edge for all we know. It counts only when a
/// second edge shows that the finger sweeps: one that lands on an edge and rolls over it goes nowhere.
const FIRST_MS: u64 = 150;
/// For so long after it landed a finger rolls by `still`. From the second time on it lies still.
const LANDS: (u64, u64) = (120, 250);
/// Pixels that a finger at rest trembles.
const TREMBLE: f32 = 1.5;
/// A pad this new has no pressure yet, also under a finger that presses.
const NEW_PAD: u64 = 60;
/// Pads per second. A finger that is faster does not press: one that sweeps hard is no press. And
/// below this part of `press` a slow finger is light enough to press anew.
const PRESS_PACE: f32 = 2.0;
const PRESS_LOW: f32 = 0.7;
/// A press counts when it is this old: a finger that sweeps hard lands like one that presses.
const PRESS_MS: u64 = 50;
/// A finger that lies on its pad and is light for so long has let go. Right before a finger leaves a
/// pad for the next one, the pad says no pressure too.
const LIGHT_MS: u64 = 30;
/// Where the pads are blind, the pointer of a fast finger goes on for so long with no finger at all:
/// between two pads there is none for a moment. A slow finger that goes up has stopped.
const AIR_MS: u64 = 50;

/// The finger on the region.
#[derive(Clone, Copy, Debug)]
struct Finger {
    note: u8,
    channel: u8,
    since: u64,
    /// The last bend of this pad. None: none yet.
    bend: Option<i32>,
    /// The first bend of this pad, and when it came: the pad counts from where the finger was then.
    zero: (u64, i32),
    /// The pad said that the finger went sideways.
    bent: bool,
    /// The last controller 74 of this pad. None: the pads do not say it.
    slide: Option<u8>,
}

/// The finger that went up last.
#[derive(Clone, Copy, Debug)]
struct Gone {
    note: u8,
    since: u64,
    at: u64,
    bent: bool,
    /// It was a tap, if no finger lands beside it in time.
    tap: bool,
    slide: Option<u8>,
}

/// The pads do not see the finger this way. The pointer goes on until then, and so far at most.
#[derive(Clone, Copy, Debug)]
struct Blind {
    until: u64,
    left: f32,
}

/// The last edge that the finger went over, sideways or up: when, to which side, and how far the
/// pointer went that way since, in pads. `half`: before it was the pad where the finger landed, and
/// nothing is known of the way there.
#[derive(Clone, Copy, Debug)]
struct Edge {
    at: u64,
    step: i32,
    went: f32,
    half: bool,
}

/// One touch, also over many pads. Ways are in pads, sideways and up.
#[derive(Clone, Copy, Debug, Default)]
struct Way {
    /// Pads in a millisecond, as the pads said, and when they said something last.
    speed: [f32; 2],
    told: [u64; 2],
    blind: [Option<Blind>; 2],
    edge: [Option<Edge>; 2],
    /// What the finger went, and the pointer not yet.
    owed: [f32; 2],
    /// Sideways on a new pad: so far the pointer went ahead of what the pad counted, and how fast the
    /// finger was when the pad began to count.
    lead: f32,
    came: f32,
    /// The pointer follows.
    moves: bool,
    /// It can still be a tap.
    tap: bool,
    /// How far the finger went from where it landed, pressed or let go.
    wander: [f32; 2],
    /// Landed, pressed or let go at.
    since: u64,
    force: u8,
    /// Too light to hold the button, since. And hard enough to press, since.
    weak: Option<u64>,
    firm: Option<u64>,
    /// It was slow and light: its next firm press counts.
    armed: bool,
    /// So long the pointer went on after the finger left its pad, where the pads were blind.
    air: u64,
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
    /// Pads per second of the finger.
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

/// The part of what was that is left after `time` milliseconds, if all is gone in about `all`.
fn left(time: f32, all: f32) -> f32 {
    (-time / all.max(0.1)).exp()
}

impl Touchpad {
    /// The pads of the region: `width` x `height` pads from `column`, `row`. Column 0 is the left
    /// one, row 0 the bottom one, as in `push_shm::Region`.
    pub fn new(column: u8, row: u8, width: u8, height: u8, mut numbers: Numbers) -> Touchpad {
        // numbers that are no numbers would stop the pointer for good
        let sane = Numbers::default();
        let whole = |n: f32, or: f32| if n.is_finite() { n } else { or };
        numbers.band = whole(numbers.band, sane.band).clamp(0.0, 1.0);
        numbers.slow = whole(numbers.slow, sane.slow);
        numbers.fast = whole(numbers.fast, sane.fast);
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
                }
                None
            }
        };
        self.outs(tap)
    }

    /// Call it for each picture while the region is in use, 50 times a second or more: where the
    /// pads are blind the pointer goes on by the clock, a tap is known only when no finger landed
    /// beside it in time, and a press must end.
    pub fn tick(&mut self, at: u64) -> Outs {
        self.go_on(at);
        let now = self.now;
        let due = |g: &mut Gone| g.tap && now.saturating_sub(g.at) > TAP_WAIT;
        let tap = self.gone.take_if(due).map(|_| Out::Tap);
        self.outs(tap)
    }

    /// The pointer goes so many pads.
    fn add(&mut self, n: usize, pads: f32) {
        let (slow, fast) = SPEEDS;
        let much = ((self.pace - slow) / (fast - slow)).clamp(0.0, 1.0);
        let gain = self.numbers.slow + (self.numbers.fast - self.numbers.slow) * much;
        self.rest[n] += pads * self.numbers.pad.max(1) as f32 * gain;
        if let Some(edge) = &mut self.way.edge[n] {
            edge.went += pads;
        }
    }

    /// Time goes on: where the pads are blind the finger goes on, and what is owed comes.
    fn go_on(&mut self, at: u64) {
        let before = self.now;
        let by = at.saturating_sub(before);
        self.now = before.max(at);
        if by == 0 {
            return;
        }
        let time = by as f32;
        let px = self.numbers.pad.max(1) as f32;
        // in the air for a moment: a fast one can be on its way to the next pad
        let air = self.gone.map_or(u64::MAX, |g| before.saturating_sub(g.at));
        let lies = self.finger;
        let touched = lies.is_some() || air < self.way.air;
        let mut went = [0.0f32; 2];
        for (n, went) in went.iter_mut().enumerate() {
            let way = &mut self.way;
            match way.blind[n] {
                // a finger that stays in the air has stopped, for all we know. Sideways it stands in
                // the air at once: a fast one would go a whole pad there
                Some(mut blind) if touched && (n == 1 || lies.is_some()) => {
                    let time = blind.until.saturating_sub(before).min(by) as f32;
                    let step = (way.speed[n] * time).clamp(-blind.left, blind.left);
                    blind.left -= step.abs();
                    way.owed[n] += step;
                    if n == 0 && lies.is_some_and(|f| f.bend.is_some()) {
                        way.lead += step;
                        way.speed[n] *= left(time, FADE_MS);
                    }
                    let over = self.now >= blind.until || blind.left <= 0.0;
                    way.blind[n] = (!over).then_some(blind);
                    if over {
                        // it did not come out where it was going: it stands
                        way.speed[n] = 0.0;
                    }
                }
                Some(_) => {}
                None if self.now.saturating_sub(way.told[n]) > QUIET_MS => {
                    way.speed[n] *= left(time, SPEED_MS);
                }
                None => {}
            }
            if touched {
                let owed = way.owed[n];
                // the last half pixel at once: else it would creep for ever
                let pay = match owed.abs() * px < 0.5 {
                    true => owed,
                    false => owed * (1.0 - left(time, GLIDE_MS)),
                };
                way.owed[n] -= pay;
                *went = pay;
            }
        }
        if lies.is_some_and(|f| self.now.saturating_sub(f.zero.0) > LEAD_MS) {
            self.way.lead = 0.0;
        }
        let speed = self.way.speed[0].hypot(self.way.speed[1]) * 1000.0;
        self.pace += (speed - self.pace) * (1.0 - left(time, PACE_MS));
        for (n, went) in went.into_iter().enumerate() {
            self.add(n, went);
        }
    }

    /// So many pixels the finger may go before the pointer follows.
    fn limit(&self) -> f32 {
        if self.down {
            return self.numbers.drag as f32;
        }
        let still = self.numbers.still as f32;
        let (rolls, lies) = LANDS;
        let age = self.now.saturating_sub(self.way.since);
        let part = age.saturating_sub(rolls) as f32 / lies.saturating_sub(rolls).max(1) as f32;
        still + (TREMBLE.min(still) - still) * part.clamp(0.0, 1.0)
    }

    /// The pads saw the finger go so many pads. `took`: so much of it the pointer went already.
    /// `young`: the pad is so old, and counted so much in all.
    fn moved(&mut self, n: usize, by: f32, took: f32, young: Option<(u64, f32)>) {
        let px = self.numbers.pad.max(1) as f32;
        let limit = self.limit();
        let now = self.now;
        let way = &mut self.way;
        let since = now.saturating_sub(way.told[n]);
        if since <= STALE_MS {
            let time = since.max(3) as f32;
            way.speed[n] += (by / time - way.speed[n]) * (1.0 - left(time, SPEED_MS));
        }
        if let Some((age, all)) = young.filter(|(age, _)| *age < YOUNG_MS) {
            let part = age as f32 / YOUNG_MS as f32;
            way.speed[n] = way.came + (all / age.max(10) as f32 - way.came) * part;
        }
        way.told[n] = now;
        way.wander[n] += by;
        let far = way.wander[0].hypot(way.wander[1]) * px;
        if far > self.numbers.still as f32 {
            way.tap = false;
        }
        if way.moves {
            way.owed[n] += by - took;
        } else if far > limit {
            // what it went so far is the roll of a finger: the pointer never hops
            way.moves = true;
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
        if self.down {
            let light = self.finger.is_none() || way.force < press / 2;
            way.weak = light.then(|| way.weak.unwrap_or(now));
            let since = way.weak?;
            // between two pads, and on a new one, there is no pressure for a moment: a drag goes
            // on over an edge. A finger that lies on its pad and stays light has let go
            let new = self
                .finger
                .is_none_or(|f| now.saturating_sub(f.since) < NEW_PAD);
            let wait = if new { join } else { LIGHT_MS };
            if now.saturating_sub(since) <= wait {
                return None;
            }
        } else {
            let slow = self.pace < PRESS_PACE;
            let low = f32::from(way.force) < f32::from(press) * PRESS_LOW;
            match (slow, low) {
                (true, true) => way.armed = true,
                (false, false) => way.armed = false,
                _ => {}
            }
            let hard = self.finger.is_some() && way.force >= press;
            way.firm = hard.then(|| way.firm.unwrap_or(now));
            let held = way
                .firm
                .is_some_and(|since| now.saturating_sub(since) >= PRESS_MS);
            if !way.armed || !slow || !held {
                return None;
            }
        }
        self.down = !self.down;
        // the finger rolls now: the pointer waits until it really goes somewhere
        (way.moves, way.tap, way.wander) = (false, false, [0.0; 2]);
        (way.since, way.weak, way.firm, way.armed) = (now, None, None, false);
        Some(if self.down { Out::Down } else { Out::Up })
    }

    /// The pads see this value of controller 74 as an end of their way.
    fn at_end(&self, value: u8) -> bool {
        value == 0 || i32::from(value) >= self.numbers.slide
    }

    /// Between two rows, for a finger that came with `speed`. None: too slow for a guess.
    fn blind_rows(&self, speed: f32) -> Option<Blind> {
        let fast = speed.abs() * 1000.0;
        let (least, sure) = SURE;
        if fast <= least {
            return None;
        }
        let way = (1.0 - self.numbers.band).max(0.0) * BLIND_MORE;
        let time = BLIND_MS * ((fast - least) / (sure - least)).min(1.0);
        let time = time.min(way / speed.abs());
        Some(Blind {
            until: self.now.saturating_add(time as u64),
            left: way,
        })
    }

    fn press(&mut self, note: u8, channel: u8) -> Option<Out> {
        let now = self.now;
        // from where the finger comes over: pad, till when, how far up it was there, and how long
        // it was there without a word about sideways
        let old = match (self.finger, self.gone) {
            (Some(f), _) => Some((f.note, now, f.slide, (!f.bent).then_some(now - f.since))),
            (None, Some(g)) if now.saturating_sub(g.at) <= self.numbers.join_ms => {
                Some((g.note, g.at, g.slide, (!g.bent).then_some(g.at - g.since)))
            }
            _ => None,
        };
        // the pad beside it. Or the same pad once more, for a finger that was on its way: a pad
        // can lose a fast finger for a moment
        let again =
            |from: u8| (from == note && !self.gone.is_some_and(|g| g.tap)).then_some((0, 0));
        let step = old.and_then(|(from, ..)| beside(from, note).or_else(|| again(from)));
        if step.is_none() && self.finger.is_some_and(|f| f.note != note) {
            return None; // a second finger somewhere else
        }
        place_of(note)?;
        let (value, heard) = self.slides[usize::from(channel & 15)];
        let fresh = heard.is_some_and(|at| now.saturating_sub(at) <= FRESH_MS);
        let slide = (channel != 0 && fresh).then_some(value);
        let before = self.gone.take().is_some_and(|g| g.tap);
        self.finger = Some(Finger {
            note,
            channel,
            since: now,
            bend: None,
            zero: (now, 0),
            bent: false,
            slide,
        });
        let (Some(step), Some((_, till, was, quiet))) = (step, old) else {
            // a new touch. A tap before this one is sure now
            let up = std::mem::take(&mut self.down);
            self.way = Way {
                tap: true,
                since: now,
                ..Way::default()
            };
            (self.rest, self.pace) = ([0.0; 2], 0.0);
            return if up {
                Some(Out::Up)
            } else {
                before.then_some(Out::Tap)
            };
        };
        // one move goes on, on the pad beside. `gap`: so long no pad had the finger. `stood`: and so
        // long of it the pointer stood, where the pads were blind before
        let gap = now.saturating_sub(till);
        let stood = gap.saturating_sub(self.way.air);
        let ends = slide.is_none_or(|value| self.at_end(value));
        let rows = self.blind_rows(self.way.speed[1]);
        let (band, range) = (self.numbers.band, self.numbers.slide.max(1) as f32);
        let mute = self.numbers.mute_ms;
        let way = &mut self.way;
        (way.force, way.moves, way.tap) = (0, true, false);
        if channel == 0 {
            // no word about the place on a pad: one pad for each pad
            way.owed[0] += step.0 as f32;
            way.owed[1] += step.1 as f32;
            return None;
        }
        for (n, step) in [step.0, step.1].into_iter().enumerate() {
            if step != 0 {
                Self::over_edge(way, n, step, now, quiet.filter(|_| n == 0));
            }
        }
        // sideways the new pad is blind at first: on as fast as the finger came
        way.owed[0] += (way.speed[0] * gap as f32).clamp(-GAP_WAY, GAP_WAY);
        way.blind[0] = Some(Blind {
            until: now.saturating_add(mute).saturating_add(MUTE_MORE),
            left: MUTE_WAY,
        });
        (way.lead, way.came) = (0.0, way.speed[0]);
        if step.1 == 0 {
            // the same row, and both pads say how far up: that way is known
            if let (Some(was), Some(new)) = (was, slide) {
                way.owed[1] += (f32::from(new) - f32::from(was)) / range * band;
            }
        } else {
            // over the edge between two rows: nobody saw the finger there
            let time = if way.blind[1].is_some() { stood } else { gap };
            let mut blind = way.blind[1].take().or(rows);
            if let Some(blind) = &mut blind {
                let went = (way.speed[1] * time as f32).clamp(-blind.left, blind.left);
                blind.left -= went.abs();
                blind.until = blind.until.saturating_add(time);
                way.owed[1] += went;
            }
            way.blind[1] = blind;
        }
        if !ends {
            way.blind[1] = None;
        }
        None
    }

    /// The finger went over an edge, sideways (`n` 0) or up, to the side `step`. `quiet`: so long
    /// it was on the pad that it left, and that pad said nothing about this way.
    fn over_edge(way: &mut Way, n: usize, step: i32, now: u64, quiet: Option<u64>) {
        let to = step as f32;
        let landed = way.edge.iter().all(Option::is_none);
        let mut half = false;
        match way.edge[n] {
            Some(edge) if edge.step == step && now.saturating_sub(edge.at) <= EDGE_MS => {
                // from edge to edge is one pad, whatever the pads saw of it. Too far is too far:
                // the pointer never goes back
                let time = now.saturating_sub(edge.at).max(10) as f32;
                let went = (edge.went + way.owed[n]) * to;
                let more = if edge.half { 0.5 } else { 0.0 };
                way.owed[n] += ((1.0 - went).clamp(0.0, 1.0) + more) * to;
                if n == 0 {
                    way.speed[n] = to / time;
                }
            }
            None if landed => half = quiet.is_some_and(|time| time < FIRST_MS),
            _ => {}
        }
        // what is still owed is of the way to this edge, not of the way from it
        way.edge[n] = Some(Edge {
            at: now,
            step,
            went: -way.owed[n],
            half,
        });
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
            bent: finger.bent,
            tap: self.way.tap && !self.down && short,
            slide: finger.slide,
        });
        // a finger in the air moves nothing, but a fast one can be on its way to the next pad
        let fast = self.way.speed[0].hypot(self.way.speed[1]) * 1000.0 >= SURE.1;
        self.way.air = if fast { AIR_MS } else { 0 };
        before.then_some(Out::Tap)
    }

    fn slid(&mut self, channel: u8, value: u8) {
        self.slides[usize::from(channel & 15)] = (value, Some(self.now));
        // channel 1 is the touch strip, and all pads at once without MPE: no place of one finger
        let finger = self
            .finger
            .as_mut()
            .filter(|f| f.channel == channel && channel != 0);
        let Some(finger) = finger else { return };
        // the first word only says where the finger landed
        let Some(old) = finger.slide.replace(value) else {
            return;
        };
        let range = self.numbers.slide.max(1) as f32;
        let by = (f32::from(value) - f32::from(old)) / range * self.numbers.band;
        if by != 0.0 {
            self.moved(1, by, 0.0, None);
        }
        if !self.at_end(value) {
            self.way.blind[1] = None;
        } else if by != 0.0 && self.way.moves && self.way.blind[1].is_none() {
            // it went to the end of what the pads see, and goes on where they are blind
            self.way.blind[1] = self.blind_rows(self.way.speed[1]);
        }
    }

    fn bent(&mut self, channel: u8, value: i32) {
        let now = self.now;
        let unit = self.numbers.bend.max(1) as f32;
        let finger = self
            .finger
            .as_mut()
            .filter(|f| f.channel == channel && channel != 0);
        let Some(finger) = finger else { return };
        let Some(old) = finger.bend.replace(value) else {
            // the first one says: from here I count. The next word comes soon, if the finger moves
            finger.zero = (now, value);
            if let Some(blind) = &mut self.way.blind[0] {
                blind.until = blind.until.min(now.saturating_add(AFTER_MS));
            }
            (self.way.lead, self.way.came) = (0.0, self.way.speed[0]);
            return;
        };
        let by = (value - old) as f32 / unit;
        if by == 0.0 {
            return;
        }
        finger.bent = true;
        let young = (
            now.saturating_sub(finger.zero.0),
            (value - finger.zero.1) as f32 / unit,
        );
        let way = &mut self.way;
        way.blind[0] = None;
        // the pointer went ahead of the pad: that part of the way it has already
        let ahead = way.lead * by > 0.0;
        let took = if ahead {
            by.abs().min(way.lead.abs()).copysign(by)
        } else {
            0.0
        };
        way.lead = if ahead { way.lead - took } else { 0.0 };
        self.moved(0, by, took, Some(young));
    }
}

#[cfg(test)]
mod tests;
