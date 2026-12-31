use super::*;

/// The pointer as fast as the finger: ways can be counted. 120 pixels for a pad.
fn plain() -> Numbers {
    Numbers {
        slow: 1.0,
        fast: 1.0,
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

    /// Where the pointer was then.
    fn at(&self, at: u64) -> (i32, i32) {
        let n = self.way.partition_point(|w| w.0 <= at);
        n.checked_sub(1)
            .map_or((0, 0), |n| (self.way[n].1, self.way[n].2))
    }

    /// What the pointer went in each 16 ms from `from` to `to`: sideways (`n` 0) or up.
    fn steps(&self, n: usize, from: u64, to: u64) -> Vec<i32> {
        let one = |at: u64| {
            let (a, b) = (self.at(at), self.at(at + 16));
            [b.0 - a.0, b.1 - a.1][n]
        };
        (from..to).step_by(16).map(one).collect()
    }
}

/// All of it in the order of its times, and half a second more.
fn play(t: &mut Touchpad, all: &[(u64, Pad)]) -> Seen {
    let mut all = all.to_vec();
    all.sort_by_key(|a| a.0);
    let mut seen = Seen::default();
    seen.play(t, &all);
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

fn slide(value: i32) -> Pad {
    Pad::Slide {
        channel: C,
        value: value.clamp(0, 127) as u8,
    }
}

fn force(value: u8) -> Pad {
    Pad::Force {
        channel: C,
        note: None,
        value,
    }
}

/// A finger landed in the middle of this pad and lies there. From `RESTED` on it rolls no more:
/// each small step counts.
fn lies(note: u8) -> Vec<(u64, Pad)> {
    vec![(0, slide(64)), (0, press(note)), (41, bend(0))]
}

const RESTED: u64 = 300;

/// A word every 6 ms after `from`, each `by` more than the one before: a finger that goes on.
fn bends(from: u64, first: i32, by: i32, count: i32) -> Vec<(u64, Pad)> {
    let one = |n: i32| (from + 6 * n as u64, bend(first + by * n));
    (1..=count).map(one).collect()
}

fn slides(from: u64, first: i32, by: i32, count: i32) -> Vec<(u64, Pad)> {
    let one = |n: i32| (from + 6 * n as u64, slide(first + by * n));
    (1..=count).map(one).collect()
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
    for note in [0, 35, 36, 39, 44, 47, 68, 72, 99, 100, 127] {
        assert!(!t.has(note), "{note}");
    }
}

#[test]
fn a_tap_is_a_click_and_moves_nothing() {
    let all = [(0, slide(60)), (0, press(50)), (45, release(50))];
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y, seen.taps()), (0, 0, 1));
    assert_eq!(seen.buttons.len(), 1);
}

#[test]
fn a_tap_that_rolls_is_still_a_click() {
    // measured: a tap is 35 to 56 ms long and rolls 5 to 8 of controller 74. And it can press
    // with 54 of 127
    let mut all = vec![
        (0, slide(60)),
        (0, press(50)),
        (41, bend(0)),
        (20, force(54)),
    ];
    all.extend((1..=8).map(|n| (n * 6, slide(60 + n as i32))));
    all.push((54, release(50)));
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y, seen.taps()), (0, 0, 1));
    assert_eq!(seen.buttons.len(), 1);
}

#[test]
fn two_taps_are_two_clicks() {
    // the second finger lands before the first tap is sure: then it is
    let all = [
        (0, press(50)),
        (40, release(50)),
        (90, press(50)),
        (130, release(50)),
    ];
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y, seen.taps()), (0, 0, 2));
    assert_eq!(seen.buttons[0], (90, Out::Tap));
}

#[test]
fn a_long_touch_is_no_tap() {
    let all = [(0, press(50)), (260, release(50))];
    assert_eq!(play(&mut pad(), &all).buttons, []);
}

#[test]
fn a_finger_that_lands_and_rolls_moves_nothing() {
    // measured: 12 of controller 74 in 118 ms after it landed, and no move was meant
    let mut all = vec![(0, slide(85)), (0, press(50)), (41, bend(0))];
    all.extend((1..=12).map(|n| (n * 10, slide(85 - n as i32))));
    all.push((600, release(50)));
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y, seen.buttons.len()), (0, 0, 0));
}

#[test]
fn after_a_rest_a_small_move_moves_the_pointer() {
    // 20 of controller 74 are 13.6 pixels. The first 1.5 are the trembling of a finger
    let mut all = lies(50);
    all.extend(slides(RESTED, 64, 2, 10));
    let seen = play(&mut pad(), &all);
    assert_eq!(seen.x, 0);
    assert!((10..=14).contains(&seen.y), "{}", seen.y);
}

#[test]
fn the_pointer_follows_the_finger_on_its_pad() {
    // sideways: 90 of the bend, less the first step, are 0.51 pads
    let mut all = lies(50);
    all.extend(bends(RESTED, 0, 3, 30));
    let seen = play(&mut pad(), &all);
    near(seen.x, 61);
    assert_eq!(seen.y, 0);
    // and back
    all.extend(bends(RESTED + 300, 90, -3, 30));
    let seen = play(&mut pad(), &all);
    near(seen.x, 0);
    // up: 60 of controller 74, less the first two steps, are 0.32 pads
    let mut all = lies(50);
    all.extend(slides(RESTED, 64, 2, 30));
    let seen = play(&mut pad(), &all);
    near(seen.y, 38);
    assert_eq!(seen.x, 0);
}

#[test]
fn a_diagonal_is_a_diagonal() {
    let mut all = lies(50);
    all.extend(bends(RESTED, 0, 3, 30));
    all.extend(slides(RESTED + 2, 64, 2, 30));
    let seen = play(&mut pad(), &all);
    near(seen.x, 61);
    near(seen.y, 40);
    // no stairs: in each 48 ms it goes both ways
    for at in (RESTED + 32..RESTED + 170).step_by(48) {
        let ((x0, y0), (x1, y1)) = (seen.at(at), seen.at(at + 48));
        assert!(x1 > x0 && y1 > y0, "at {at}: {x0},{y0} to {x1},{y1}");
    }
}

/// A finger goes up at 2 pads a second, from the middle of pad 50 towards pad 58 above it. The pads
/// see it until controller 74 is 127, at 480 ms. Then comes the edge: 0.28 pads that nobody sees,
/// 140 ms long. `over`: it goes on over the edge, and pad 58 sees it from 620 ms on.
fn up_to_the_edge(over: bool) -> Vec<(u64, Pad)> {
    let value = |ms: u64| (ms as f32 * 0.002 * 127.0 / 0.72).round() as i32;
    let mut all = lies(50);
    all.extend((1..=30).map(|n| (RESTED + 6 * n, slide(64 + value(6 * n)))));
    if over {
        all.extend([(550, release(50)), (550, slide(0)), (550, press(58))]);
        all.extend((1..=34).map(|n| (620 + 6 * n, slide(value(6 * n)))));
        all.push((830, release(58)));
    } else {
        all.push((1200, release(50)));
    }
    all
}

#[test]
fn over_the_edge_between_two_rows_the_pointer_keeps_its_speed() {
    let seen = play(&mut pad(), &up_to_the_edge(true));
    // 0.36 pads on the first pad, 0.28 unseen, 0.41 on the second: 125 pixels, less the first steps
    assert!((116..=130).contains(&seen.y), "{}", seen.y);
    assert_eq!(seen.x, 0);
    // 3.8 pixels in 16 ms is its speed. Where nobody sees it, it neither stands nor hops
    let steps = seen.steps(1, 464, 656);
    assert!(steps.iter().all(|s| (2..=7).contains(s)), "{steps:?}");
}

#[test]
fn a_finger_that_stops_between_two_rows_stops_the_pointer_soon() {
    let seen = play(&mut pad(), &up_to_the_edge(false));
    // on for 180 ms and 0.35 pads at most: 42 pixels, and 3 that it was behind
    let (from, to) = (seen.at(490).1, seen.at(700).1);
    assert!((15..=46).contains(&(to - from)), "{from} to {to}");
    assert_eq!(seen.y, to);
}

#[test]
fn a_slow_finger_between_two_rows_waits_and_never_hops() {
    // 0.2 pads a second: one of controller 74 in 28 ms. It can stop anywhere, so nothing is guessed
    let mut all = lies(50);
    all.extend((1..=7).map(|n| (RESTED + 28 * n, slide(120 + n as i32))));
    all.extend([(1200, release(50)), (1200, slide(0)), (1200, press(58))]);
    all.extend((1..=10).map(|n| (1900 + 28 * n, slide(n as i32))));
    let seen = play(&mut pad(), &all);
    assert_eq!(seen.at(1890).1, seen.at(600).1, "it waits");
    assert!((6..=12).contains(&seen.y), "{}", seen.y);
    let steps = seen.steps(1, 0, 2400);
    assert!(steps.iter().all(|s| (0..=2).contains(s)), "{steps:?}");
}

/// A finger goes left at 3 pads a second, on pad 50 and over the edge to pad 49 at 546 ms. The new
/// pad says 0 after 41 ms and counts from there. `on`: the finger goes on, and the pad says so 25 ms
/// later, behind at first as a real pad is.
fn left_over_an_edge(on: bool) -> Vec<(u64, Pad)> {
    let value = |ms: u64| -(ms as f32 * 0.003 * 171.0).round() as i32;
    let mut all = lies(50);
    all.extend((1..=40).map(|n| (RESTED + 6 * n, bend(value(6 * n)))));
    all.extend([(546, release(50)), (546, slide(64)), (546, press(49))]);
    all.push((587, bend(0)));
    if on {
        all.extend([(612, bend(-4)), (618, bend(-10)), (624, bend(-17))]);
        all.extend((7..=33).map(|n| (587 + 6 * n, bend(value(6 * n)))));
        all.push((790, release(49)));
    } else {
        all.push((1200, release(49)));
    }
    all
}

#[test]
fn sideways_over_an_edge_the_pointer_goes_on_without_a_hop() {
    let seen = play(&mut pad(), &left_over_an_edge(true));
    // 0.72 pads on the first pad, 0.72 from the edge on: 173 pixels
    assert!((-180..=-163).contains(&seen.x), "{}", seen.x);
    assert_eq!(seen.y, 0);
    // 5.8 pixels in 16 ms is its speed. Never back, never a hop, and in 48 ms it never stands
    let steps = seen.steps(0, 336, 784);
    assert!(steps.iter().all(|s| (-13..=0).contains(s)), "{steps:?}");
    let slowest = steps.windows(3).map(|w| -w.iter().sum::<i32>()).min();
    assert!(slowest >= Some(6), "{steps:?}");
}

#[test]
fn a_finger_that_stops_behind_an_edge_stops_the_pointer_soon() {
    let seen = play(&mut pad(), &left_over_an_edge(false));
    // for 41 ms nobody knows: on as it came. Then slower, to nothing
    let (from, to) = (seen.at(546).0, seen.at(700).0);
    assert!((-28..=-8).contains(&(to - from)), "{from} to {to}");
    assert_eq!(seen.x, to);
}

#[test]
fn a_fast_sweep_over_pads_that_say_nothing_is_one_pad_for_each_edge() {
    // 55 ms on each pad: none of them says a word about sideways
    let mut all = Vec::new();
    for (n, note) in (40..=43).enumerate() {
        let at = n as u64 * 60;
        all.extend([(at, slide(64)), (at, press(note)), (at + 55, release(note))]);
    }
    let seen = play(&mut pad(), &all);
    // half of the first pad, two whole ones and most of the last: 3.4 pads
    assert!((340..=430).contains(&seen.x), "{}", seen.x);
    assert_eq!((seen.y, seen.taps()), (0, 0));
    assert!(seen.steps(0, 0, 400).iter().all(|s| *s >= 0));
}

#[test]
fn a_finger_that_lands_on_an_edge_and_rolls_over_it_goes_nowhere() {
    let all = [
        (0, slide(64)),
        (0, press(50)),
        (30, release(50)),
        (30, slide(64)),
        (30, press(49)),
        (71, bend(0)),
        (400, release(49)),
    ];
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y, seen.buttons.len()), (0, 0, 0));
}

#[test]
fn a_finger_that_goes_up_stops_the_pointer() {
    let mut all = lies(50);
    all.extend(bends(RESTED, 0, 3, 30));
    all.push((486, release(50)));
    let seen = play(&mut pad(), &all);
    assert!(
        seen.x - seen.at(486).0 <= 6,
        "{} then {}",
        seen.at(486).0,
        seen.x
    );
    assert_eq!(seen.at(540).0, seen.x);
}

#[test]
fn a_finger_that_points_presses_no_button() {
    // measured: a finger that points presses with up to 74 of 127
    let mut all = lies(50);
    all.extend((1..=30).map(|n| (n * 20, force((n as u8 * 5).min(74)))));
    all.extend(bends(RESTED, 0, 3, 30));
    all.push((900, release(50)));
    assert_eq!(play(&mut pad(), &all).buttons, []);
}

/// A finger lands on pad 50 and presses firmly from 55 ms on.
fn presses() -> Vec<(u64, Pad)> {
    let mut all = lies(50);
    all.extend([(10, force(30)), (30, force(80)), (55, force(127))]);
    all
}

#[test]
fn a_firm_press_holds_the_button_and_a_light_finger_lets_go() {
    let mut all = presses();
    all.extend([(600, force(60)), (630, force(40)), (1000, release(50))]);
    let seen = play(&mut pad(), &all);
    // the press must be 50 ms old, and the finger light for 30 ms
    assert_eq!(seen.buttons, [(112, Out::Down), (672, Out::Up)]);
    assert_eq!((seen.x, seen.y), (0, 0));
}

#[test]
fn a_drag_goes_on_over_an_edge_and_ends_when_the_finger_goes() {
    let mut all = presses();
    all.extend(bends(RESTED, 0, -3, 40));
    // at an edge the pads say no pressure for a moment
    all.extend([(546, force(0)), (546, release(50)), (546, slide(64))]);
    all.extend([(546, press(49)), (547, force(127)), (587, bend(0))]);
    all.extend(bends(606, 0, -3, 20));
    all.extend([(760, force(0)), (760, release(49))]);
    let seen = play(&mut pad(), &all);
    assert_eq!(seen.buttons, [(112, Out::Down), (864, Out::Up)]);
    assert!(seen.x < -100, "{}", seen.x);
}

#[test]
fn after_a_press_the_pointer_waits_for_a_real_move() {
    let mut all = presses();
    // a finger that presses rolls: 6 of controller 74 there and back
    for n in 0..4 {
        all.extend([(150 + n * 40, slide(70)), (170 + n * 40, slide(64))]);
    }
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y), (0, 0));
    // then it goes 0.7 pads: 84 pixels, less the 14 that it must go first
    all.extend(bends(400, 0, 3, 40));
    let seen = play(&mut pad(), &all);
    near(seen.x, 69);
    assert_eq!(seen.y, 0);
}

#[test]
fn a_finger_that_sweeps_hard_presses_nothing() {
    // it lands with all its weight and is gone from the pad after 60 ms: 12 pads a second
    let mut all = vec![(0, slide(0)), (0, press(50)), (0, force(127))];
    all.extend(slides(0, 0, 12, 10));
    all.extend([(66, force(0)), (66, release(50)), (66, slide(0))]);
    all.extend([(66, press(58)), (67, force(127))]);
    all.extend(slides(66, 0, 12, 5));
    // and there it stops, as hard as it came: no press either, it must get light first
    all.push((900, release(58)));
    assert_eq!(play(&mut pad(), &all).buttons, []);
}

#[test]
fn a_press_far_away_ends_the_old_press_first() {
    let mut all = presses();
    all.extend([(300, force(0)), (300, release(50))]);
    all.extend([(340, slide(64)), (340, press(67)), (700, release(67))]);
    let seen = play(&mut pad(), &all);
    assert_eq!(seen.buttons, [(112, Out::Down), (340, Out::Up)]);
}

#[test]
fn without_mpe_each_pad_is_one_step() {
    let all = [
        (0, flat(50)),
        (200, release(50)),
        (200, flat(51)),
        (400, release(51)),
        (400, flat(59)),
        (700, release(59)),
    ];
    let seen = play(&mut pad(), &all);
    near(seen.x, 120);
    near(seen.y, 120);
    assert_eq!(seen.buttons, []);
}

#[test]
fn a_finger_too_late_beside_the_last_one_is_a_new_one() {
    let all = [
        (0, flat(50)),
        (100, release(50)),
        (250, flat(51)),
        (300, release(51)),
    ];
    let seen = play(&mut pad(), &all);
    assert_eq!((seen.x, seen.y, seen.taps()), (0, 0, 2));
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
        value: 127,
    };
    assert_eq!(t.hear(700, own), [None, None]);
    assert_eq!(t.tick(760)[0], Some(Out::Down));
}

#[test]
fn a_slow_finger_moves_the_pointer_less_than_a_fast_one() {
    // 0.51 pads, at 0.44 pads a second and at 4.4
    let way = |ms: u64| {
        let mut t = Touchpad::new(4, 0, 4, 4, Numbers::default());
        let mut all = lies(50);
        all.extend((1..=30).map(|n| (RESTED + n * ms, bend(3 * n as i32))));
        play(&mut t, &all).x
    };
    let (slow, fast) = (way(40), way(4));
    near(slow, 36);
    assert!(fast > slow * 2, "{slow} {fast}");
}

#[test]
fn numbers_that_are_nonsense_break_nothing() {
    let numbers = Numbers {
        pad: i32::MAX,
        bend: 0,
        slide: 0,
        still: 0,
        band: f32::NAN,
        mute_ms: u64::MAX,
        slow: f32::INFINITY,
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
        (5, press(41)),
        (6, slide(0)),
        (7, release(41)),
        (8, press(49)),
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

/// A recording of the pads of a real Push 3: lines of milliseconds and the bytes of the message.
fn recording(text: &str) -> Vec<(u64, Pad)> {
    let read = |line: &str| {
        let (at, hex) = line.split_once(' ')?;
        let byte = |n: usize| u8::from_str_radix(hex.get(2 * n..2 * n + 2)?, 16).ok();
        let (channel, one) = (byte(0)? & 15, byte(1)?);
        let pad = match (byte(0)? & 0xf0, byte(2)) {
            (0x90, Some(1..)) => Pad::Press { note: one, channel },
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
    text.lines().filter_map(read).collect()
}

/// The largest step of the pointer in 16 ms.
fn largest_step(seen: &Seen, to: u64) -> i32 {
    let steps = |n: usize| seen.steps(n, 0, to).into_iter().map(i32::abs).max();
    steps(0).max(steps(1)).unwrap_or(0)
}

/// 49 seconds of a finger that uses the touchpad as its owner does: short strokes on one or two
/// pads, five taps, and one firm press with a drag.
#[test]
fn a_real_hand_points_taps_and_presses() {
    let all = recording(include_str!("../../tests/pads/use.txt"));
    assert!(all.len() > 800);
    let mut t = Touchpad::new(0, 0, 8, 8, Numbers::default());
    let seen = play(&mut t, &all);
    // the five taps, each said 60 ms after its finger went. Before, two of them were no taps: the
    // finger rolled by 7 of controller 74
    let taps: Vec<u64> = seen
        .buttons
        .iter()
        .filter(|b| b.1 == Out::Tap)
        .map(|b| b.0)
        .collect();
    assert_eq!(taps.len(), 5, "{:?}", seen.buttons);
    for (tap, up) in taps.iter().zip([32_647, 33_850, 35_059, 36_456, 37_741]) {
        assert!((up + 60..up + 90).contains(tap), "{tap} after {up}");
    }
    assert_eq!(seen.at(32_600), seen.at(38_900), "a tap moves nothing");
    // one press: it began at 39.06 s and was firm 40 ms later. The finger went at 41.04 s. Before,
    // two strokes that only pointed (with 74 of 127 at most) held the button too
    let other: Vec<(u64, Out)> = seen
        .buttons
        .iter()
        .copied()
        .filter(|b| b.1 != Out::Tap)
        .collect();
    assert_eq!(other.len(), 2, "{other:?}");
    assert!(
        other[0].1 == Out::Down && (39_100..39_200).contains(&other[0].0),
        "{other:?}"
    );
    assert!(
        other[1].1 == Out::Up && (41_038..41_200).contains(&other[1].0),
        "{other:?}"
    );
    // a flick of 0.66 pads in 113 ms: 66 pixels before, which is slow for so fast a finger
    let flick = seen.at(20_578).0 - seen.at(20_900).0;
    assert!((100..=170).contains(&flick), "{flick}");
    // a stroke up over an edge and one down: before, the pointer stood for 32 and 48 ms on its way
    for (from, to) in [(26_105, 26_772), (28_335, 29_093)] {
        let went = (seen.at(to).1 - seen.at(from).1).abs();
        assert!((220..=300).contains(&went), "{went}");
        let steps = seen.steps(1, from + 80, to - 250);
        assert!(steps.iter().all(|s| *s != 0), "{from}: {steps:?}");
    }
    // and nowhere a hop: before, 64 pixels at one edge
    assert!(
        largest_step(&seen, 49_000) <= 30,
        "{}",
        largest_step(&seen, 49_000)
    );
}

/// A finger on a real Push 3, 48 seconds over all 64 pads: up and down, sideways, diagonals, light
/// and hard, most of it fast.
#[test]
fn a_real_finger_that_sweeps_moves_the_pointer_as_it_moved() {
    let all = recording(include_str!("../../tests/pads/slides.txt"));
    assert!(all.len() > 8000);
    let mut t = Touchpad::new(0, 0, 8, 8, plain());
    let seen = play(&mut t, &all);
    assert_eq!(seen.buttons, [], "it slid all the time, often hard");
    // each edge: when, and which way. A new touch, a turn or a corner begins a new sweep
    let mut sweeps: Vec<Vec<(u64, (i32, i32))>> = vec![vec![]];
    let (mut last, mut end) = (None, 0);
    for (at, pad) in &all {
        match *pad {
            Pad::Release { .. } => end = *at,
            Pad::Press { note, .. } => {
                let step = last
                    .and_then(|old| beside(old, note))
                    .filter(|step| at - end <= 100 && step.0 * step.1 == 0);
                let same = sweeps
                    .last()
                    .and_then(|s| s.last())
                    .is_none_or(|l| Some(l.1) == step);
                match step {
                    Some(step) if same => sweeps.last_mut().unwrap().push((*at, step)),
                    Some(step) => sweeps.push(vec![(*at, step)]),
                    None => sweeps.push(vec![]),
                }
                last = Some(note);
            }
            _ => {}
        }
    }
    // from the first edge of a sweep to its last one is a pad for each edge between them
    let mut wrong: Vec<i32> = Vec::new();
    for sweep in sweeps.iter().filter(|s| s.len() >= 4) {
        let (first, last) = (sweep[0], sweep[sweep.len() - 1]);
        let (from, to) = (seen.at(first.0), seen.at(last.0));
        let went = (to.0 - from.0) * first.1.0 + (to.1 - from.1) * first.1.1;
        let right = (sweep.len() as i32 - 1) * 120;
        wrong.push((went - right) * 100 / right);
    }
    wrong.sort();
    assert!(wrong.len() > 40, "{}", wrong.len());
    let middle = wrong[wrong.len() / 2];
    assert!((-8..=8).contains(&middle), "{wrong:?}");
    assert!(wrong[0] >= -30 && wrong[wrong.len() - 1] <= 35, "{wrong:?}");
    // 34.3 to 34.7 s is a diagonal: no stairs. In each 100 ms it goes both ways
    for at in (34_340..34_640).step_by(100) {
        let ((x0, y0), (x1, y1)) = (seen.at(at), seen.at(at + 100));
        assert!(
            (x1 - x0).abs() > 10 && (y1 - y0).abs() > 10,
            "at {at}: {x0},{y0} to {x1},{y1}"
        );
    }
}
