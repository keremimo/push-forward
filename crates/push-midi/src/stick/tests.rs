use super::*;

const NOTES: Notes = Notes {
    stick: 43,
    left: 42,
    right: 51,
    scroll: 50,
};
/// The numbers of most tests here: round ones, and they stay. The ones of the Push follow what a
/// hand says about them, and have their own tests at the end.
const PLAIN: Numbers = Numbers {
    bend: 171.0,
    slide: 127.0,
    band: 0.72,
    dead: 0.025,
    full: 0.20,
    top: 1200.0,
    curve: 2.0,
    firm: 40,
    doubt_ms: 30,
    settle_ms: 200,
    roll: 0.12,
    rise_ms: 60,
    rise: 0.06,
    still: 0.015,
    back: 3.0,
    rest_ms: 300,
    smooth_ms: 25.0,
    lead_ms: 0.0,
    press: 12,
    hold_ms: 40,
    wheel: 30.0,
    wheel_curve: 1.5,
    middle_ms: 500,
};
/// The channel of the finger on the stick.
const ONE: u8 = 3;
/// And of another finger.
const TWO: u8 = 6;

struct Play {
    stick: Stick,
    at: u64,
    /// All that came, with its time.
    outs: Vec<(u64, Out)>,
}

impl Play {
    fn new() -> Play {
        Play::with(PLAIN)
    }

    fn with(numbers: Numbers) -> Play {
        Play {
            stick: Stick::new(NOTES, numbers),
            at: 0,
            outs: Vec::new(),
        }
    }

    /// With the numbers of the Push.
    fn with_notes(notes: Notes) -> Play {
        Play {
            stick: Stick::new(notes, Numbers::default()),
            at: 0,
            outs: Vec::new(),
        }
    }

    fn keep(&mut self, outs: Outs) {
        let at = self.at;
        self.outs
            .extend(outs.into_iter().flatten().map(|out| (at, out)));
    }

    /// Time goes on to `at`, with a call for each picture.
    fn to(&mut self, at: u64) {
        while self.at < at {
            self.at = (self.at + 16).min(at);
            let outs = self.stick.tick(self.at);
            self.keep(outs);
        }
    }

    fn hear(&mut self, pad: Pad) {
        let outs = self.stick.hear(self.at, pad);
        self.keep(outs);
    }

    /// A finger lands, as the Push says it: its place on the pad, then the note.
    fn land(&mut self, note: u8, channel: u8, slide: u8, velocity: u8) {
        self.hear(Pad::Slide {
            channel,
            value: slide,
        });
        self.hear(Pad::Press {
            note,
            channel,
            velocity,
        });
    }

    fn lift(&mut self, note: u8) {
        self.hear(Pad::Release { note });
    }

    fn bend(&mut self, channel: u8, value: i32) {
        self.hear(Pad::Bend { channel, value });
    }

    fn slide(&mut self, channel: u8, value: u8) {
        self.hear(Pad::Slide { channel, value });
    }

    fn force(&mut self, channel: u8, value: u8) {
        self.hear(Pad::Force {
            channel,
            note: None,
            value,
        });
    }

    /// The finger of the stick goes to this bend and this controller 74 in `ms`, in steps as a pad
    /// says them.
    fn glide(&mut self, from: (i32, u8), to: (i32, u8), ms: u64) {
        let steps = (ms / 8).max(1);
        let start = self.at;
        for step in 1..=steps {
            self.to(start + ms * step / steps);
            let part = |a: i32, b: i32| a + (b - a) * step as i32 / steps as i32;
            self.bend(ONE, part(from.0, to.0));
            self.slide(ONE, part(from.1.into(), to.1.into()) as u8);
        }
    }

    /// The way of the pointer after `from`, until `to`.
    fn went(&self, from: u64, to: u64) -> (i32, i32) {
        let in_time = self.outs.iter().filter(|(at, _)| *at > from && *at <= to);
        in_time.fold((0, 0), |sum, (_, out)| match out {
            Out::Move { dx, dy } => (sum.0 + dx, sum.1 + dy),
            _ => sum,
        })
    }

    /// All but the ways.
    fn buttons(&self) -> Vec<Out> {
        let all = self.outs.iter().map(|(_, out)| *out);
        all.filter(|out| !matches!(out, Out::Move { .. })).collect()
    }

    fn moved(&self) -> bool {
        self.outs
            .iter()
            .any(|(_, out)| matches!(out, Out::Move { .. }))
    }
}

/// A finger on the middle of the stick, at rest.
fn rested() -> Play {
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 40);
    p.to(300);
    p
}

#[test]
fn a_finger_that_rests_moves_nothing() {
    let mut p = rested();
    // it trembles, as a finger does
    for (i, at) in (300..4000).step_by(70).enumerate() {
        p.to(at);
        p.bend(ONE, [1, -1, 0, 1, -1][i % 5]);
        p.slide(ONE, [64, 65, 63, 64, 65][i % 3]);
    }
    p.to(4200);
    assert_eq!(p.outs, vec![]);
}

#[test]
fn as_far_as_the_finger_is_from_the_stick_so_fast_the_pointer_goes() {
    let mut p = rested();
    // 3 mm to the right, and it stays there: the pointer goes on, evenly
    p.bend(ONE, 18);
    p.to(1300);
    let (dx, dy) = p.went(300, 1300);
    assert!((235..=255).contains(&dx), "{dx}");
    assert_eq!(dy, 0);
    let halves = (p.went(500, 900).0, p.went(900, 1300).0);
    assert!((halves.0 - halves.1).abs() <= 2, "{halves:?}");
    // each picture has its step: nothing comes in bursts
    let steps: Vec<u64> = p.outs.iter().map(|(at, _)| *at).collect();
    assert!(steps.windows(2).all(|w| w[1] - w[0] <= 32), "{steps:?}");
    // farther out is faster, and all the way out it is as fast as it gets
    p.bend(ONE, 36);
    p.to(2300);
    let fast = p.went(1300, 2300).0;
    assert!((1150..=1200).contains(&fast), "{fast}");
    p.bend(ONE, 60);
    p.to(3300);
    let most = p.went(2300, 3300).0;
    assert!((1190..=1205).contains(&most), "{most}");
}

#[test]
fn near_the_stick_the_pointer_is_slow_enough_for_small_things() {
    let mut p = rested();
    // a millimetre and a half
    p.bend(ONE, 9);
    p.to(1300);
    let dx = p.went(300, 1300).0;
    assert!((20..=40).contains(&dx), "{dx}");
}

#[test]
fn the_pointer_stands_as_soon_as_the_finger_is_in_the_air() {
    let mut p = rested();
    p.bend(ONE, 30);
    p.to(1000);
    assert!(p.went(300, 1000).0 > 300);
    p.lift(NOTES.stick);
    p.to(2000);
    assert_eq!(p.went(1000, 2000), (0, 0));
    // and a finger that comes again starts a new stick where it lands: the old way is forgotten
    p.land(NOTES.stick, ONE, 20, 40);
    p.to(3000);
    assert_eq!(p.went(1000, 3000), (0, 0));
}

#[test]
fn all_ways_and_both_at_once() {
    for (bend, slide, right, up) in [
        (-18, 64, -1, 0),
        (0, 77, 0, 1),
        (0, 51, 0, -1),
        (13, 77, 1, 1),
        (-13, 51, -1, -1),
    ] {
        let mut p = rested();
        p.glide((0, 64), (bend, slide), 60);
        p.to(1400);
        let (dx, dy) = p.went(300, 1400);
        assert_eq!((dx.signum(), dy.signum()), (right, up), "{bend} {slide}");
        // as far up as sideways: as fast up as sideways
        if right != 0 && up != 0 {
            let (wide, high) = (dx.abs() as f32, dy.abs() as f32);
            assert!((wide / high - 1.0).abs() < 0.2, "{dx} {dy}");
        }
    }
}

#[test]
fn a_finger_that_rolls_as_it_lands_moves_nothing() {
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 66);
    // as recorded from a firm finger: it presses at once, lies still for 57 ms, and then goes 13 of
    // controller 74 in 82 ms
    p.to(14);
    p.force(ONE, 60);
    p.to(57);
    p.glide((0, 64), (0, 51), 82);
    p.to(2000);
    assert_eq!(p.outs, vec![]);
    // and from where it lies then, the stick is as any
    p.bend(ONE, 18);
    p.to(3000);
    let dx = p.went(2000, 3000).0;
    assert!((235..=255).contains(&dx), "{dx}");
}

#[test]
fn a_finger_that_pushes_at_once_is_not_taken_for_a_roll() {
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 40);
    p.to(45);
    p.glide((0, 64), (36, 64), 75);
    p.to(250);
    let dx = p.went(0, 250).0;
    assert!(dx > 30, "{dx}");
}

#[test]
fn a_finger_that_pushes_as_it_lands_moves_the_pointer_at_once() {
    // 3 mm in 150 ms, from the moment it lands: no faster than a finger rolls. This push was
    // taken for a roll once, all of it, and the pointer stood
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 40);
    p.glide((0, 64), (18, 64), 150);
    let (dx, dy) = p.went(0, 150);
    assert!(dx >= 4 && dy == 0, "{dx} {dy}");
    // and it goes on as from a finger that rested first
    p.to(1150);
    let dx = p.went(150, 1150).0;
    assert!((235..=255).contains(&dx), "{dx}");
}

#[test]
fn what_a_landing_finger_does_up_and_down_its_pad_moves_nothing() {
    // as recorded from taps: up 7 steps of controller 74 in 25 ms. And then down as it gets flat,
    // which only a finger does that presses
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 74, 53);
    for (at, slide) in [(6, 76), (13, 77), (19, 79), (25, 81)] {
        p.to(at);
        p.slide(ONE, slide);
        p.force(ONE, 20 + 2 * at as u8);
    }
    p.glide((0, 81), (0, 62), 110);
    p.to(2000);
    assert_eq!(p.outs, vec![]);
    // sideways it counts all the time, also while it rolls
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 60);
    p.force(ONE, 82);
    p.glide((0, 64), (24, 52), 120);
    let (dx, dy) = p.went(0, 120);
    assert!(dx >= 4 && dy == 0, "{dx} {dy}");
}

#[test]
fn farther_than_a_finger_rolls_is_a_push() {
    // down the pad as it lands, 6 mm: the first 3.4 mm can be a roll, the rest is meant
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 90, 40);
    p.glide((0, 90), (0, 52), 150);
    p.to(190);
    let (dx, dy) = p.went(0, 190);
    assert!(dx == 0 && dy < -3, "{dx} {dy}");
    // up the pad: after the first moment it is a push at once
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 40, 40);
    p.to(70);
    p.glide((0, 40), (0, 70), 100);
    let (dx, dy) = p.went(0, 190);
    assert!(dx == 0 && dy > 3, "{dx} {dy}");
}

#[test]
fn the_pointer_is_ahead_while_the_finger_pushes_on() {
    let with = |lead_ms: f32| {
        let mut p = Play::with(Numbers { lead_ms, ..PLAIN });
        p.land(NOTES.stick, ONE, 64, 40);
        p.to(300);
        p.glide((0, 64), (18, 64), 60);
        let soon = p.went(300, 360).0;
        p.to(1300);
        let held = p.went(360, 1300).0;
        // back a little, not enough to let go, and out to the same place again: nothing more
        p.glide((18, 64), (16, 64), 40);
        p.glide((16, 64), (18, 64), 40);
        p.to(2380);
        (soon, held, p.went(1380, 2380).0)
    };
    let (trails, leads) = (with(0.0), with(50.0));
    // 250 pixels a second out there: 50 ms of that is 12 pixels
    let ahead = leads.0 - trails.0;
    assert!((10..=14).contains(&ahead), "{trails:?} {leads:?}");
    // a finger that stays is as fast as without, and so is one that comes again to where it was
    assert!((leads.1 - trails.1).abs() <= 1, "{trails:?} {leads:?}");
    assert!((leads.2 - trails.2).abs() <= 1, "{trails:?} {leads:?}");
}

#[test]
fn a_finger_that_lets_go_a_little_stops_the_pointer() {
    let mut p = rested();
    p.glide((0, 64), (30, 64), 80);
    p.to(1000);
    assert!(p.went(300, 1000).0 > 300);
    // it comes back a third of its way, and stays there: far from where it landed
    p.glide((30, 64), (20, 64), 60);
    p.to(1150);
    let after = p.went(1150, 3000);
    p.to(3000);
    assert_eq!(p.went(1150, 3000), after);
    assert_eq!(after, (0, 0));
    // the stick is where the finger is now: on from there is on again, and back is back
    p.glide((20, 64), (38, 64), 60);
    p.to(4000);
    let on = p.went(3000, 4000).0;
    assert!((200..=260).contains(&on), "{on}");
    // the other way: first the pointer stands, then it comes back
    p.glide((38, 64), (-10, 64), 200);
    p.to(5200);
    let back = p.went(4300, 5200).0;
    assert!(back < -300, "{back}");
}

#[test]
fn a_finger_that_snaps_back_takes_the_pointer_nowhere() {
    // as a hand does that knows a stick with a spring: out, and all the way back, fast or slowly
    for ms in [60, 100, 250, 600] {
        let mut p = rested();
        p.glide((0, 64), (34, 77), 80);
        p.to(1000);
        assert!(p.went(300, 1000).0 > 400);
        p.glide((34, 77), (0, 64), ms);
        let back = p.at;
        p.to(back + 3000);
        // it stood before the finger was half the way back, and it never went back
        assert_eq!(p.went(1000 + ms / 2, back + 3000), (0, 0), "{ms}");
        let never =
            |(_, out): &(u64, Out)| !matches!(out, Out::Move { dx, dy } if *dx < 0 || *dy < 0);
        assert!(p.outs.iter().all(never), "{ms}");
        // a little too far back is nothing either: half a millimetre past where it began
        p.glide((0, 64), (-3, 62), 40);
        p.to(p.at + 2000);
        assert_eq!(p.went(back, p.at), (0, 0), "{ms}");
    }
}

#[test]
fn past_where_the_stick_stood_the_pointer_goes_the_other_way() {
    let mut p = rested();
    p.glide((0, 64), (30, 64), 80);
    p.to(1000);
    let right = p.went(600, 1000).0;
    // one move to the other side, without a rest: as far out there, as fast there
    p.glide((30, 64), (-30, 64), 200);
    p.to(1800);
    let left = p.went(1400, 1800).0;
    assert!(
        right > 300 && (right + left).abs() <= right / 10,
        "{right} {left}"
    );
    // and from the moment it let go until it was back where the stick stood, the pointer stood
    assert_eq!(p.went(1040, 1100), (0, 0));
}

#[test]
fn a_finger_that_rested_has_a_new_place() {
    let mut p = rested();
    p.glide((0, 64), (30, 64), 80);
    p.to(1000);
    p.glide((30, 64), (20, 64), 60);
    // it rests there. Where the stick stood before is forgotten: back from here is back at once
    p.to(2500);
    let from = p.at;
    p.glide((20, 64), (2, 64), 60);
    p.to(from + 1060);
    let dx = p.went(from + 60, from + 1060).0;
    assert!((-255..=-235).contains(&dx), "{dx}");
}

#[test]
fn a_finger_that_comes_back_only_a_little_makes_the_pointer_slower() {
    let mut p = rested();
    p.glide((0, 64), (30, 64), 80);
    p.to(1000);
    let fast = p.went(600, 1000).0;
    p.glide((30, 64), (26, 64), 40);
    p.to(1100);
    let slow = p.went(1100, 1500).0;
    p.to(1500);
    let slow = p.went(1100, 1500).0 - slow;
    assert!(slow > 20 && slow * 2 < fast, "{slow} {fast}");
    // and out again is fast again
    p.glide((26, 64), (30, 64), 40);
    p.to(1600);
    p.to(2000);
    let again = p.went(1600, 2000).0;
    assert!((again - fast).abs() <= fast / 10, "{again} {fast}");
}

#[test]
fn with_a_spring_the_stick_stays_where_the_finger_landed() {
    let numbers = Numbers { back: 0.0, ..PLAIN };
    let mut p = Play::with(numbers);
    p.land(NOTES.stick, ONE, 64, 40);
    p.to(300);
    p.bend(ONE, 30);
    p.to(1000);
    // half the way back: slower, but on
    p.bend(ONE, 15);
    p.to(1100);
    p.to(2000);
    let half = p.went(1100, 2000).0;
    assert!((120..=180).contains(&half), "{half}");
    // only at its place the pointer stands
    p.bend(ONE, 0);
    p.to(2100);
    p.to(3000);
    assert_eq!(p.went(2100, 3000), (0, 0));
}

#[test]
fn the_stick_comes_to_a_finger_that_rests_where_the_pointer_stands() {
    let mut p = rested();
    // half a millimetre away, in many small steps, each with a rest
    for bend in [3, 6, 9, 12] {
        p.bend(ONE, bend);
        p.to(p.at + 600);
    }
    p.to(p.at + 2000);
    assert_eq!(p.outs, vec![]);
    // 3 mm from there is 3 mm
    p.bend(ONE, 30);
    let from = p.at;
    p.to(from + 1000);
    let dx = p.went(from, from + 1000).0;
    assert!((235..=255).contains(&dx), "{dx}");
}

#[test]
fn a_pad_holds_its_button_while_a_finger_presses_it() {
    for (note, button) in [(NOTES.left, Button::Left), (NOTES.right, Button::Right)] {
        let mut p = Play::new();
        p.to(100);
        p.land(note, TWO, 60, 50);
        assert_eq!(p.buttons(), [Out::Down(button)]);
        p.to(900);
        assert_eq!(p.buttons(), [Out::Down(button)]);
        p.lift(note);
        p.to(1000);
        assert_eq!(p.buttons(), [Out::Down(button), Out::Up(button)]);
        assert!(!p.moved());
    }
}

#[test]
fn skin_that_only_lies_on_a_pad_presses_nothing() {
    let mut p = Play::new();
    p.to(100);
    p.land(NOTES.left, TWO, 60, 1);
    p.force(TWO, 4);
    p.to(600);
    assert_eq!(p.buttons(), []);
    // until it presses
    p.force(TWO, 20);
    assert_eq!(p.buttons(), [Out::Down(Button::Left)]);
    // lighter again is still down: a drag is not dropped by a finger that gets tired
    p.force(TWO, 0);
    p.to(900);
    assert_eq!(p.buttons(), [Out::Down(Button::Left)]);
    p.lift(NOTES.left);
    p.to(1000);
    assert_eq!(
        p.buttons(),
        [Out::Down(Button::Left), Out::Up(Button::Left)]
    );
    // pressure of another finger is not of this pad
    p.land(NOTES.left, TWO, 60, 1);
    p.force(ONE, 90);
    p.to(1200);
    assert_eq!(p.buttons().len(), 2);
}

#[test]
fn a_pad_that_loses_its_finger_for_a_moment_keeps_its_button() {
    let mut p = Play::new();
    p.to(100);
    p.land(NOTES.left, TWO, 60, 50);
    p.to(500);
    p.lift(NOTES.left);
    p.to(520);
    p.land(NOTES.left, 9, 60, 1);
    p.to(800);
    assert_eq!(p.buttons(), [Out::Down(Button::Left)]);
    p.lift(NOTES.left);
    p.to(830);
    assert_eq!(p.buttons(), [Out::Down(Button::Left)]);
    p.to(900);
    assert_eq!(
        p.buttons(),
        [Out::Down(Button::Left), Out::Up(Button::Left)]
    );
}

#[test]
fn a_finger_that_slides_off_the_stick_presses_nothing() {
    let mut p = rested();
    p.glide((0, 64), (-70, 64), 150);
    let left = p.at;
    // the stick goes and the pad beside it comes, in the same millisecond, on the same channel
    p.lift(NOTES.stick);
    p.land(NOTES.left, ONE, 64, 45);
    p.force(ONE, 100);
    p.to(left + 600);
    assert_eq!(p.buttons(), []);
    // and off the stick is off the stick: the pointer stands
    assert_eq!(p.went(left, left + 600), (0, 0));
    p.lift(NOTES.left);
    p.to(left + 700);
    assert_eq!(p.buttons(), []);
    // the next finger there presses, as any
    p.land(NOTES.left, TWO, 64, 45);
    assert_eq!(p.buttons(), [Out::Down(Button::Left)]);
}

#[test]
fn a_light_finger_that_slides_off_the_stick_presses_nothing() {
    let mut p = rested();
    p.glide((0, 64), (0, 127), 150);
    p.lift(NOTES.stick);
    // it lost the pads on the way: later, on another channel
    p.to(p.at + 40);
    p.land(NOTES.right, 9, 0, 1);
    p.force(9, 60);
    p.to(p.at + 300);
    assert_eq!(p.buttons(), []);
    p.lift(NOTES.right);
    p.to(p.at + 100);
    assert_eq!(p.buttons(), []);
}

#[test]
fn a_finger_that_slides_from_one_button_onto_the_next_presses_only_the_first() {
    let click = [Out::Down(Button::Left), Out::Up(Button::Left)];
    let mut p = rested();
    p.land(NOTES.left, TWO, 100, 60);
    p.to(600);
    // up, onto the scroll pad: no wheel, and no click of the middle button when it goes
    p.lift(NOTES.left);
    p.land(NOTES.scroll, TWO, 0, 70);
    p.force(TWO, 120);
    p.to(700);
    assert!(!p.stick.scrolls());
    p.lift(NOTES.scroll);
    p.to(1000);
    assert_eq!(p.buttons(), click);
    // and a finger that plays, and slides onto a button from a pad of Live
    p.land(41, TWO, 64, 90);
    p.to(1200);
    p.lift(41);
    p.land(NOTES.left, TWO, 64, 60);
    p.force(TWO, 120);
    p.to(1400);
    p.lift(NOTES.left);
    p.to(1600);
    assert_eq!(p.buttons(), click);
}

#[test]
fn another_finger_clicks_right_after_the_stick_was_let_go() {
    let mut p = rested();
    p.bend(ONE, 30);
    p.to(800);
    p.lift(NOTES.stick);
    p.to(810);
    p.land(NOTES.left, TWO, 64, 60);
    assert_eq!(p.buttons(), [Out::Down(Button::Left)]);
}

#[test]
fn a_click_with_the_finger_on_the_stick_is_where_the_pointer_stands() {
    let mut p = rested();
    p.glide((0, 64), (24, 64), 60);
    p.to(900);
    p.glide((24, 64), (14, 64), 60);
    p.to(1200);
    let before = p.outs.len();
    // the finger stays on the stick, another one clicks
    p.land(NOTES.left, TWO, 60, 50);
    p.to(1300);
    p.lift(NOTES.left);
    p.to(1500);
    assert_eq!(
        p.outs[before..]
            .iter()
            .map(|(_, out)| *out)
            .collect::<Vec<_>>(),
        [Out::Down(Button::Left), Out::Up(Button::Left)]
    );
}

#[test]
fn the_left_pad_and_the_stick_drag() {
    let mut p = rested();
    p.land(NOTES.left, TWO, 60, 50);
    p.to(400);
    p.bend(ONE, 18);
    p.to(1000);
    p.lift(NOTES.left);
    p.to(1100);
    let all: Vec<Out> = p.outs.iter().map(|(_, out)| *out).collect();
    assert_eq!(all.first(), Some(&Out::Down(Button::Left)));
    let up = all.iter().position(|out| *out == Out::Up(Button::Left));
    let up = up.expect("the button goes up");
    assert!(up > 10, "ways while it is held: {up}");
    assert!(all[1..up].iter().all(|out| matches!(out, Out::Move { .. })));
}

#[test]
fn the_scroll_pad_makes_the_stick_the_wheel() {
    let mut p = rested();
    p.land(NOTES.scroll, TWO, 60, 50);
    assert!(p.stick.scrolls());
    p.to(400);
    // up
    p.slide(ONE, 82);
    p.to(1400);
    let wheel = |p: &Play| -> i32 {
        let all = p.buttons().into_iter();
        all.map(|out| match out {
            Out::Wheel(steps) => steps,
            other => panic!("{other:?}"),
        })
        .sum()
    };
    let up = wheel(&p);
    assert!((7..=10).contains(&up), "{up}");
    // the pointer stands while the wheel turns
    assert!(!p.moved());
    // farther is faster, and down is down
    p.slide(ONE, 30);
    p.to(2400);
    let down = wheel(&p) - up;
    assert!(down < -15, "{down}");
    // let go: no click of the middle button, the stick was used. And the stick is the stick again
    p.lift(NOTES.scroll);
    p.to(2500);
    assert!(!p.stick.scrolls());
    assert_eq!(wheel(&p), up + down);
    // the finger is still down from where it was, but the pointer does not run: the stick stands
    // where the finger is now
    p.to(3000);
    assert!(!p.moved());
    p.slide(ONE, 12);
    p.to(4000);
    let dy = p.went(3000, 4000).1;
    assert!((-255..=-225).contains(&dy), "{dy}");
}

#[test]
fn the_wheel_starts_where_the_finger_is() {
    let mut p = rested();
    // the pointer goes up and to the right
    p.glide((0, 64), (18, 82), 60);
    p.to(1000);
    assert!(p.went(400, 1000).1 > 50);
    // the scroll pad comes: the pointer stands, and the wheel does not turn by what the pointer
    // was told
    p.land(NOTES.scroll, TWO, 60, 50);
    let before = p.outs.len();
    p.to(2000);
    assert_eq!(p.outs.len(), before);
    // it turns by what the finger says from now on
    p.slide(ONE, 100);
    p.to(3000);
    let turned: Vec<Out> = p.outs[before..].iter().map(|(_, out)| *out).collect();
    assert!(!turned.is_empty(), "the wheel turns");
    assert!(
        turned
            .iter()
            .all(|out| matches!(out, Out::Wheel(steps) if *steps > 0)),
        "{turned:?}"
    );
}

#[test]
fn a_short_press_of_the_scroll_pad_alone_is_the_middle_button() {
    let click = [Out::Down(Button::Middle), Out::Up(Button::Middle)];
    let mut p = rested();
    p.land(NOTES.scroll, TWO, 60, 50);
    p.to(450);
    assert_eq!(p.buttons(), []);
    p.lift(NOTES.scroll);
    p.to(600);
    assert_eq!(p.buttons(), click);
    // a long one is none
    p.land(NOTES.scroll, TWO, 60, 50);
    p.to(1400);
    p.lift(NOTES.scroll);
    p.to(1600);
    assert_eq!(p.buttons(), click);
    // and none with the stick sideways: that was meant for the wheel
    p.land(NOTES.scroll, TWO, 60, 50);
    p.bend(ONE, 20);
    p.to(1700);
    p.lift(NOTES.scroll);
    p.to(1900);
    assert_eq!(p.buttons(), click);
    // a hand that shakes a millimetre as it presses the pad still clicks
    let mut p = rested();
    p.land(NOTES.scroll, TWO, 60, 50);
    p.glide((0, 64), (5, 70), 40);
    p.to(480);
    p.lift(NOTES.scroll);
    p.to(700);
    assert_eq!(p.buttons(), click);
    // while the pointer goes too: the click is where the pointer stands then
    let mut p = rested();
    p.bend(ONE, 30);
    p.to(900);
    p.land(NOTES.scroll, TWO, 60, 50);
    let from = p.at;
    p.to(1000);
    p.lift(NOTES.scroll);
    p.to(1500);
    assert_eq!(p.buttons(), click);
    assert_eq!(p.went(from, 1500), (0, 0));
}

#[test]
fn a_pad_that_is_not_ours_says_nothing() {
    let mut p = Play::new();
    assert!(p.stick.has(43) && p.stick.has(42) && p.stick.has(51) && p.stick.has(50));
    assert!(!p.stick.has(44) && !p.stick.has(36));
    p.to(100);
    p.land(60, ONE, 64, 90);
    p.bend(ONE, 500);
    p.slide(ONE, 127);
    p.force(ONE, 127);
    p.to(1000);
    p.lift(60);
    p.to(1200);
    assert_eq!(p.outs, vec![]);
    assert!(!p.stick.touched());
}

#[test]
fn a_finger_that_loses_the_stick_for_a_moment_goes_on() {
    let mut p = rested();
    p.bend(ONE, 18);
    p.to(800);
    p.lift(NOTES.stick);
    p.to(830);
    // the same finger: it counts sideways from 0 again
    p.land(NOTES.stick, 9, 64, 1);
    p.to(2000);
    let dx = p.went(1000, 2000).0;
    assert!((235..=255).contains(&dx), "{dx}");
}

/// A recording of the pads of a real Push 3: lines of milliseconds and the bytes of the message.
fn recording(text: &str) -> Vec<(u64, Pad)> {
    let read = |line: &str| {
        let (at, hex) = line.split_once(' ')?;
        let byte = |n: usize| u8::from_str_radix(hex.get(2 * n..2 * n + 2)?, 16).ok();
        let (channel, one) = (byte(0)? & 15, byte(1)?);
        let pad = match (byte(0)? & 0xf0, byte(2)) {
            (0x90, Some(velocity @ 1..)) => Pad::Press {
                note: one,
                channel,
                velocity,
            },
            (0x80 | 0x90, _) => Pad::Release { note: one },
            (0xe0, Some(high)) => Pad::Bend {
                channel,
                value: (i32::from(one) | i32::from(high) << 7) - 8192,
            },
            (0xb0, Some(value)) if one == 74 => Pad::Slide { channel, value },
            (0xd0, _) => Pad::Force {
                channel,
                note: None,
                value: one,
            },
            _ => return None,
        };
        Some((at.parse().ok()?, pad))
    };
    text.lines().filter_map(read).collect()
}

/// The owner's hand on pad 50, recorded: five taps from 32.6 s on, each 35 to 56 ms long, and from
/// 39.06 s a firm press. That finger rolls 14 of controller 74 as it lands, lies still for a third
/// of a second, goes up the pad and then to the left, and leaves the pad at 40.32 s.
fn hand(notes: Notes) -> Play {
    let all = recording(include_str!("../../tests/pads/use.txt"));
    assert!(all.len() > 800);
    let mut p = Play::with_notes(notes);
    for (at, pad) in all.into_iter().filter(|(at, _)| *at >= 32_000) {
        p.to(at);
        p.hear(pad);
    }
    p.to(p.at + 1000);
    p
}

#[test]
fn a_real_hand_taps_and_presses_the_stick() {
    let p = hand(Notes {
        stick: 50,
        left: 1,
        right: 2,
        scroll: 3,
    });
    // a tap on the stick is nothing, and so is a finger that lands hard and lies there
    assert_eq!(p.buttons(), []);
    assert_eq!(p.went(0, 39_062 + 500), (0, 0));
    // up the pad: the pointer goes up, and only up
    let up = p.went(39_062 + 500, 39_062 + 900);
    assert!(up.0 == 0 && up.1 > 150, "{up:?}");
    // then to the left too, with the finger still far up
    let left = p.went(39_062 + 950, 39_062 + 1254);
    assert!(left.0 < -30 && left.1 > 100, "{left:?}");
    // off the pad: the pointer stands
    assert_eq!(p.went(40_316, 50_000), (0, 0));
}

#[test]
fn a_real_hand_taps_and_presses_a_button() {
    // the pad above it is the scroll pad, as on the Push: the finger slides onto it at the end
    let p = hand(Notes {
        stick: 1,
        left: 50,
        right: 2,
        scroll: 58,
    });
    let times: Vec<(u64, Out)> = p.outs.clone();
    let click = [Out::Down(Button::Left), Out::Up(Button::Left)];
    assert_eq!(p.buttons(), click.repeat(6), "{times:?}");
    // each tap is down at once, and up 40 ms after its finger went
    for (n, (down, up)) in [(32_607, 32_647), (33_796, 33_850), (37_685, 37_741)]
        .into_iter()
        .enumerate()
    {
        let n = [0, 1, 4][n] * 2;
        assert_eq!(times[n].0, down);
        assert!((up + 40..up + 60).contains(&times[n + 1].0), "{times:?}");
    }
    // the press holds the button for as long as the finger is on the pad, and no longer
    assert_eq!(times[10].0, 39_062);
    assert!(
        (40_316 + 40..40_316 + 60).contains(&times[11].0),
        "{times:?}"
    );
}

/// Whatever the pads say, each button that went down goes up, and nothing breaks.
#[test]
fn any_words_of_the_pads() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |most: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % most
    };
    let notes = [NOTES.stick, NOTES.left, NOTES.right, NOTES.scroll, 60];
    let mut p = Play::new();
    for _ in 0..20_000 {
        let at = p.at + next(30);
        p.to(at);
        let (note, channel) = (notes[next(5) as usize], next(18) as u8);
        match next(6) {
            0 => p.hear(Pad::Press {
                note,
                channel,
                velocity: next(128) as u8,
            }),
            1 => p.lift(note),
            2 => p.bend(channel, next(16384) as i32 - 8192),
            3 => p.slide(channel, next(128) as u8),
            4 => p.force(channel, next(128) as u8),
            _ => p.hear(Pad::Force {
                channel,
                note: Some(note),
                value: next(128) as u8,
            }),
        }
    }
    for note in notes {
        p.lift(note);
    }
    p.to(p.at + 500);
    for button in [Button::Left, Button::Middle, Button::Right] {
        let of: Vec<Out> = p
            .buttons()
            .into_iter()
            .filter(|out| matches!(out, Out::Down(b) | Out::Up(b) if *b == button))
            .collect();
        assert!(of.len().is_multiple_of(2), "{button:?}");
        for pair in of.chunks(2) {
            assert_eq!(pair, [Out::Down(button), Out::Up(button)]);
        }
    }
    let after = p.outs.len();
    p.to(p.at + 2000);
    assert_eq!(p.outs.len(), after, "all fingers are in the air");
}

/// A finger at rest on the stick, with the numbers of the Push.
fn rested_on_the_push() -> Play {
    let mut p = Play::with(Numbers::default());
    p.land(NOTES.stick, ONE, 64, 40);
    p.to(300);
    p
}

/// Pixels in the second after the finger went `bend` to the side and stayed.
fn pace_at(bend: i32) -> i32 {
    let mut p = rested_on_the_push();
    p.bend(ONE, bend);
    p.to(500);
    p.to(1500);
    p.went(500, 1500).0
}

#[test]
fn the_numbers_of_the_push_are_fast_near_the_stick_and_not_steep() {
    // 1 mm, 1.5 mm, 2 mm and 3 mm to the side, and all the way
    let pace = [6, 9, 12, 18, 30].map(pace_at);
    for (pace, about) in pace.iter().zip([46, 111, 191, 379, 500]) {
        assert!((pace - about).abs() <= about / 12, "{pace:?}");
    }
    // the numbers before these gave 5, 30, 83 and 264 there, 546 at 4 mm and 1200 at 5.6 mm: nothing
    // near the stick, and then all at once. The owner said of them: laggy, and too much acceleration
    assert!(pace[3] < pace[1] * 4, "{pace:?}");
}

#[test]
fn the_player_chooses_how_the_speed_grows() {
    let half = |curve: f32| {
        let mut p = rested_on_the_push();
        p.stick.shape(curve);
        // half of the way from where the pointer starts to where it is as fast as it gets
        p.bend(ONE, 12);
        p.to(500);
        p.to(1500);
        p.went(500, 1500).0
    };
    let (even, steep) = (half(1.0), half(2.0));
    assert!((240..=262).contains(&even), "{even}");
    assert!((118..=132).contains(&steep), "{steep}");
    // all the way out it is as fast with each
    let mut p = rested_on_the_push();
    p.stick.shape(2.0);
    p.bend(ONE, 30);
    p.to(500);
    p.to(1500);
    let most = p.went(500, 1500).0;
    assert!((493..=503).contains(&most), "{most}");
}

#[test]
fn a_real_hand_that_pushes_has_the_pointer_with_it() {
    let p = hand(Notes {
        stick: 50,
        left: 1,
        right: 2,
        scroll: 3,
    });
    // the finger begins to go up its pad at 39.573 s, slowly: 1 mm in the first 70 ms
    let began = 39_573;
    let first = p.outs.iter().find(|(at, _)| *at > began).map(|(at, _)| *at);
    let first = first.expect("the pointer goes") - began;
    // 113 ms with the numbers before these
    assert!(first <= 60, "{first}");
    let soon = p.went(began, began + 130).1;
    assert!(soon >= 18, "{soon}");
}

/// The owner's hand on the stick itself, recorded on a Push 3 on 2026-12-30: seven strokes. Each
/// lands lightly (velocity 3 to 38, no pressure for 60 ms), slides 8 to 17 mm and goes.
fn strokes() -> Play {
    let all = recording(include_str!("../../tests/pads/stick.txt"));
    assert!(all.len() > 600);
    let mut p = Play::with_notes(NOTES);
    for (at, pad) in all {
        p.to(at);
        p.hear(pad);
    }
    p.to(p.at + 500);
    p
}

/// When each stroke landed, and where the pointer must have gone by its end: down, down, up, down
/// and right, up and right, down and right, up.
const STROKES: [(u64, (i32, i32)); 7] = [
    (942, (0, -1)),
    (2457, (0, -1)),
    (3454, (0, 1)),
    (4327, (1, -1)),
    (5116, (1, 1)),
    (5938, (1, -1)),
    (6952, (0, 1)),
];

#[test]
fn a_real_hand_that_strokes_has_the_pointer_with_it() {
    let p = strokes();
    let mut waits = Vec::new();
    for (landed, (right, up)) in STROKES {
        let first = p.outs.iter().find(|(at, _)| *at > landed);
        waits.push(first.expect("the pointer goes").0 - landed);
        // the first 400 ms of it: the way it began
        let (dx, dy) = p.went(landed, landed + 400);
        assert!(dy * up > 40, "{landed}: {dx} {dy}");
        assert!(right == 0 || dx * right > 15, "{landed}: {dx} {dy}");
    }
    // a light finger does not roll: all it does is a push, from its first word. With a wait for
    // every finger that lands, these were 229, 94, 112, 128, 71, 71 and 79 ms
    assert!(waits.iter().all(|wait| *wait <= 100), "{waits:?}");
    assert!(waits.iter().sum::<u64>() <= 480, "{waits:?}");
}

#[test]
fn a_light_finger_that_pulls_as_it_lands_moves_the_pointer_at_once() {
    // towards the hand, 3 mm in 150 ms, as a firm finger rolls. But this one lies on the pad as
    // light as the owner's: nothing makes it flat, so nothing of it is a roll
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 5);
    p.glide((0, 64), (0, 45), 150);
    let (dx, dy) = p.went(0, 150);
    assert!(dx == 0 && dy <= -4, "{dx} {dy}");
    // up its pad too: 3.2 mm in its first 60 ms. The stick went with the first 1.7 mm of that
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 5);
    p.glide((0, 64), (0, 84), 60);
    p.to(100);
    let (dx, dy) = p.went(0, 100);
    assert!(dx == 0 && dy >= 4, "{dx} {dy}");
}

#[test]
fn a_light_finger_that_rests_and_then_presses_rolls_and_moves_nothing() {
    // recorded: the pressure goes through 46, and 50 ms later the finger is on its way towards
    // the hand, 14 steps of controller 74 in 60 ms
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 10);
    p.to(600);
    for (at, force) in [(600, 15), (640, 22), (660, 31), (680, 46), (700, 52)] {
        p.to(at);
        p.force(ONE, force);
    }
    p.to(730);
    p.glide((0, 64), (0, 50), 60);
    p.to(3000);
    assert_eq!(p.outs, vec![]);
    // and from where it lies then, the stick is as any
    p.bend(ONE, 18);
    p.to(4000);
    let dx = p.went(3000, 4000).0;
    assert!((235..=255).contains(&dx), "{dx}");
}

#[test]
fn a_finger_that_pushes_and_presses_harder_is_not_held_back() {
    // the owner's strokes: the pressure comes while the finger is on its way. That is no finger
    // at rest that gets flat, and the stick stays where it stands
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 100, 5);
    p.glide((0, 100), (0, 85), 100);
    p.force(ONE, 30);
    p.force(ONE, 55);
    let before = p.went(0, 100).1;
    p.glide((0, 85), (0, 55), 200);
    let after = p.went(100, 300).1;
    assert!(before < 0, "{before}");
    // 4.8 mm more in 200 ms: with the stick behind it, the first 3.4 mm of that were lost
    assert!(after <= -100, "{after}");
}

/// The owner's hand half an hour later, with the pointer on small things: nine short pulls towards
/// the hand of 1.6 to 5.9 mm and two pushes up its pad, all landing with a velocity of 3 to 38. The
/// last finger lands harder (47, and a pressure of 55 after 120 ms) and does what a finger does
/// that gets flat: 1.9 mm towards the hand in 160 ms, and 1.3 mm more in the 0.9 s that it lies.
fn pulls() -> Play {
    let all = recording(include_str!("../../tests/pads/pulls.txt"));
    assert!(all.len() > 400);
    let mut p = Play::with_notes(NOTES);
    for (at, pad) in all {
        p.to(at);
        p.hear(pad);
    }
    p.to(p.at + 500);
    p
}

#[test]
fn a_real_hand_that_pulls_a_little_towards_itself_moves_the_pointer() {
    let p = pulls();
    // with a wait for every finger that lands, the stick went with all of these, and the pointer
    // went 3, 7 and 46 pixels. The third finger was 3.8 mm out after 0.25 s, and stayed out for 0.7 s
    for (landed, lifted, least) in [(714, 1048, 30), (1291, 1613, 30), (7062, 8049, 100)] {
        let (dx, dy) = p.went(landed, lifted + 20);
        assert!(dx.abs() <= 5 && dy <= -least, "{landed}: {dx} {dy}");
    }
    // up its pad the pointer went before too
    for (landed, lifted) in [(12_329, 13_593), (13_822, 14_210)] {
        let (dx, dy) = p.went(landed, lifted + 20);
        assert!(dx == 0 && dy >= 60, "{landed}: {dx} {dy}");
    }
    // five short pulls in a row, half a second apart: with the wait the pointer stood for all five.
    // The first came to a pressure of 40 within 0.4 mm of where it landed, and was 0.6 mm towards
    // the hand 5 ms later: a finger that gets flat begins 60 ms after that
    for (landed, lifted) in [
        (14_493, 14_811),
        (14_928, 15_236),
        (15_460, 15_689),
        (15_922, 16_142),
        (16_388, 16_722),
    ] {
        let (dx, dy) = p.went(landed, lifted + 20);
        assert!(dx == 0 && dy <= -20, "{landed}: {dx} {dy}");
    }
    // the last finger lands harder and goes towards the hand from its first word, 2 mm in 0.2 s,
    // and stays out. Its pressure comes to 40 when it is 0.8 mm away: it does not rest, it pulls
    let (dx, dy) = p.went(18_483, 18_483 + 600);
    assert!(dx == 0 && dy <= -80, "{dx} {dy}");
}

/// The same hand with the scroll pad held: the finger lands on the stick with a velocity of 49, is
/// at a pressure of 54 after 40 ms, and goes towards the hand from its first word, 5.6 mm in 0.2 s.
#[test]
fn a_real_hand_that_scrolls_has_the_wheel_with_it() {
    let all = recording(include_str!("../../tests/pads/scroll.txt"));
    assert!(all.len() > 150);
    let mut p = Play::with_notes(NOTES);
    for (at, pad) in all {
        p.to(at);
        p.hear(pad);
    }
    p.to(p.at + 500);
    // the stick lands at 504 ms. When the stick went with every finger that lands hard, the wheel
    // began 0.2 s after it
    let first = p.outs.iter().find(|(_, out)| matches!(out, Out::Wheel(_)));
    let first = first.map(|(at, _)| at - 504);
    assert!(first.is_some_and(|ms| ms <= 140), "{first:?}");
    let steps: i32 = p
        .outs
        .iter()
        .map(|(_, out)| if let Out::Wheel(n) = out { *n } else { 0 })
        .sum();
    assert!(steps <= -30, "{steps}");
    assert!(!p.moved());
}

#[test]
fn a_finger_that_presses_harder_as_it_pulls_is_not_taken_for_a_roll() {
    // as recorded: it lands lightly, and comes to `firm` as it sets off towards the hand. It is out
    // of where the pointer stands 8 ms after that
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 25);
    p.to(80);
    p.force(ONE, 35);
    p.to(85);
    p.slide(ONE, 61);
    p.to(88);
    p.force(ONE, 44);
    p.to(96);
    p.slide(ONE, 58);
    p.glide((0, 58), (0, 48), 50);
    p.to(600);
    let dy = p.went(88, 600).1;
    assert!(dy <= -30, "{dy}");
    // one that still rests then, and goes the same way 60 ms later, gets flat
    let mut p = Play::new();
    p.land(NOTES.stick, ONE, 64, 25);
    p.to(80);
    p.force(ONE, 35);
    p.to(88);
    p.force(ONE, 44);
    p.to(148);
    p.glide((0, 64), (0, 48), 60);
    p.to(600);
    assert_eq!(p.outs, vec![]);
}
