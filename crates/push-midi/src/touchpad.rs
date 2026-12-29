//! A region of the pads as a touchpad: what its pads say, as moves of a pointer and taps.
//!
//! The pads always tell which pad a finger is on. If they also tell where on the pad it is (pitch
//! bend sideways and controller 74 up and down, each finger on a channel of its own, as MPE does),
//! the pointer follows the finger. If not, it moves one step each time the finger goes over to the
//! pad beside it.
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
    /// Controller 74, 0 to 127: the finger of this channel moved up or down.
    Slide { channel: u8, value: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Out {
    /// In pixels. `dy` above 0 is up on the pads, away from the player.
    Move {
        dx: i32,
        dy: i32,
    },
    Tap,
}

/// All of them are first guesses, until the pads of a Push were recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Numbers {
    /// Pixels for the way from one pad to the next.
    pub pad: i32,
    /// So far a finger may wander around the place where it landed before the pointer follows.
    /// A tap never moves the pointer.
    pub still: i32,
    /// A touch that stayed still is a tap if it was not longer than this, in milliseconds.
    pub tap_ms: u64,
    /// A finger that lands on the pad beside the one it left, not later than this, is still the
    /// same move. A tap waits this long, so that a quick slide over pads never clicks.
    pub join_ms: u64,
    /// Pitch bend for the way from one pad to the next.
    pub bend: i32,
    /// Controller 74 for the way from the bottom of a pad to its top.
    pub slide: i32,
}

impl Default for Numbers {
    fn default() -> Self {
        Numbers {
            pad: 120,
            still: 6,
            tap_ms: 200,
            join_ms: 80,
            bend: 170,
            slide: 127,
        }
    }
}

/// The finger on the region.
#[derive(Clone, Copy, Debug)]
struct Finger {
    note: u8,
    channel: u8,
    since: u64,
    /// Where it is on its pad, in pixels. None: the pads did not say yet.
    place: [Option<i32>; 2],
    /// What it moved while it was still.
    wander: [i32; 2],
    /// The pointer follows it. Else it can still be a tap.
    moves: bool,
}

/// The finger that went up last.
#[derive(Clone, Copy, Debug)]
struct Gone {
    note: u8,
    at: u64,
    /// The pads said where it was, sideways and up.
    placed: [bool; 2],
    /// It was a tap, if no finger lands beside it in time.
    tap: bool,
}

pub struct Touchpad {
    column: u8,
    row: u8,
    width: u8,
    height: u8,
    numbers: Numbers,
    finger: Option<Finger>,
    gone: Option<Gone>,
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
    pub fn hear(&mut self, at: u64, pad: Pad) -> Option<Out> {
        match pad {
            Pad::Press { note, channel } if self.has(note) => self.press(at, note, channel),
            Pad::Release { note } => self.release(at, note),
            Pad::Bend { channel, value } => self.placed(0, channel, value, self.numbers.bend),
            Pad::Slide { channel, value } => {
                self.placed(1, channel, i32::from(value), self.numbers.slide)
            }
            Pad::Press { .. } => None,
        }
    }

    /// Call it some times a second: a tap is known only when no finger landed beside it in time.
    pub fn tick(&mut self, at: u64) -> Option<Out> {
        let due = |g: &Gone| g.tap && at.saturating_sub(g.at) > self.numbers.join_ms;
        self.gone.take_if(|g| due(g)).map(|_| Out::Tap)
    }

    fn press(&mut self, at: u64, note: u8, channel: u8) -> Option<Out> {
        let new = |moves| Finger {
            note,
            channel,
            since: at,
            place: [None; 2],
            wander: [0; 2],
            moves,
        };
        // from where the finger comes over, and what the pads said about its place there
        let from = match (self.finger, self.gone) {
            (Some(f), _) => Some((f.note, f.place.map(|p| p.is_some()), true)),
            (None, Some(g)) if at.saturating_sub(g.at) <= self.numbers.join_ms => {
                Some((g.note, g.placed, false))
            }
            _ => None,
        };
        match from.and_then(|(old, placed, down)| Some((beside(old, note)?, placed, down))) {
            Some((step, placed, _)) => {
                // one move goes on. What the pads told about the place, the pointer has done already:
                // only the rest is a step
                (self.finger, self.gone) = (Some(new(true)), None);
                let part = |n: usize, steps: i32| match placed[n] {
                    true => 0,
                    false => steps * self.numbers.pad,
                };
                let (dx, dy) = (part(0, step.0), part(1, step.1));
                ((dx, dy) != (0, 0)).then_some(Out::Move { dx, dy })
            }
            // a second finger somewhere else
            None if self.finger.is_some_and(|f| f.note != note) => None,
            None => {
                self.finger = Some(new(false));
                // the tap before this one is sure now
                let tap = self.gone.take().is_some_and(|g| g.tap);
                tap.then_some(Out::Tap)
            }
        }
    }

    fn release(&mut self, at: u64, note: u8) -> Option<Out> {
        let finger = self.finger.take_if(|f| f.note == note)?;
        // a tap before this one that still waits: both count
        let before = self.gone.take().is_some_and(|g| g.tap);
        self.gone = Some(Gone {
            note,
            at,
            placed: finger.place.map(|p| p.is_some()),
            tap: !finger.moves && at.saturating_sub(finger.since) <= self.numbers.tap_ms,
        });
        before.then_some(Out::Tap)
    }

    /// The finger of this channel is at `value` on axis `n` (0: sideways), `whole` is one pad.
    fn placed(&mut self, n: usize, channel: u8, value: i32, whole: i32) -> Option<Out> {
        let (pad, still) = (self.numbers.pad, self.numbers.still);
        // channel 1 is the touch strip, and all pads at once without MPE: no place of one finger
        let finger = self
            .finger
            .as_mut()
            .filter(|f| f.channel == channel && channel != 0)?;
        let now = (i64::from(value) * i64::from(pad) / i64::from(whole.max(1))) as i32;
        // the first word about the place only says where the finger landed
        let moved = now - finger.place[n].replace(now)?;
        if moved == 0 {
            return None;
        }
        if finger.moves {
            let mut by = [0; 2];
            by[n] = moved;
            return Some(Out::Move {
                dx: by[0],
                dy: by[1],
            });
        }
        finger.wander[n] += moved;
        if finger.wander.iter().all(|w| w.abs() <= still) {
            return None;
        }
        finger.moves = true;
        let [dx, dy] = std::mem::take(&mut finger.wander);
        Some(Out::Move { dx, dy })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 4 x 4 pads at the bottom right: notes 40-43, 48-51, 56-59, 64-67.
    fn pad() -> Touchpad {
        Touchpad::new(4, 0, 4, 4, Numbers::default())
    }

    fn press(note: u8) -> Pad {
        Pad::Press { note, channel: 0 }
    }

    fn release(note: u8) -> Pad {
        Pad::Release { note }
    }

    fn moved(dx: i32, dy: i32) -> Option<Out> {
        Some(Out::Move { dx, dy })
    }

    /// Each one with its time. The answers that are not None.
    fn play(t: &mut Touchpad, all: &[(u64, Pad)]) -> Vec<Out> {
        all.iter().filter_map(|(at, p)| t.hear(*at, *p)).collect()
    }

    #[test]
    fn the_region_has_its_pads_only() {
        let t = pad();
        for note in [40, 43, 48, 64, 67] {
            assert!(t.has(note), "{note}");
        }
        for note in [36, 39, 44, 47, 68, 99, 35, 100, 0, 255] {
            assert!(!t.has(note), "{note}");
        }
    }

    #[test]
    fn a_tap_is_a_click_and_moves_nothing() {
        let mut t = pad();
        assert_eq!(play(&mut t, &[(0, press(40)), (100, release(40))]), []);
        assert!(!t.touched());
        // it waits until no finger can land beside it any more
        assert_eq!(t.tick(150), None);
        assert_eq!(t.tick(181), Some(Out::Tap));
        assert_eq!(t.tick(500), None, "only once");
    }

    #[test]
    fn a_long_touch_is_no_tap() {
        let mut t = pad();
        assert_eq!(play(&mut t, &[(0, press(40)), (201, release(40))]), []);
        assert_eq!(t.tick(1000), None);
    }

    #[test]
    fn two_taps_are_two_clicks() {
        let mut t = pad();
        // the second press comes before the first tap is due: it is sure then
        let got = play(
            &mut t,
            &[
                (0, press(40)),
                (60, release(40)),
                (100, press(40)),
                (160, release(40)),
            ],
        );
        assert_eq!(got, [Out::Tap]);
        assert_eq!(t.tick(300), Some(Out::Tap));
        // and a tap on a pad far away, before the first one is due
        let mut t = pad();
        let got = play(
            &mut t,
            &[(0, press(40)), (60, release(40)), (100, press(67))],
        );
        assert_eq!(got, [Out::Tap]);
    }

    #[test]
    fn over_to_the_pad_beside_it_is_one_step() {
        let mut t = pad();
        assert_eq!(t.hear(0, press(40)), None);
        // the next pad goes down before the first one goes up
        assert_eq!(t.hear(50, press(41)), moved(120, 0));
        assert_eq!(t.hear(60, release(40)), None);
        assert_eq!(t.hear(90, press(42)), moved(120, 0));
        assert_eq!(t.hear(100, release(41)), None);
        assert_eq!(t.hear(120, release(42)), None);
        assert_eq!(t.tick(1000), None, "a slide is no tap, however quick");
    }

    #[test]
    fn up_is_up_and_a_corner_is_both() {
        let mut t = pad();
        t.hear(0, press(40));
        assert_eq!(t.hear(10, press(48)), moved(0, 120));
        assert_eq!(t.hear(20, press(41)), moved(120, -120));
        assert_eq!(t.hear(30, press(40)), moved(-120, 0));
    }

    #[test]
    fn up_and_down_again_beside_it_is_one_move() {
        let mut t = pad();
        // the finger is light: each pad goes up before the next one goes down
        let got = play(
            &mut t,
            &[
                (0, press(40)),
                (30, release(40)),
                (60, press(41)),
                (90, release(41)),
            ],
        );
        assert_eq!(got, [Out::Move { dx: 120, dy: 0 }]);
        assert_eq!(t.tick(1000), None, "and no pad of it was a tap");
        // too late: a new touch, and the old one was a tap
        let mut t = pad();
        let got = play(
            &mut t,
            &[(0, press(40)), (30, release(40)), (111, press(41))],
        );
        assert_eq!(got, [Out::Tap]);
    }

    #[test]
    fn a_second_finger_somewhere_else_does_nothing() {
        let mut t = pad();
        t.hear(0, press(40));
        assert_eq!(
            t.hear(
                10,
                Pad::Press {
                    note: 67,
                    channel: 4
                }
            ),
            None
        );
        assert_eq!(
            t.hear(
                20,
                Pad::Bend {
                    channel: 4,
                    value: 900
                }
            ),
            None
        );
        assert_eq!(t.hear(30, release(67)), None);
        assert!(t.touched(), "the first finger is still the one");
        assert_eq!(t.hear(40, press(41)), moved(120, 0));
    }

    #[test]
    fn pads_outside_are_not_ours() {
        let mut t = pad();
        assert_eq!(t.hear(0, press(36)), None);
        assert!(!t.touched());
        assert_eq!(t.hear(10, release(36)), None);
        assert_eq!(t.tick(1000), None);
        // from our pad over to one outside: the finger left the region
        t.hear(2000, press(40));
        assert_eq!(t.hear(2010, press(39)), None);
    }

    // MPE: each finger on a channel of its own, with its place on the pad

    fn bend(value: i32) -> Pad {
        Pad::Bend { channel: 3, value }
    }

    fn slide(value: u8) -> Pad {
        Pad::Slide { channel: 3, value }
    }

    const DOWN: Pad = Pad::Press {
        note: 40,
        channel: 3,
    };

    #[test]
    fn the_pointer_follows_the_finger_on_its_pad() {
        let mut t = pad();
        // the first words say where the finger landed: nothing moves
        assert_eq!(play(&mut t, &[(0, DOWN), (1, bend(0)), (1, slide(64))]), []);
        // half a pad to the right is half of 120 pixels
        assert_eq!(t.hear(20, bend(85)), moved(60, 0));
        assert_eq!(t.hear(30, bend(170)), moved(60, 0));
        // 160 of 170 is 112 pixels of 120, cut and not rounded
        assert_eq!(t.hear(40, bend(160)), moved(-8, 0));
        // a quarter of a pad up
        assert_eq!(t.hear(50, slide(96)), moved(0, 30));
        assert_eq!(t.hear(60, release(40)), None);
        assert_eq!(t.tick(1000), None, "it moved: no tap");
    }

    #[test]
    fn a_finger_that_wanders_a_little_is_still_a_tap() {
        let mut t = pad();
        // 8 of 170 is 5 pixels, 6 of 127 is 5 pixels: inside of the still zone
        let got = play(
            &mut t,
            &[
                (0, DOWN),
                (1, bend(0)),
                (1, slide(60)),
                (20, bend(8)),
                (30, slide(66)),
                (90, release(40)),
            ],
        );
        assert_eq!(got, []);
        assert_eq!(t.tick(200), Some(Out::Tap));
    }

    #[test]
    fn what_a_finger_wandered_is_not_lost_when_it_goes() {
        let mut t = pad();
        play(&mut t, &[(0, DOWN), (1, bend(0)), (10, bend(8))]);
        // 5 pixels were kept back. With the next 5 it leaves the still zone: all 10 come
        assert_eq!(t.hear(20, bend(15)), moved(10, 0));
        assert_eq!(t.hear(30, bend(16)), moved(1, 0), "from now on each one");
    }

    #[test]
    fn bend_and_slide_before_the_press_move_nothing() {
        // MPE sends them just before the press, for the note that comes
        let mut t = pad();
        let got = play(
            &mut t,
            &[(0, bend(400)), (0, slide(100)), (1, DOWN), (5, bend(400))],
        );
        assert_eq!(got, []);
        assert_eq!(t.hear(9, bend(485)), moved(60, 0));
    }

    #[test]
    fn over_to_the_next_pad_is_no_step_when_the_pads_tell_the_place() {
        let mut t = pad();
        play(&mut t, &[(0, DOWN), (1, bend(0)), (1, slide(64))]);
        assert_eq!(t.hear(10, bend(85)), moved(60, 0));
        // the pointer has gone that way already. Up was told too: no step there either
        let next = Pad::Press {
            note: 49,
            channel: 5,
        };
        assert_eq!(t.hear(20, next), None);
        // sideways only: the step up still counts
        let mut t = pad();
        play(&mut t, &[(0, DOWN), (1, bend(0)), (10, bend(85))]);
        assert_eq!(t.hear(20, next), moved(0, 120));
    }

    #[test]
    fn the_touch_strip_and_other_fingers_are_no_finger_of_ours() {
        let mut t = pad();
        t.hear(0, DOWN);
        // channel 1: the strip. Another channel: a finger that plays
        for other in [0, 4] {
            let (first, then) = (
                Pad::Bend {
                    channel: other,
                    value: 0,
                },
                Pad::Bend {
                    channel: other,
                    value: 4000,
                },
            );
            assert_eq!(play(&mut t, &[(5, first), (9, then)]), []);
        }
        // without MPE all pads are on channel 1: the strip must not move the pointer
        let mut t = pad();
        t.hear(0, press(40));
        let all = [
            (
                1,
                Pad::Bend {
                    channel: 0,
                    value: 0,
                },
            ),
            (
                2,
                Pad::Bend {
                    channel: 0,
                    value: 4000,
                },
            ),
        ];
        assert_eq!(play(&mut t, &all), []);
    }

    #[test]
    fn numbers_that_are_nonsense_break_nothing() {
        let numbers = Numbers {
            pad: i32::MAX,
            bend: 0,
            slide: 0,
            still: 0,
            ..Numbers::default()
        };
        let mut t = Touchpad::new(0, 0, 8, 8, numbers);
        let all = [
            (0, DOWN),
            (1, bend(-8192)),
            (2, bend(8191)),
            (3, slide(127)),
            (4, release(40)),
        ];
        play(&mut t, &all);
        t.tick(u64::MAX);
        // time that goes back
        let mut t = pad();
        play(
            &mut t,
            &[(500, press(40)), (100, release(40)), (0, press(41))],
        );
        t.tick(0);
    }
}
