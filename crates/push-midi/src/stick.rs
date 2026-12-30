//! One pad as a pointing stick, as the one between the keys of a laptop, and three pads beside it as
//! the buttons of a mouse.
//!
//! Why a stick and not a touchpad (touchpad.rs): the pads are 64 sensors with blind strips between
//! them, so nobody knows where a finger is that goes from one pad to the next. On one pad it is
//! known well (recorded on a Push 3, `tests/pads/`): controller 74 says the place up and down in 127
//! steps, the bend counts sideways with 6 steps for a millimetre, and a new number comes every 6 to
//! 13 ms.
//!
//! The stick stands where the finger lands. As far as the finger is from there, so fast the pointer
//! goes that way, for as long as the finger stays. Back at its place or in the air, the pointer
//! stands. The way comes from the caller's clock and not from how often the pad speaks, so the
//! pointer goes evenly, also when the pad says nothing new.
//!
//! - A finger that lands hard goes up its pad for a moment (recorded from taps): about 1 mm in
//!   30 ms. So far the stick goes with it.
//! - Only pressure makes a finger flat, and then it rolls towards the hand, about 2 mm (recorded).
//!   A finger that rests and comes to `firm` begins 60 ms after that: so far the stick goes with it.
//!   One that is on its way towards the hand before that does not get flat. It pulls, and presses
//!   harder as it does: recorded too, also from a finger that lands hard. When the stick went with
//!   every finger that lands, a pull came up to 130 ms late, short ones moved nothing, and the
//!   wheel began a quarter of a second after the finger.
//! - Sideways, and farther than a finger rolls, is a push, and moves the pointer at once.
//! - Sideways the pad says nothing at first (recorded, 59 crossings of a pad): Push keeps a played
//!   note in tune while the finger is near where it landed, its setting In Tune Width, 13 mm on that
//!   Push. The bend stays 0 for about 6 mm, and then grows faster than the finger goes, until it is
//!   right again. A push sideways that is shorter is not seen in here, by nothing. Up and down there
//!   is no such zone.
//! - Full speed is no farther away than a finger can lean without sliding. A pad is sticky: a finger
//!   that must slide for its speed starts late and goes in jerks.
//! - A finger needs time for its way, and the pointer would trail it: a tenth of a second for the
//!   first pixel, recorded. So while the finger pushes on, the pointer is ahead by what it would go
//!   in `lead_ms`. Only on the way out, and never twice for the same speed: a hand that trembles
//!   cannot pump the pointer on.
//! - A pad has no spring, and a finger that slid away does not come back by itself. So the stick
//!   comes to the finger: for each part of the way that the finger comes back, the stick comes
//!   `back` parts towards it. A finger that lets go a little stops the pointer, and where it is then
//!   is where the stick stands. Nobody must find the old place again. A finger that stays far out
//!   and still keeps the pointer going.
//! - A finger that let go comes back as far as it likes, a little or all the way: the stick comes
//!   with it, and the pointer stands. Only past the place where the stick stood before, the pointer
//!   goes the other way. So a hand that snaps back, as from a stick with a spring, moves nothing.
//! - Up and down, controller 74 stops at the edge of its pad. A finger that lands in the middle has
//!   the whole way to both sides.
//!
//! The buttons: a pad holds its button while a finger presses it. Skin that only lies on a pad
//! (velocity 1, no pressure) presses nothing. A finger that slides onto a button from another pad
//! presses nothing either: off the stick, off another button, or off a pad that plays. The scroll
//! pad makes the stick the wheel while it is held, and a short press of it alone is the middle
//! button, as on such a laptop.
//!
//! No clock and no device in here. The caller gives the time, so a test can play a recording.

#[cfg(test)]
mod tests;

/// What a pad of the Push said. Channels are 0-15.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pad {
    /// Note on with a velocity above 0.
    Press { note: u8, channel: u8, velocity: u8 },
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
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Out {
    /// In pixels. `dy` above 0 is up on the pad, away from the player.
    Move {
        dx: i32,
        dy: i32,
    },
    /// `Up` comes later for sure, if `tick` is called.
    Down(Button),
    Up(Button),
    /// Steps of the wheel. Above 0 is up.
    Wheel(i32),
}

/// In the order in which they happened. Most of the time there is nothing.
pub type Outs = [Option<Out>; 8];

/// The notes of the four pads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notes {
    pub stick: u8,
    pub left: u8,
    pub right: u8,
    pub scroll: u8,
}

/// Ways are in pads: 1.0 is from the middle of one pad to the middle of the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Numbers {
    /// Pitch bend for the way from one pad to the next.
    pub bend: f32,
    /// Controller 74 from one end of what it sees to the other.
    pub slide: f32,
    /// The part of the way from one pad to the next, up or down, that controller 74 sees.
    pub band: f32,
    /// So near to the stick, and the pointer stands. A finger at rest trembles by less.
    pub dead: f32,
    /// So far from it, and the pointer is as fast as it gets. Not farther than a finger leans.
    pub full: f32,
    /// That speed, in pixels a second.
    pub top: f32,
    /// How the speed grows on the way there. 1.0: evenly. More: slow for longer near the stick, for
    /// small things, and steep at the end.
    pub curve: f32,
    /// A finger that rests and comes to this pressure gets flat, and rolls towards the hand. One that
    /// lands with this velocity goes up its pad for a moment first. A lighter one is where it is
    /// meant to be.
    pub firm: u8,
    /// A finger that gets flat begins to roll so long after it came to `firm`, or later. One that is
    /// on its way towards the hand before that pulls, and only presses harder as it does.
    pub doubt_ms: u64,
    /// A finger that gets flat rolls for so long.
    pub settle_ms: u64,
    /// And so far at most, towards the hand: so far the stick goes with it.
    pub roll: f32,
    /// Before that it goes up its pad, for so long and so far at most.
    pub rise_ms: u64,
    pub rise: f32,
    /// A finger that went less than this has not moved.
    pub still: f32,
    /// For each part of the way that the finger comes back towards the stick, the stick comes so
    /// many parts towards the finger. 0: the stick stays where the finger landed, as one with a
    /// spring.
    pub back: f32,
    /// A finger that rests so near that the pointer stands: the stick comes there, in about this
    /// time. A finger never rests where it landed for long. And a finger that let go and has not
    /// come back any more for so long is back: where the stick stood before counts no more.
    pub rest_ms: u64,
    /// The speed follows the finger in about this time: the pad counts in steps.
    pub smooth_ms: f32,
    /// While the finger pushes on, the pointer is ahead by its way of so long. 0: it trails.
    pub lead_ms: f32,
    /// A button pad is pressed from this velocity or this pressure on.
    pub press: u8,
    /// A pad without a finger for so long has let its button go. Shorter: the finger only lost it.
    pub hold_ms: u64,
    /// Steps of the wheel a second with the stick all the way out, and how they grow on the way.
    pub wheel: f32,
    pub wheel_curve: f32,
    /// A press of the scroll pad that is not longer than this, and without the stick, is a click of
    /// the middle button.
    pub middle_ms: u64,
}

impl Default for Numbers {
    fn default() -> Self {
        Numbers {
            // a pad is a semitone, the whole bend is 48 of them
            bend: 171.0,
            slide: 127.0,
            band: 0.72,
            // 0.4 mm: controller 74 of a finger at rest moves by 2 of its steps, 0.3 mm
            dead: 0.015,
            // 3.5 mm
            full: 0.125,
            // the first numbers gave 550 to 1200 from 4 mm on, and the owner said: less
            top: 500.0,
            curve: 1.4,
            // taps land with 46 to 54 and go up their pad first. The pressure of a finger that
            // rolled went through 46 before
            firm: 40,
            // the two fingers that rolled began 62 and 63 ms after it. The two that pulled were
            // 0.6 mm on their way 5 and 6 ms after it
            doubt_ms: 30,
            settle_ms: 200,
            // 3.4 mm: the owner's finger rolls 1.7 to 2.5 mm
            roll: 0.12,
            // and it goes up 0.8 to 1.3 mm first, in 18 to 35 ms
            rise_ms: 60,
            rise: 0.06,
            still: 0.015,
            back: 3.0,
            rest_ms: 300,
            smooth_ms: 8.0,
            lead_ms: 50.0,
            press: 12,
            hold_ms: 40,
            wheel: 30.0,
            wheel_curve: 1.5,
            middle_ms: 500,
        }
    }
}

/// Controller 74 so long before the note is of this note. It comes in the same millisecond.
const FRESH_MS: u64 = 20;
/// A finger that slides from one pad to the next: the old pad goes and the new one comes in the same
/// millisecond, on the same channel. A new finger never has the channel of one that just went.
const SAME_MS: u64 = 20;
/// A light finger loses the pads on the way: the new pad comes up to this much later, on another
/// channel.
const JOIN_MS: u64 = 70;
/// The stick's pad without a finger for no longer than this: the finger only lost it.
const AGAIN_MS: u64 = 60;
/// Nobody called for so long: what was missed is not made up for, the pointer would jump.
const STALL_MS: u64 = 50;
/// So much of the way from `dead` to `full` with the scroll pad held, and the stick was used.
const USED: f32 = 0.25;

/// The finger on the stick.
#[derive(Clone, Copy, Debug)]
struct Finger {
    channel: u8,
    /// Sideways, since the bend began to count.
    x: f32,
    /// Added to what the bend says: a finger that came again counts from 0 again.
    from: f32,
    /// Up its pad. None: controller 74 has said nothing.
    y: Option<f32>,
    /// Where the stick stands.
    stick: (f32, f32),
    /// The farthest that the finger was from the stick, since the stick stands there.
    peak: f32,
    /// Until then the finger can go up its pad, and until then it can roll towards the hand: it
    /// gets flat. 0: it does not. And where it was when that began, up its pad.
    rises: u64,
    rolls: u64,
    landed: f32,
    /// It came to `firm` then, and nobody knows yet if it rolls or pulls.
    pressed: Option<u64>,
    /// How hard it presses, as the pad said last.
    force: u8,
    /// The fastest that the pointer was told to go since it stood: the lead for it is given.
    led: f32,
    /// The finger let go, and can still be on its way back.
    home: Option<Home>,
}

/// Where the stick stood when the finger let go.
#[derive(Clone, Copy, Debug)]
struct Home {
    place: (f32, f32),
    /// The nearest that the finger came to it since, and when it came nearer the last time.
    near: f32,
    since: u64,
}

impl Finger {
    fn place(&self) -> (f32, f32) {
        (self.x, self.y.unwrap_or(self.stick.1))
    }

    /// The stick stands where the finger is, and the pointer stands.
    fn here(&mut self) {
        (self.stick, self.peak, self.led) = (self.place(), 0.0, 0.0);
    }

    /// It let go, and it comes back towards where the stick stood before: the stick comes with it.
    fn comes_back(&mut self, at: u64, rest_ms: u64) {
        let place = self.place();
        let Some(home) = self.home.as_mut() else {
            return;
        };
        let now = far(place, home.place);
        if now < home.near {
            (home.near, home.since) = (now, at);
            self.here();
        } else if at.saturating_sub(home.since) > rest_ms {
            // it rests: it is back
            self.home = None;
        }
    }
}

/// A button pad.
#[derive(Clone, Copy, Debug, Default)]
struct Key {
    /// A finger is on it, on this channel.
    channel: Option<u8>,
    /// Its button is down.
    down: bool,
    /// This finger slid here from another pad: it presses nothing.
    deaf: bool,
    /// The finger went at this time. The button goes up a moment later, if no finger comes.
    went: Option<u64>,
}

const LEFT: usize = 0;
const RIGHT: usize = 1;
const SCROLL: usize = 2;
/// No finger on this pad.
const NONE: u8 = 0xff;

/// What one call gave. Ways and steps of the wheel that follow each other are one.
#[derive(Default)]
struct Said {
    outs: Outs,
    count: usize,
}

impl Said {
    fn say(&mut self, out: Out) {
        let last = match self.count {
            0 => None,
            count => self.outs[count - 1].as_mut(),
        };
        match (last, out) {
            (Some(Out::Move { dx, dy }), Out::Move { dx: bx, dy: by }) => {
                (*dx, *dy) = (dx.saturating_add(bx), dy.saturating_add(by));
                return;
            }
            (Some(Out::Wheel(steps)), Out::Wheel(by)) => {
                *steps = steps.saturating_add(by);
                return;
            }
            _ => {}
        }
        // never more in one call: two changes for each button, the wheel, a way
        if let Some(free) = self.outs.get_mut(self.count) {
            *free = Some(out);
            self.count += 1;
        }
    }
}

pub struct Stick {
    notes: Notes,
    n: Numbers,
    /// What controller 74 said last on each channel, and when.
    slides: [(u8, u64); 16],
    /// The channel of each pad with a finger, of all 64. `NONE`: no finger.
    on: [u8; 128],
    /// The pad that a finger left last, and when: on each channel, and of all.
    off: [Option<(u8, u64)>; 16],
    last: Option<(u8, u64)>,
    finger: Option<Finger>,
    /// The finger that left the stick last, and when.
    gone: Option<(Finger, u64)>,
    keys: [Key; 3],
    /// The time of the call before.
    clock: Option<u64>,
    /// Of the pointer, in pixels a second.
    speed: (f32, f32),
    /// Parts of a pixel that are left, and of a step of the wheel.
    rest: (f32, f32),
    turn: f32,
    /// The scroll pad is held since, and the stick was used with it.
    scroll: Option<(u64, bool)>,
}

fn far(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

impl Stick {
    pub fn new(notes: Notes, numbers: Numbers) -> Stick {
        Stick {
            notes,
            n: numbers,
            slides: [(0, 0); 16],
            on: [NONE; 128],
            off: [None; 16],
            last: None,
            finger: None,
            gone: None,
            keys: [Key::default(); 3],
            clock: None,
            speed: (0.0, 0.0),
            rest: (0.0, 0.0),
            turn: 0.0,
            scroll: None,
        }
    }

    /// One of the four pads.
    pub fn has(&self, note: u8) -> bool {
        let Notes {
            stick,
            left,
            right,
            scroll,
        } = self.notes;
        [stick, left, right, scroll].contains(&note)
    }

    /// A finger is on the stick.
    pub fn touched(&self) -> bool {
        self.finger.is_some()
    }

    /// The stick is the wheel now.
    pub fn scrolls(&self) -> bool {
        self.scroll.is_some()
    }

    /// Another speed with the stick all the way out, in pixels a second. The player chooses it.
    pub fn pace(&mut self, top: f32) {
        self.n.top = top.max(0.0);
    }

    /// Another way for the speed to grow, as `Numbers::curve`. The player chooses it too.
    pub fn shape(&mut self, curve: f32) {
        self.n.curve = curve.clamp(0.25, 8.0);
    }

    /// A pad said something at `at`, in milliseconds of any clock that never goes back.
    pub fn hear(&mut self, at: u64, pad: Pad) -> Outs {
        let mut said = Said::default();
        self.pass(at, &mut said);
        // which finger is on which pad, of all pads: a finger can come from one that plays
        match pad {
            Pad::Press { note, channel, .. } => self.on[usize::from(note & 127)] = channel & 15,
            Pad::Release { note } => {
                let was = std::mem::replace(&mut self.on[usize::from(note & 127)], NONE);
                if let Some(off) = self.off.get_mut(usize::from(was)) {
                    *off = Some((note, at));
                }
                self.last = Some((note, at));
            }
            _ => {}
        }
        match pad {
            Pad::Press {
                note,
                channel,
                velocity,
            } if note == self.notes.stick => self.land(at, channel & 15, velocity),
            Pad::Press {
                note,
                channel,
                velocity,
            } => {
                if let Some(key) = self.key_of(note) {
                    self.key_lands(key, at, note, channel & 15, velocity, &mut said);
                }
            }
            Pad::Release { note } if note == self.notes.stick => self.lift(at),
            Pad::Release { note } => {
                if let Some(key) = self.key_of(note) {
                    let key = &mut self.keys[key];
                    (key.channel, key.deaf) = (None, false);
                    // the button goes up in `pass`, if no finger comes at once
                    key.went = key.down.then_some(at);
                }
            }
            Pad::Bend { channel, value } => {
                if let Some(finger) = self.finger.as_mut().filter(|f| f.channel == channel & 15) {
                    finger.x = finger.from + value as f32 / self.n.bend;
                }
            }
            Pad::Slide { channel, value } => {
                let channel = channel & 15;
                self.slides[usize::from(channel)] = (value, at);
                let y = self.up(value);
                if let Some(finger) = self.finger.as_mut().filter(|f| f.channel == channel) {
                    if finger.y.is_none() {
                        // its first word: the finger landed there
                        (finger.stick.1, finger.landed) = (y, y);
                    }
                    finger.y = Some(y);
                }
            }
            Pad::Force {
                channel,
                note,
                value,
            } => {
                self.presses(at, channel & 15, note, value);
                let of = |key: &Key| key.channel == Some(channel & 15);
                let key = match note {
                    Some(note) => self.key_of(note),
                    None => self.keys.iter().position(of),
                };
                if let Some(key) = key
                    && value >= self.n.press
                {
                    self.key_down(key, at, &mut said);
                }
            }
        }
        said.outs
    }

    /// Time went by. Call it for each picture: the pointer goes on while the pad says nothing.
    pub fn tick(&mut self, at: u64) -> Outs {
        let mut said = Said::default();
        self.pass(at, &mut said);
        said.outs
    }

    /// Controller 74 as a way up the pad.
    fn up(&self, value: u8) -> f32 {
        f32::from(value) / self.n.slide * self.n.band
    }

    fn key_of(&self, note: u8) -> Option<usize> {
        let Notes {
            left,
            right,
            scroll,
            ..
        } = self.notes;
        [left, right, scroll].iter().position(|n| *n == note)
    }

    /// A finger comes onto the stick.
    fn land(&mut self, at: u64, channel: u8, velocity: u8) {
        let (slide, when) = self.slides[usize::from(channel)];
        let y = (at.saturating_sub(when) <= FRESH_MS).then(|| self.up(slide));
        // the same finger, which lost the pad for a moment: the stick stays where it stood. The bend
        // counts from 0 again
        let again = self
            .gone
            .filter(|(_, went)| at.saturating_sub(*went) <= AGAIN_MS);
        self.finger = Some(match again {
            Some((old, _)) => Finger {
                channel,
                from: old.x,
                y: y.or(old.y),
                ..old
            },
            None => {
                let place = (0.0, y.unwrap_or(0.0));
                // only a finger that lands hard goes up its pad first. And none rolls before it
                // presses
                let rises = match velocity >= self.n.firm {
                    true => at.saturating_add(self.n.rise_ms),
                    false => 0,
                };
                Finger {
                    channel,
                    x: 0.0,
                    from: 0.0,
                    y,
                    stick: place,
                    peak: 0.0,
                    rises,
                    rolls: 0,
                    landed: place.1,
                    pressed: None,
                    force: 0,
                    led: 0.0,
                    home: None,
                }
            }
        });
    }

    /// The finger on the stick presses so hard now. One that rests and comes to `firm` gets flat,
    /// and rolls towards the hand a moment later: `pass` waits and sees. One that is on its way
    /// already does not rest: the stick stays where it stands, or the push would be taken for the
    /// roll.
    fn presses(&mut self, at: u64, channel: u8, note: Option<u8>, value: u8) {
        let n = self.n;
        let stick = self.notes.stick;
        let Some(finger) = self.finger.as_mut() else {
            return;
        };
        if note.map_or(finger.channel != channel, |note| note != stick) {
            return;
        }
        let was = std::mem::replace(&mut finger.force, value);
        let rests = far(finger.place(), finger.stick) <= n.dead;
        if was < n.firm && value >= n.firm && rests {
            (finger.rolls, finger.pressed) = (at.saturating_add(n.settle_ms), Some(at));
            if at >= finger.rises {
                // not the landing any more: it rolls from where it lies now
                finger.landed = finger.stick.1;
            }
        }
    }

    /// The stick becomes the wheel, or the pointer's again: it stands where the finger is. Else the
    /// wheel would turn by what the pointer was told, and the pointer would run when the scroll pad
    /// lets go.
    fn centre(&mut self) {
        if let Some(finger) = self.finger.as_mut() {
            finger.here();
            finger.home = None;
        }
        (self.speed, self.turn) = ((0.0, 0.0), 0.0);
    }

    /// The finger leaves the stick: the pointer stands at once.
    fn lift(&mut self, at: u64) {
        if let Some(finger) = self.finger.take() {
            self.gone = Some((finger, at));
        }
        (self.speed, self.rest, self.turn) = ((0.0, 0.0), (0.0, 0.0), 0.0);
    }

    /// A finger comes onto a button pad.
    fn key_lands(
        &mut self,
        key: usize,
        at: u64,
        note: u8,
        channel: u8,
        velocity: u8,
        said: &mut Said,
    ) {
        // it slid here from another pad: that pad went just now, on this channel. Or a light finger,
        // which loses the pads on its way: it comes a moment after the other pad went
        let from = |off: Option<(u8, u64)>, most: u64| {
            off.is_some_and(|(pad, went)| pad != note && at.saturating_sub(went) <= most)
        };
        let slid = from(self.off[usize::from(channel)], SAME_MS)
            || (velocity < self.n.press && from(self.last, JOIN_MS));
        let pad = &mut self.keys[key];
        (pad.channel, pad.deaf, pad.went) = (Some(channel), slid, None);
        if velocity >= self.n.press {
            self.key_down(key, at, said);
        }
    }

    /// The finger on this pad presses.
    fn key_down(&mut self, key: usize, at: u64, said: &mut Said) {
        let pad = &mut self.keys[key];
        if pad.down || pad.deaf || pad.channel.is_none() {
            return;
        }
        pad.down = true;
        match key {
            LEFT => said.say(Out::Down(Button::Left)),
            RIGHT => said.say(Out::Down(Button::Right)),
            _ => {
                // the pointer stands while the stick is the wheel
                self.scroll = Some((at, false));
                self.centre();
            }
        }
    }

    /// Buttons whose finger has gone for long enough go up.
    fn keys_up(&mut self, at: u64, said: &mut Said) {
        for key in [LEFT, RIGHT, SCROLL] {
            let pad = &mut self.keys[key];
            let Some(went) = pad
                .went
                .filter(|went| at.saturating_sub(*went) >= self.n.hold_ms)
            else {
                continue;
            };
            (pad.down, pad.went) = (false, None);
            match key {
                LEFT => said.say(Out::Up(Button::Left)),
                RIGHT => said.say(Out::Up(Button::Right)),
                _ => {
                    let short = |began: u64| went.saturating_sub(began) <= self.n.middle_ms;
                    if let Some((began, used)) = self.scroll.take()
                        && !used
                        && short(began)
                    {
                        said.say(Out::Down(Button::Middle));
                        said.say(Out::Up(Button::Middle));
                    }
                    self.centre();
                }
            }
        }
    }

    /// The time from the call before until `at`, with all as it was then.
    fn pass(&mut self, at: u64, said: &mut Said) {
        let ms = self.clock.map_or(0, |was| at.saturating_sub(was));
        self.clock = Some(self.clock.map_or(at, |was| was.max(at)));
        self.keys_up(at, said);
        let n = self.n;
        let Some(finger) = self.finger.as_mut() else {
            return;
        };
        let seconds = ms.min(STALL_MS) as f32 / 1000.0;
        let place = finger.place();
        let towards = |stick: &mut (f32, f32), part: f32| {
            stick.0 += (place.0 - stick.0) * part;
            stick.1 += (place.1 - stick.1) * part;
        };
        // it gets flat: up its pad for a moment, then towards the hand. So far the stick goes with
        // it. Sideways and farther is a push, and counts at once
        let stick = finger.stick.1;
        if let Some(pressed) = finger.pressed {
            if place.1 < finger.landed - n.dead {
                // towards the hand before a finger gets flat: it pulls, and nothing rolls
                (finger.pressed, finger.rolls) = (None, 0);
            } else if at.saturating_sub(pressed) >= n.doubt_ms {
                finger.pressed = None;
            }
        }
        // while nobody knows, only back to where it landed: that is no pull yet
        let low = match finger.pressed {
            Some(_) => finger.landed,
            None => finger.landed - n.roll,
        };
        if at < finger.rolls && place.1 < stick {
            finger.stick.1 = place.1.max(low).min(stick);
        } else if at < finger.rises && place.1 > stick {
            finger.stick.1 = place.1.min(finger.landed + n.rise).max(stick);
        }
        if finger.stick.1 != stick {
            // the stick came nearer: that is not the finger that came back
            finger.peak = finger.peak.min(far(place, finger.stick));
        }
        // what is left of the way, after what the finger came back
        let mut left = f32::MAX;
        finger.comes_back(at, n.rest_ms);
        let way = far(place, finger.stick);
        if way <= n.dead {
            // the pointer stands: the stick comes to where the finger rests
            let part = (ms as f32 / n.rest_ms.max(1) as f32).min(1.0);
            towards(&mut finger.stick, part);
            (finger.peak, finger.led) = (far(place, finger.stick), 0.0);
        } else {
            // it pushes: where the stick stood before that counts no more
            finger.home = None;
            finger.peak = finger.peak.max(way);
            // the finger came back by so much, and the stick came towards it
            let came = (finger.peak - way - n.still).max(0.0);
            left = way - n.back * came;
            if came > 0.0 && n.back > 0.0 && left <= n.dead {
                // it let go: the stick stands where the finger is, and the pointer stands at
                // once, as for a finger in the air. It is on its target now
                (self.speed, self.rest) = ((0.0, 0.0), (0.0, 0.0));
                let stood = finger.stick;
                finger.home = Some(Home {
                    place: stood,
                    near: way,
                    since: at,
                });
                finger.here();
            }
        }
        let out = (place.0 - finger.stick.0, place.1 - finger.stick.1);
        let way = out.0.hypot(out.1);
        let left = left.min(way);
        let left = if way > 0.0 {
            (left / way).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (out, way) = ((out.0 * left, out.1 * left), way * left);
        // how much of the way from `dead` to `full`
        let part = |way: f32| ((way - n.dead) / (n.full - n.dead).max(0.001)).clamp(0.0, 1.0);
        if let Some((_, used)) = self.scroll.as_mut() {
            if self.keys[SCROLL].went.is_some() {
                // no finger on the scroll pad: nobody knows yet if it comes again. Nothing turns
                return;
            }
            let high = part(out.1.abs());
            self.turn += n.wheel * high.powf(n.wheel_curve) * out.1.signum() * seconds;
            let steps = self.turn.trunc();
            self.turn -= steps;
            // the wheel turned, or the stick was pushed for sure, also sideways, where nothing
            // turns: that was no click. A hand that only shakes as it presses the pad is one
            *used |= steps != 0.0 || part(way) > USED;
            if steps != 0.0 {
                said.say(Out::Wheel(steps as i32));
            }
            return;
        }
        let pace = n.top * part(way).powf(n.curve);
        let want = if way > 0.0 {
            (out.0 / way * pace, out.1 / way * pace)
        } else {
            (0.0, 0.0)
        };
        if pace > finger.led {
            // it pushes on: the pointer is ahead by its way of `lead_ms`, for what is new of the speed
            let ahead = (pace - finger.led) / pace * n.lead_ms.max(0.0) / 1000.0;
            self.rest.0 += want.0 * ahead;
            self.rest.1 += want.1 * ahead;
            finger.led = pace;
        }
        let blend = 1.0 - (-(ms.min(STALL_MS) as f32) / n.smooth_ms.max(0.001)).exp();
        self.speed.0 += (want.0 - self.speed.0) * blend;
        self.speed.1 += (want.1 - self.speed.1) * blend;
        self.rest.0 += self.speed.0 * seconds;
        self.rest.1 += self.speed.1 * seconds;
        let (dx, dy) = (self.rest.0.trunc(), self.rest.1.trunc());
        self.rest = (self.rest.0 - dx, self.rest.1 - dy);
        if dx != 0.0 || dy != 0.0 {
            said.say(Out::Move {
                dx: dx as i32,
                dy: dy as i32,
            });
        }
    }
}
