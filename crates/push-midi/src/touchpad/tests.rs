use super::*;

/// The pointer as fast as the finger, and right behind it: places can be counted.
fn plain() -> Numbers {
    Numbers {
        slow: 1.0,
        fast: 1.0,
        glide_ms: 0.1,
        ..Numbers::default()
    }
}

/// The 4 x 4 pads at the bottom right: notes 40-43, 48-51, 56-59, 64-67.
fn pad() -> Touchpad {
    Touchpad::new(4, 0, 4, 4, plain())
}

/// Where the pointer is after all of it, and the buttons with their times. A tick every 16 ms.
#[derive(Default)]
struct Seen {
    x: i32,
    y: i32,
    way: Vec<(u64, i32, i32)>,
    buttons: Vec<(u64, Out)>,
    clock: u64,
}

impl Seen {
    fn take(&mut self, at: u64, outs: Outs) {
        for out in outs.into_iter().flatten() {
            match out {
                Out::Move { dx, dy } => {
                    (self.x, self.y) = (self.x + dx, self.y + dy);
                    self.way.push((at, self.x, self.y));
                }
                button => self.buttons.push((at, button)),
            }
        }
    }

    fn until(&mut self, t: &mut Touchpad, at: u64) {
        while self.clock <= at {
            self.take(self.clock, t.tick(self.clock));
            self.clock += 16;
        }
        self.take(at, t.tick(at));
    }

    fn play(&mut self, t: &mut Touchpad, all: &[(u64, Pad)]) {
        for (at, pad) in all {
            self.until(t, *at);
            self.take(*at, t.hear(*at, *pad));
        }
    }

    fn taps(&self) -> usize {
        self.buttons.iter().filter(|b| b.1 == Out::Tap).count()
    }
}

/// All of it, and half a second more.
fn play(t: &mut Touchpad, all: &[(u64, Pad)]) -> Seen {
    let mut seen = Seen::default();
    seen.play(t, all);
    let end = all.last().map_or(0, |l| l.0);
    seen.until(t, end + 500);
    seen
}

const C: u8 = 3;

fn press(note: u8) -> Pad {
    Pad::Press { note, channel: C }
}

/// Without MPE.
fn flat(note: u8) -> Pad {
    Pad::Press { note, channel: 0 }
}

fn release(note: u8) -> Pad {
    Pad::Release { note }
}

fn bend(value: i32) -> Pad {
    Pad::Bend { channel: C, value }
}

fn slide(value: u8) -> Pad {
    Pad::Slide { channel: C, value }
}

fn force(value: u8) -> Pad {
    Pad::Force {
        channel: C,
        note: None,
        value,
    }
}

fn near(got: i32, want: i32) {
    assert!((got - want).abs() <= 3, "{got}, not {want}");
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
    let seen = play(&mut t, &[(0, slide(60)), (0, press(40)), (90, release(40))]);
    assert!(!t.touched());
    assert_eq!((seen.x, seen.y, seen.taps()), (0, 0, 1));
    // it waits until no finger can land beside it any more
    assert!(seen.buttons[0].0 > 190);
    // too long
    let seen = play(&mut pad(), &[(0, press(40)), (201, release(40))]);
    assert_eq!(seen.buttons, []);
}

#[test]
fn two_taps_are_two_clicks() {
    for second in [40, 67] {
        let all = [
            (0, press(40)),
            (60, release(40)),
            (100, press(second)),
            (160, release(second)),
        ];
        assert_eq!(play(&mut pad(), &all).taps(), 2, "{second}");
    }
}

#[test]
fn a_finger_that_wanders_a_little_is_still_a_tap() {
    let all = [
        (0, slide(60)),
        (0, press(40)),
        (45, bend(0)),
        (60, bend(5)),
        (70, slide(64)),
        (90, release(40)),
    ];
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y, seen.taps()), (0, 0, 1));
}

#[test]
fn the_pointer_follows_the_finger_on_its_pad() {
    let mut t = pad();
    let mut seen = Seen::default();
    seen.play(&mut t, &[(0, slide(64)), (0, press(49)), (45, bend(0))]);
    assert_eq!(seen.way, [], "where it landed is no move");
    // half a pad to the right, a quarter up: both at once, and nothing of it is lost
    seen.play(&mut t, &[(60, bend(86)), (60, slide(96))]);
    seen.until(&mut t, 200);
    near(seen.x, 60);
    near(seen.y, 30);
    seen.play(
        &mut t,
        &[(210, bend(0)), (220, slide(64)), (230, release(49))],
    );
    seen.until(&mut t, 900);
    near(seen.x, 0);
    near(seen.y, 0);
    assert_eq!(seen.taps(), 0);
}

#[test]
fn over_an_edge_up_and_down_goes_on_without_a_jump() {
    let all = [
        (0, slide(64)),
        (0, press(40)),
        (50, slide(127)),
        (60, release(40)),
        (70, slide(0)),
        (70, press(48)),
        (120, slide(64)),
    ];
    let seen = play(&mut pad(), &all);
    near(seen.y, 120);
    assert_eq!(seen.x, 0);
}

/// From the first edge to the second is one pad, whatever the bend said between them.
#[test]
fn from_edge_to_edge_is_one_pad() {
    for told in [0, 60, 171] {
        let mut t = pad();
        let mut seen = Seen::default();
        let first = [(0, press(40)), (60, release(40)), (75, press(41))];
        seen.play(&mut t, &first);
        seen.until(&mut t, 76);
        let edge = seen.x;
        seen.play(&mut t, &[(120, bend(0)), (150, bend(told))]);
        seen.play(&mut t, &[(160, release(41)), (175, press(42))]);
        seen.until(&mut t, 177);
        near(seen.x - edge, 120);
    }
}

/// The finger comes from the left, turns, and leaves to the left: it is where it was.
#[test]
fn there_and_back_over_the_same_edge_is_nothing() {
    let mut t = pad();
    let mut seen = Seen::default();
    seen.play(
        &mut t,
        &[(0, press(40)), (60, release(40)), (75, press(41))],
    );
    seen.until(&mut t, 76);
    let edge = seen.x;
    seen.play(&mut t, &[(120, bend(0)), (150, bend(60)), (200, bend(20))]);
    seen.play(&mut t, &[(260, release(41)), (275, press(40))]);
    seen.until(&mut t, 277);
    near(seen.x, edge);
}

/// The pads say nothing about sideways for 41 ms after each note. The pointer does not stop there.
#[test]
fn a_diagonal_goes_on_sideways_over_an_edge_above() {
    let mut t = pad();
    let mut seen = Seen::default();
    let start = [
        (0, slide(60)),
        (0, press(40)),
        (50, release(40)),
        (60, slide(80)),
        (60, press(41)),
        (100, bend(0)),
        (120, bend(15)),
        (140, bend(30)),
        (145, slide(127)),
        (150, release(41)),
        (160, slide(0)),
        (160, press(49)),
    ];
    seen.play(&mut t, &start);
    seen.until(&mut t, 161);
    let edge = seen.x;
    seen.until(&mut t, 200);
    assert!(seen.x > edge + 20, "{} {edge}", seen.x);
}

#[test]
fn without_mpe_each_pad_is_one_step() {
    let mut t = pad();
    let mut seen = Seen::default();
    seen.play(&mut t, &[(0, flat(40)), (50, flat(41)), (60, release(40))]);
    seen.until(&mut t, 80);
    let one = seen.x;
    assert!(one > 0);
    seen.play(&mut t, &[(100, flat(42)), (110, release(41))]);
    seen.until(&mut t, 130);
    near(seen.x - one, 120);
    seen.play(
        &mut t,
        &[(150, flat(50)), (160, release(42)), (180, release(50))],
    );
    seen.until(&mut t, 900);
    near(seen.y, 120);
    assert_eq!(seen.buttons, [], "a slide is no tap, however quick");
}

#[test]
fn a_finger_too_late_beside_the_last_one_is_a_new_one() {
    let all = [(0, press(40)), (30, release(40)), (140, press(41))];
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.taps()), (0, 1));
}

#[test]
fn a_press_holds_the_button_and_a_light_finger_lets_go() {
    let mut t = pad();
    let mut seen = Seen::default();
    seen.play(&mut t, &[(0, press(49)), (0, force(0)), (120, force(20))]);
    assert_eq!(seen.buttons, [], "it only rests");
    seen.play(&mut t, &[(130, force(60))]);
    assert_eq!(seen.buttons, [(130, Out::Down)]);
    // a finger that presses rolls a little: the pointer stays on what it presses
    seen.play(&mut t, &[(140, slide(60)), (150, slide(66))]);
    assert_eq!((seen.x, seen.y), (0, 0));
    // it drags
    seen.play(&mut t, &[(200, slide(120))]);
    seen.until(&mut t, 260);
    assert!(seen.y > 50, "{}", seen.y);
    seen.play(&mut t, &[(300, force(10))]);
    seen.until(&mut t, 500);
    assert_eq!(seen.buttons.len(), 2);
    assert_eq!(seen.buttons[1].1, Out::Up);
    // one press, one click
    seen.play(&mut t, &[(600, release(49))]);
    seen.until(&mut t, 1200);
    assert_eq!(seen.buttons.len(), 2);
}

#[test]
fn a_drag_goes_on_over_an_edge_and_ends_when_the_finger_goes() {
    let mut t = pad();
    let mut seen = Seen::default();
    let all = [
        (0, press(40)),
        (100, force(80)),
        (200, force(0)),
        (200, release(40)),
        (220, press(41)),
        (225, force(0)),
        (240, force(70)),
    ];
    seen.play(&mut t, &all);
    seen.until(&mut t, 600);
    assert_eq!(seen.buttons, [(100, Out::Down)]);
    seen.play(&mut t, &[(700, release(41))]);
    seen.until(&mut t, 1200);
    assert_eq!(seen.buttons.len(), 2, "{:?}", seen.buttons);
    assert_eq!(seen.buttons[1].1, Out::Up);
}

#[test]
fn a_press_far_away_ends_the_old_press_first() {
    let mut t = pad();
    let all = [
        (0, press(40)),
        (100, force(80)),
        (150, release(40)),
        (170, press(67)),
    ];
    let seen = play(&mut t, &all);
    assert_eq!(seen.buttons, [(100, Out::Down), (170, Out::Up)]);
}

#[test]
fn a_finger_that_slides_hard_and_stops_presses_nothing() {
    let mut all = vec![(0, slide(0)), (0, press(49)), (5, force(70))];
    all.extend((1..60).map(|n| (n * 5, slide(n as u8 * 2))));
    let seen = play(&mut pad(), &all);
    assert_eq!(seen.buttons, []);
}

#[test]
fn fingers_and_pads_that_are_not_ours_do_nothing() {
    let mut t = pad();
    let other = 5;
    let all = [
        (0, press(36)),
        (10, release(36)),
        (20, press(49)),
        // a second finger, the touch strip, the pressure of all pads together
        (
            30,
            Pad::Press {
                note: 67,
                channel: other,
            },
        ),
        (
            90,
            Pad::Bend {
                channel: other,
                value: 900,
            },
        ),
        (
            100,
            Pad::Slide {
                channel: other,
                value: 100,
            },
        ),
        (
            110,
            Pad::Bend {
                channel: 0,
                value: 4000,
            },
        ),
        (
            120,
            Pad::Force {
                channel: other,
                note: None,
                value: 127,
            },
        ),
        (
            130,
            Pad::Force {
                channel: 0,
                note: None,
                value: 127,
            },
        ),
        (
            140,
            Pad::Force {
                channel: 0,
                note: Some(36),
                value: 127,
            },
        ),
        (150, release(67)),
    ];
    let seen = play(&mut t, &all);
    assert_eq!((seen.x, seen.y, seen.buttons.len()), (0, 0, 0));
    assert!(t.touched(), "the first finger is still the one");
    // the pad itself says the pressure
    let own = Pad::Force {
        channel: 0,
        note: Some(49),
        value: 90,
    };
    assert_eq!(t.hear(700, own)[0], Some(Out::Down));
}

#[test]
fn a_slow_finger_moves_less_than_a_fast_one() {
    let way = |ms: u64| {
        let mut t = Touchpad::new(4, 0, 4, 4, Numbers::default());
        let mut all = vec![(0, slide(0)), (0, press(49))];
        all.extend((1..=12).map(|n| (n * ms, slide(n as u8 * 10))));
        play(&mut t, &all).y
    };
    let (slow, fast) = (way(80), way(4));
    assert!(slow > 50 && fast > slow * 3 / 2, "{slow} {fast}");
}

#[test]
fn numbers_that_are_nonsense_break_nothing() {
    let numbers = Numbers {
        pad: i32::MAX,
        bend: 0,
        slide: 0,
        still: 0,
        glide_ms: 0.0,
        press: 0,
        ..Numbers::default()
    };
    let mut t = Touchpad::new(0, 0, 8, 8, numbers);
    let all = [
        (0, press(40)),
        (1, bend(-8192)),
        (2, bend(8191)),
        (3, slide(127)),
        (4, release(40)),
    ];
    for (at, pad) in all {
        t.hear(at, pad);
    }
    t.tick(u64::MAX);
    // time that goes back
    let mut t = pad();
    for (at, pad) in [(500, press(40)), (100, release(40)), (0, press(41))] {
        t.hear(at, pad);
    }
    t.tick(0);
}

/// A finger on a real Push 3, 48 seconds over all 64 pads: up and down, sideways, diagonals, light
/// and hard. Lines of milliseconds and the bytes of the message.
fn recording() -> Vec<(u64, Pad)> {
    let read = |line: &str| {
        let (at, hex) = line.split_once(' ')?;
        let byte = |n: usize| u8::from_str_radix(hex.get(2 * n..2 * n + 2)?, 16).ok();
        let (channel, one) = (byte(0)? & 15, byte(1)?);
        let pad = match (byte(0)? & 0xf0, byte(2)) {
            (0x90, Some(1..)) => press_on(one, channel),
            (0x80 | 0x90, _) => release(one),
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
    include_str!("../../tests/pads/slides.txt")
        .lines()
        .filter_map(read)
        .collect()
}

fn press_on(note: u8, channel: u8) -> Pad {
    Pad::Press { note, channel }
}

#[test]
fn a_real_finger_moves_the_pointer_as_it_moved() {
    let all = recording();
    assert!(all.len() > 8000);
    let mut t = Touchpad::new(0, 0, 8, 8, plain());
    let seen = play(&mut t, &all);
    assert_eq!(seen.buttons, [], "it slid all the time, often hard");
    let x_at = |at: u64| {
        let n = seen.way.partition_point(|w| w.0 <= at);
        seen.way[n.max(1) - 1].1
    };
    // each edge sideways: when, and which one. A new touch begins a new row
    let (mut rows, mut last, mut end) = (vec![vec![]], None, 0);
    for (at, pad) in &all {
        match *pad {
            Pad::Release { .. } => end = *at,
            Pad::Press { note, .. } => {
                let step = last.and_then(|old| beside(old, note));
                match step.filter(|_| at - end <= 100) {
                    Some((0, _)) => {}
                    Some((by, _)) => {
                        let edge = place_of(note).unwrap().0 - by.min(0);
                        rows.last_mut().unwrap().push((*at, edge));
                    }
                    None => rows.push(vec![]),
                }
                last = Some(note);
            }
            _ => {}
        }
    }
    let mut wrong: Vec<i32> = Vec::new();
    for row in &rows {
        for two in row.windows(2) {
            let went = x_at(two[1].0 + 7) - x_at(two[0].0 + 7);
            wrong.push((went - (two[1].1 - two[0].1) * 120).abs());
        }
    }
    wrong.sort();
    // before: 68 pixels of 120 were missing in the middle one
    assert!(
        wrong.len() > 200 && wrong[wrong.len() / 2] <= 12,
        "{wrong:?}"
    );
    // 34.3 to 34.7 s is a diagonal: no stairs. In each 100 ms it goes both ways
    let there = |at: u64| {
        let n = seen.way.partition_point(|w| w.0 <= at);
        seen.way[n - 1]
    };
    for at in (34_340..34_640).step_by(100) {
        let ((_, x0, y0), (_, x1, y1)) = (there(at), there(at + 100));
        assert!(
            (x1 - x0).abs() > 10 && (y1 - y0).abs() > 10,
            "at {at}: {x0},{y0} to {x1},{y1}"
        );
    }
}
