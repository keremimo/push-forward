use super::*;
use std::thread::sleep;

const SIZE: (i32, i32) = (1200, 700);

/// A layout whose window is open: 1200 x 700 pixels, never open before, and the program knows where
/// the mouse is.
fn open() -> State {
    let mut s = State::new(1, "0/1/Bass".into(), true, Feel::default());
    s.opened(SIZE, None);
    assert_eq!(s.take(), "strip 0 0 100\nat 480 80\n");
    s
}

fn turn(s: &mut State, knob: u8, steps: &[u8]) {
    for step in steps {
        assert_eq!(s.key(knob, *step, false), None);
    }
}

#[test]
fn a_new_place_is_the_top_left_with_the_mouse_in_the_picture() {
    let new = Place::new(SIZE);
    let top_left = Place {
        pointer: (480, 80),
        part: (0, 0),
        zoom: 100,
    };
    assert_eq!(new, top_left);
    // a window that is smaller than the screen is in the middle of it
    let small = Place::new((400, 100));
    assert_eq!((small.pointer, small.part), ((200, 50), (-280, -30)));
    assert_eq!(on_screen(small.pointer, small.part, small.zoom), (480, 80));
    // no window at all, or a size that says nothing
    for size in [(0, 0), (-5, -5), (i32::MAX, i32::MAX), (i32::MIN, 1)] {
        let place = Place::new(size);
        assert!(place.pointer.0 >= 0 && place.pointer.1 >= 0, "{size:?}");
    }
}

#[test]
fn the_part_follows_the_mouse_and_moves_as_little_as_it_can() {
    // in the middle: it stays
    assert_eq!(follow((0, 0), (480, 80), SIZE, 100), (0, 0));
    assert_eq!(follow((100, 300), (500, 380), SIZE, 100), (100, 300));
    // near the right edge of the picture: the mouse keeps 160 pixels to it
    assert_eq!(follow((0, 0), (900, 80), SIZE, 100), (100, 0));
    assert_eq!(follow((0, 0), (480, 130), SIZE, 100), (0, 10));
    // the corner of the window is the corner of the picture
    assert_eq!(follow((0, 0), (1199, 699), SIZE, 100), (240, 540));
    assert_eq!(follow((240, 540), (0, 0), SIZE, 100), (0, 0));
    // twice as large: half as much of the window, and the edge is half as wide there
    assert_eq!(follow((0, 0), (480, 80), SIZE, 200), (80, 20));
    assert_eq!(follow((0, 0), (1199, 699), SIZE, 200), (720, 620));
    // half as large: this window is not as wide as the picture then
    assert_eq!(follow((0, 0), (480, 80), SIZE, 50), (-360, 0));
    assert_eq!(follow((0, 0), (480, 699), SIZE, 50), (-360, 380));
    // numbers that say nothing break nothing
    for wild in [i32::MIN, -1, 0, i32::MAX] {
        follow((wild, wild), (wild, wild), (wild, wild), 0);
        follow((wild, 0), (0, wild), SIZE, u32::MAX);
        on_screen((wild, 0), (0, wild), u32::MAX);
    }
    assert_eq!(on_screen((500, 100), (100, 50), 200), (800, 100));
    assert_eq!(on_screen((i32::MAX, 0), (i32::MIN, 0), 200).0, i32::MAX);
}

#[test]
fn nothing_is_said_before_the_window_is_open() {
    let mut s = State::new(1, "key".into(), true, Feel::default());
    assert_eq!(s.line, LOOKING);
    turn(&mut s, CC_ENCODER_1, &[1, 5]);
    s.key(CC_SCREEN_BOT_1, 127, false);
    s.key(CC_SCREEN_BOT_3, 127, false);
    s.key(CC_SCREEN_BOT_4, 127, false);
    s.key(CC_JOG_WHEEL, 1, false);
    s.pad(Pad::Press {
        note: NOTES.left,
        channel: 1,
        velocity: 90,
    });
    assert!(!s.waits());
    assert_eq!(s.take(), "");
    // the first lines tell the program where the part and the mouse are
    s.opened(SIZE, None);
    assert!(s.waits() && s.line.is_empty());
    assert_eq!(s.take(), "strip 0 0 100\nat 480 80\n");
    // CLICK was pressed before: it is not down for the program, so it does not go up either
    s.key(CC_SCREEN_BOT_1, 0, false);
    assert_eq!(s.take(), "");
    assert_eq!(s.lights()[3], LIT, "and HOLD did not stick");
}

#[test]
fn knobs_move_the_mouse_and_moves_that_follow_each_other_are_one() {
    let mut s = open();
    turn(&mut s, CC_ENCODER_1, &[1, 2]);
    assert_eq!(s.take(), "at 492 80\n");
    // to the right is up
    turn(&mut s, CC_ENCODER_2, &[1, 127, 127]);
    assert_eq!(s.take(), "at 492 84\n");
    turn(&mut s, CC_ENCODER_2, &[3]);
    assert_eq!(s.take(), "at 492 72\n");
    // a click between two moves keeps its place among them
    turn(&mut s, CC_ENCODER_1, &[1]);
    s.key(CC_SCREEN_BOT_1, 127, false);
    turn(&mut s, CC_ENCODER_1, &[1, 1]);
    s.key(CC_SCREEN_BOT_1, 0, false);
    assert_eq!(s.take(), "at 496 72\ndown 1\nat 504 72\nup 1\n");
    // a knob that Live uses for the device is not ours
    turn(&mut s, CC_ENCODER_3, &[1, 127]);
    assert_eq!(s.take(), "");
}

#[test]
fn the_picture_goes_with_the_mouse_and_costs_two_lines_however_far() {
    let mut s = open();
    turn(&mut s, CC_ENCODER_1, &[25; 4]); // 400 pixels to the right
    assert_eq!(s.take(), "at 880 80\nstrip 80 0 100\n");
    assert_eq!(s.place.part, (80, 0));
    // at the edge of the window it stops, and so does the picture
    turn(&mut s, CC_ENCODER_1, &[63; 10]);
    turn(&mut s, CC_ENCODER_2, &[65; 10]);
    assert_eq!(s.take(), "strip 240 540 100\nat 1199 699\n");
    turn(&mut s, CC_ENCODER_1, &[63]);
    assert_eq!(s.take(), "", "nothing new to say");
}

#[test]
fn zoom_keeps_the_mouse_where_it_is_on_the_screen() {
    let mut s = open();
    let on = |s: &State| on_screen(s.place.pointer, s.place.part, s.place.zoom);
    assert_eq!(on(&s), (480, 80));
    s.key(CC_SCREEN_BOT_3, 127, false);
    assert_eq!(s.take(), "strip 240 40 200\n");
    assert_eq!(on(&s), (480, 80));
    // one step of a knob is 4 pixels of the screen: 2 of the window now
    turn(&mut s, CC_ENCODER_1, &[1]);
    assert_eq!(s.take(), "at 482 80\n");
    // a finger that moves one pixel of the screen at a time loses nothing
    s.touch(Out::Move { dx: 1, dy: 0 });
    assert_eq!(s.take(), "");
    s.touch(Out::Move { dx: 1, dy: 0 });
    assert_eq!(s.take(), "at 483 80\n");
    // half as large: the whole width fits, so the window is in the middle
    s.key(CC_SCREEN_BOT_3, 127, false);
    assert_eq!(s.take(), "strip -360 0 50\n");
    turn(&mut s, CC_ENCODER_1, &[1]);
    assert_eq!(s.take(), "at 491 80\n");
    // and back to the start
    s.key(CC_SCREEN_BOT_3, 127, false);
    assert_eq!(s.place.zoom, 100);
    assert!(s.take().starts_with("strip "));
    // letting go of the button does nothing
    s.key(CC_SCREEN_BOT_3, 0, false);
    assert_eq!(s.take(), "");
}

#[test]
fn click_hold_and_the_wheel_share_one_mouse_button() {
    let mut s = open();
    s.key(CC_SCREEN_BOT_1, 127, false);
    s.key(CC_SCREEN_BOT_1, 0, false);
    assert_eq!(s.take(), "down 1\nup 1\n");
    s.key(CC_JOG_PRESS, 127, false);
    s.key(CC_JOG_PRESS, 0, false);
    assert_eq!(s.take(), "down 1\nup 1\n");
    // HOLD keeps it down until the next press, to drag with knobs or pads
    s.key(CC_SCREEN_BOT_4, 127, false);
    s.key(CC_SCREEN_BOT_4, 0, false);
    assert_eq!((s.take().as_str(), s.lights()[3]), ("down 1\n", AMBER_LIT));
    turn(&mut s, CC_ENCODER_1, &[2]);
    // CLICK and the left pad change nothing while it is held
    s.key(CC_SCREEN_BOT_1, 127, false);
    s.key(CC_SCREEN_BOT_1, 0, false);
    s.touch(Out::Down(Button::Left));
    s.touch(Out::Up(Button::Left));
    assert_eq!(s.take(), "at 488 80\n");
    s.key(CC_SCREEN_BOT_4, 127, false);
    assert_eq!((s.take().as_str(), s.lights()[3]), ("up 1\n", LIT));
}

#[test]
fn a_button_that_was_held_goes_up_when_the_window_comes_again() {
    let mut s = open();
    s.key(CC_SCREEN_BOT_4, 127, false);
    s.key(CC_SCREEN_BOT_4, 0, false);
    assert_eq!((s.take().as_str(), s.lights()[3]), ("down 1\n", AMBER_LIT));
    // the window went to rest and is awake again: nothing drags by itself from now on
    s.opened(SIZE, None);
    assert_eq!(s.take(), "up 1\nstrip 0 0 100\nat 480 80\n");
    assert_eq!(s.lights()[3], LIT);
    turn(&mut s, CC_ENCODER_1, &[2]);
    assert_eq!(s.take(), "at 488 80\n");
}

#[test]
fn the_big_wheel_is_the_mouse_wheel() {
    let mut s = open();
    // to the right is down, as in a list
    turn(&mut s, CC_JOG_WHEEL, &[1, 1, 1]);
    assert_eq!(s.take(), "wheel -3\n");
    turn(&mut s, CC_JOG_WHEEL, &[127]);
    assert_eq!(s.take(), "wheel 1\n");
    // there and back is nothing
    turn(&mut s, CC_JOG_WHEEL, &[1, 127]);
    assert_eq!(s.take(), "");
    // a move between two turns keeps them apart
    turn(&mut s, CC_JOG_WHEEL, &[1]);
    turn(&mut s, CC_ENCODER_1, &[1]);
    turn(&mut s, CC_JOG_WHEEL, &[1]);
    assert_eq!(s.take(), "wheel -1\nat 484 80\nwheel -1\n");
}

#[test]
fn the_pads_beside_the_stick_are_the_buttons_of_the_mouse() {
    let mut s = open();
    assert_eq!(s.lights(), [LIT, LIT, LIT, LIT, 0, 0, 0, LIT]);
    // up on the pad is up on the screen
    s.touch(Out::Move { dx: 10, dy: 5 });
    assert_eq!(s.take(), "at 490 75\n");
    s.touch(Out::Down(Button::Left));
    assert_eq!(s.take(), "down 1\n");
    s.touch(Out::Down(Button::Right));
    assert_eq!(s.take(), "down 3\n");
    let shot = s.shot(None, Instant::now());
    assert!(shot.down && shot.right && !shot.wheel);
    s.touch(Out::Up(Button::Left));
    s.touch(Out::Up(Button::Right));
    assert_eq!(s.take(), "up 1\nup 3\n");
    // the middle one is a click, nothing holds it
    s.touch(Out::Down(Button::Middle));
    s.touch(Out::Up(Button::Middle));
    assert_eq!(s.take(), "down 2\nup 2\n");
    // the stick as the wheel: steps that follow each other are one line
    s.touch(Out::Wheel(2));
    s.touch(Out::Wheel(1));
    assert_eq!(s.take(), "wheel 3\n");
    // RIGHT below the screen is the right button too. It is down while one of the two holds it
    s.key(CC_SCREEN_BOT_2, 127, false);
    assert_eq!(s.take(), "down 3\n");
    s.touch(Out::Down(Button::Right));
    s.key(CC_SCREEN_BOT_2, 0, false);
    assert_eq!(s.take(), "");
    s.touch(Out::Up(Button::Right));
    assert_eq!(s.take(), "up 3\n");
}

/// A finger lands as the Push says it: its place on the pad, then the note.
fn land(s: &mut State, at: u64, note: u8, channel: u8) {
    s.pad_at(at, Pad::Slide { channel, value: 64 });
    let velocity = 40;
    s.pad_at(
        at,
        Pad::Press {
            note,
            channel,
            velocity,
        },
    );
}

/// Pictures until `to`, one every 16 ms.
fn pictures(s: &mut State, from: u64, to: u64) {
    for at in (from..=to).step_by(16) {
        s.tick_at(at);
    }
}

#[test]
fn the_corner_pad_is_the_stick_and_the_pads_of_live_are_nothing_here() {
    let mut s = open();
    // the times are made up, in milliseconds: no test waits, and none depends on a busy computer.
    // A finger on the stick goes 1.5 mm to the right of where it landed, and stays: the pointer
    // goes right, on and on
    land(&mut s, 0, NOTES.stick, 1);
    pictures(&mut s, 16, 300);
    assert_eq!(s.take(), "");
    s.pad_at(
        300,
        Pad::Bend {
            channel: 1,
            value: 9,
        },
    );
    pictures(&mut s, 316, 1300);
    s.pad_at(1300, Pad::Release { note: NOTES.stick });
    // how fast is the stick's own matter (push-midi), and changes with what hands say of it. Here
    // only: it goes, and not so far that the view must go with it
    let went = s.place.pointer.0 - 480;
    assert!((50..=400).contains(&went), "{went}");
    assert_eq!(s.place.pointer.1, 80, "and not up or down");
    assert_eq!(s.take(), format!("at {} 80\n", 480 + went));
    // in the air the pointer stands
    pictures(&mut s, 1316, 1600);
    assert_eq!(s.take(), "");
    // the three pads beside it
    let mut press = |at: u64, note: u8| {
        land(&mut s, at, note, 2);
        s.pad_at(at + 100, Pad::Release { note });
        pictures(&mut s, at + 116, at + 300);
        s.take()
    };
    assert_eq!(press(2000, NOTES.left), "down 1\nup 1\n");
    assert_eq!(press(3000, NOTES.right), "down 3\nup 3\n");
    // the wheel's pad alone and short is the middle button
    assert_eq!(press(4000, NOTES.scroll), "down 2\nup 2\n");
    // Live plays all the others
    for (at, note) in (5000..).step_by(1000).zip([36, 41, 49, 52, 58, 59, 99]) {
        assert_eq!(press(at, note), "", "{note}");
    }
}

#[test]
fn the_wheels_pad_and_the_stick_turn_the_wheel() {
    let mut s = open();
    land(&mut s, 0, NOTES.stick, 1);
    land(&mut s, 200, NOTES.scroll, 2);
    assert!(s.shot(None, Instant::now()).wheel, "the pointer says so");
    // the stick up: the wheel up, and the pointer stands
    s.pad_at(
        300,
        Pad::Slide {
            channel: 1,
            value: 90,
        },
    );
    pictures(&mut s, 316, 1300);
    let said = s.take();
    let steps: i32 = said
        .trim()
        .strip_prefix("wheel ")
        .and_then(|n| n.parse().ok())
        .expect(&said);
    assert!((5..=40).contains(&steps), "{said}");
    assert_eq!(s.place.pointer, (480, 80));
    s.pad_at(1300, Pad::Release { note: NOTES.scroll });
    s.pad_at(1300, Pad::Release { note: NOTES.stick });
    pictures(&mut s, 1316, 1600);
    // the wheel can have turned one more step until the finger went
    let after = s.take();
    assert!(
        !after.contains("down") && !after.contains("up"),
        "no click of the middle button: the wheel was used. {after}"
    );
    assert!(!s.shot(None, Instant::now()).wheel);
}

#[test]
fn a_window_that_goes_lets_the_buttons_go() {
    let held = || {
        let mut s = open();
        s.touch(Out::Down(Button::Left));
        s.touch(Out::Down(Button::Right));
        assert_eq!(s.take(), "down 1\ndown 3\n");
        let shot = s.shot(None, Instant::now());
        assert!(shot.down && shot.right);
        s
    };
    // the window goes while fingers press: no button is held for ever
    let mut s = held();
    s.closed();
    let shot = s.shot(None, Instant::now());
    assert!(!shot.down && !shot.right);
    // it comes again while they press: the program may still have them, and gets them up first
    let mut s = held();
    s.opened(SIZE, None);
    assert_eq!(s.take(), "up 1\nup 3\nstrip 0 0 100\nat 480 80\n");
    // the fingers go later: nothing more to say
    s.touch(Out::Up(Button::Left));
    s.touch(Out::Up(Button::Right));
    assert_eq!(s.take(), "");
}

#[test]
fn without_the_pads_the_knobs_still_work() {
    let mut s = State::new(1, "key".into(), false, Feel::default());
    let now = Instant::now();
    assert_eq!(s.shot(None, now).notice, NO_PADS);
    assert_eq!(s.shot(None, now + NOTICE).notice, "");
    s.opened(SIZE, None);
    s.take();
    assert_eq!(s.lights(), [LIT, LIT, LIT, LIT, 0, 0, 0, LIT]);
    // all pads are Live's: the left one of ours is no button
    land(&mut s, 0, NOTES.left, 1);
    s.pad_at(50, Pad::Release { note: NOTES.left });
    s.tick_at(300);
    assert_eq!(s.take(), "");
    // RIGHT below the screen works all the same
    s.key(CC_SCREEN_BOT_2, 127, false);
    s.key(CC_SCREEN_BOT_2, 0, false);
    assert_eq!(s.take(), "down 3\nup 3\n");
    // and knobs 3 and 4 have no stick to set
    turn(&mut s, CC_ENCODER_3, &[60]);
    turn(&mut s, CC_ENCODER_4, &[60]);
    assert_eq!(
        (s.feel, s.shot(None, now).notice.as_str()),
        (Feel::default(), NO_PADS)
    );
    // but playing is a touch: the layout stays open
    let before = s.touched;
    sleep(Duration::from_millis(5));
    s.pad(Pad::Press {
        note: 36,
        channel: 0,
        velocity: 90,
    });
    s.tick();
    assert!(s.touched > before);
    assert_eq!(s.take(), "");
    turn(&mut s, CC_ENCODER_1, &[1]);
    assert_eq!(s.take(), "at 484 80\n");
}

#[test]
fn which_buttons_end_the_layout() {
    let mut s = open();
    assert_eq!(s.key(CC_SCREEN_BOT_8, 127, false), Some(Leave::Live));
    assert_eq!(s.key(CC_SCREEN_BOT_8, 0, false), None);
    assert_eq!(s.key(CC_DEVICE_VIEW, 127, false), Some(Leave::Device));
    assert_eq!(s.key(CC_DEVICE_VIEW, 0, false), None);
    // Help: when it is let go, as a long press is Home's. With Shift it is Home's too
    assert_eq!(s.key(CC_HELP, 127, false), None);
    assert_eq!(s.key(CC_HELP, 0, false), Some(Leave::Live));
    assert_eq!(s.key(CC_HELP, 0, true), None);
    // another view of Push: Live gets the press
    for cc in [CC_MIXER_VIEW, CC_CLIP_VIEW, CC_SETTINGS, CC_ADD, CC_SET] {
        assert_eq!(s.key(cc, 127, false), Some(Leave::Button(cc)), "{cc}");
        assert_eq!(s.key(cc, 0, false), None);
    }
    // what Live still gets, and what has no use here
    for cc in [CC_PLAY, CC_NOTE, CC_SESSION, CC_SHIFT, CC_SCREEN_BOT_5] {
        assert_eq!(s.key(cc, 127, false), None, "{cc}");
        assert_eq!(s.key(cc, 0, false), None);
    }
    assert_eq!(s.take(), "");
}

#[test]
fn a_picture_of_another_part_goes_to_its_place_and_the_pointer_never_waits() {
    let mut s = open();
    let now = Instant::now();
    let head = |x: i32, y: i32, zoom: u32| Head {
        count: 2,
        x,
        y,
        zoom,
        width: 1200,
        height: 700,
        over: false,
    };
    // the picture is of the part that the player is at
    let shot = s.shot(Some(&head(0, 0, 100)), now);
    assert_eq!((shot.pointer, shot.at), (Some((480, 80)), (0, 0)));
    // to the right, into the edge: the part goes with the mouse
    s.step(350, 0);
    assert_eq!((s.place.pointer, s.place.part), ((830, 80), (30, 0)));
    // the picture is still the old one. It is 30 pixels further left now, and the mouse is where
    // it is: 160 pixels from the edge, at once
    let shot = s.shot(Some(&head(0, 0, 100)), now);
    assert_eq!((shot.pointer, shot.at), (Some((800, 80)), (-30, 0)));
    // the next picture is of the new part: nothing on the screen moves when it comes
    let next = s.shot(Some(&head(30, 0, 100)), now);
    assert_eq!((next.pointer, next.at), (Some((800, 80)), (0, 0)));
    // down too, and at twice the size a pixel of the window is two of the screen
    s.step(0, 100);
    assert_eq!(s.place.part, (30, 60));
    let shot = s.shot(Some(&head(30, 0, 100)), now);
    assert_eq!((shot.pointer, shot.at), (Some((800, 120)), (0, -60)));
    let mut s = open();
    s.key(CC_SCREEN_BOT_3, 127, false);
    assert_eq!(s.place.zoom, 200);
    let part = s.place.part;
    s.step(400, 0);
    let went = s.place.part.0 - part.0;
    assert!(went > 0, "{went}");
    let shot = s.shot(Some(&head(part.0, part.1, 200)), now);
    assert_eq!(shot.at, (-2 * went, 0));
    // numbers that say nothing break nothing
    for wild in [i32::MIN, -1, i32::MAX] {
        s.shot(Some(&head(wild, wild, 200)), now);
    }
}

#[test]
fn knob_3_sets_the_speed_of_the_stick() {
    // the way of the pointer in one second, with the finger 1.5 mm from the stick: at the fastest
    // step it still ends inside the window. `at`: the stick's clock never goes back
    let way = |s: &mut State, at: u64| {
        s.opened(SIZE, None);
        let from = s.place.pointer.0;
        land(s, at, NOTES.stick, 1);
        let bend = Pad::Bend {
            channel: 1,
            value: 9,
        };
        s.pad_at(at + 300, bend);
        pictures(s, at + 316, at + 1300);
        s.pad_at(at + 1300, Pad::Release { note: NOTES.stick });
        s.place.pointer.0 - from
    };
    let mut s = open();
    // a little turn is none: the knob counts fine steps
    turn(&mut s, CC_ENCODER_3, &[1, 1, 1]);
    assert_eq!(
        (s.feel.speed, s.shot(None, Instant::now()).notice.as_str()),
        (SPEED, "")
    );
    turn(&mut s, CC_ENCODER_3, &[9]);
    assert_eq!(s.feel.speed, SPEED + 1);
    assert_eq!(s.shot(None, Instant::now()).notice, "Stick speed 6 of 9");
    // to the left is slower, and both ends are ends
    turn(&mut s, CC_ENCODER_3, &[116; 30]);
    assert_eq!(s.shot(None, Instant::now()).notice, "Stick speed 1 of 9");
    let slow = way(&mut s, 0);
    turn(&mut s, CC_ENCODER_3, &[60; 10]);
    assert_eq!(s.shot(None, Instant::now()).notice, "Stick speed 9 of 9");
    let fast = way(&mut s, 2000);
    // 40 and 244 parts of a hundred of the stick's own speed, whatever that is
    let times = fast as f32 / slow as f32;
    assert!(slow > 20 && (5.6..=6.6).contains(&times), "{slow} {fast}");
    // a new layout has the speed that it is given: the player's of the last time
    let mut next = State::new(2, "key".into(), true, s.feel);
    assert_eq!(way(&mut next, 0), fast);
    // and a number that says nothing is the fastest, no more
    let wild = Feel {
        speed: 900,
        curve: 900,
        mouse: 900,
    };
    assert_eq!(
        State::new(3, "key".into(), true, wild).feel,
        Feel {
            speed: SPEEDS.len() - 1,
            curve: CURVES.len() - 1,
            mouse: MOUSE_SPEEDS.len() - 1
        }
    );
}

#[test]
fn knob_4_sets_how_the_speed_grows() {
    // the way of the pointer in one second, with the finger 1.5 mm from the stick: near it
    let way = |s: &mut State, at: u64| {
        s.opened(SIZE, None);
        let from = s.place.pointer.0;
        land(s, at, NOTES.stick, 1);
        let bend = Pad::Bend {
            channel: 1,
            value: 9,
        };
        s.pad_at(at + 300, bend);
        pictures(s, at + 316, at + 1300);
        s.pad_at(at + 1300, Pad::Release { note: NOTES.stick });
        s.place.pointer.0 - from
    };
    let mut s = open();
    let own = way(&mut s, 0);
    turn(&mut s, CC_ENCODER_4, &[1, 1, 1]);
    assert_eq!(s.feel.curve, CURVE);
    // to the left: less of it. At the end the speed grows evenly, and near the stick the pointer is
    // faster than before
    turn(&mut s, CC_ENCODER_4, &[116; 30]);
    assert_eq!(
        s.shot(None, Instant::now()).notice,
        "Stick acceleration 1 of 5"
    );
    let even = way(&mut s, 2000);
    turn(&mut s, CC_ENCODER_4, &[60; 10]);
    assert_eq!(
        s.shot(None, Instant::now()).notice,
        "Stick acceleration 5 of 5"
    );
    let steep = way(&mut s, 4000);
    assert!(steep < own && own < even, "{steep} {own} {even}");
    // the speed of knob 3 is as it was, and the next layout has both
    assert_eq!(s.feel.speed, SPEED);
    assert_eq!(State::new(2, "key".into(), true, s.feel).feel, s.feel);
}

#[test]
fn what_a_picture_is_made_of() {
    let mut s = open();
    let now = Instant::now();
    let first = s.shot(None, now);
    assert_eq!((first.pointer, first.count), (Some((480, 80)), None));
    assert!(first.names, "they show at the start");
    assert!(!s.shot(None, now + NAMES).names);
    assert_eq!(first.zoom, 100);
    // the picture that is there has another zoom than we asked for last: the mouse is drawn where
    // it is on that one, and the picture stays where it is
    let head = Head {
        count: 4,
        x: 100,
        y: 20,
        zoom: 200,
        width: 1200,
        height: 700,
        over: false,
    };
    let other = s.shot(Some(&head), now);
    assert_eq!((other.pointer, other.count), (Some((760, 120)), Some(4)));
    assert_eq!(other.at, (0, 0));
    assert_ne!(first, other);
    // a press of a button below the screen shows the names again
    let later = Instant::now() + NAMES;
    s.key(CC_SCREEN_BOT_5, 127, false);
    assert!(s.shot(None, Instant::now()).names);
    assert!(!s.shot(None, later + NAMES).names);
    // the mouse button shows
    s.key(CC_SCREEN_BOT_4, 127, false);
    let held = s.shot(None, now);
    assert!(held.down && held.held);
    // a line in place of the picture: no mouse, and no picture below it
    s.closed();
    s.line = "The plugin's window has closed.".into();
    let none = s.shot(Some(&head), now);
    assert_eq!((none.pointer, none.count, none.down), (None, None, false));
    // a notice goes by itself
    s.notice("Close the plugin's menu first.");
    assert_eq!(
        s.shot(None, Instant::now()).notice,
        "Close the plugin's menu first."
    );
    assert_eq!(s.shot(None, Instant::now() + NOTICE).notice, "");
}

#[test]
fn the_place_of_another_day_and_the_place_of_today() {
    let mut s = State::new(1, "key".into(), true, Feel::default());
    let saved = Place {
        pointer: (500, 550),
        part: (200, 500),
        zoom: 200,
    };
    s.opened(SIZE, Some(saved));
    assert_eq!(s.place, saved);
    assert_eq!(s.take(), "strip 200 500 200\nat 500 550\n");
    turn(&mut s, CC_ENCODER_1, &[5]);
    s.key(CC_SCREEN_BOT_4, 127, false);
    let today = s.place;
    assert_eq!(s.take(), "at 510 550\ndown 1\n");
    // the window went and came again: the player is where they were, and no button is down
    s.closed();
    assert!(!s.open && s.window.is_none() && !s.waits());
    assert_eq!(s.lights()[3], LIT);
    turn(&mut s, CC_ENCODER_1, &[5]);
    s.opened(SIZE, Some(saved));
    assert_eq!(s.place, today);
    assert_eq!(s.take(), "strip 200 500 200\nat 510 550\n");
    s.key(CC_SCREEN_BOT_4, 127, false);
    assert_eq!(s.take(), "down 1\n");
}

#[test]
fn a_question_away_from_the_window_takes_the_mouse_there() {
    let mut closed = State::new(1, "key".into(), true, Feel::default());
    closed.look_at((1279, 812));
    assert_eq!(closed.take(), "", "no window, nothing to look at");

    let mut s = open();
    // the player drags a knob of the plugin with HOLD
    s.key(CC_SCREEN_BOT_4, 127, false);
    assert_eq!(s.take(), "down 1\n");
    // the program: the mouse reaches more now, and a question stands in the middle of Live's screen
    s.resized((1363, 844));
    assert_eq!(s.take(), "");
    s.look_at((1279, 812));
    assert_eq!(s.place.pointer, (1279, 812));
    // the drag ends, and the picture is where the question is: as far right and down as it goes
    assert_eq!(s.take(), "up 1\nstrip 403 684 100\nat 1279 812\n");
    assert_eq!(s.lights()[3], LIT, "nothing is held any more");
    let shot = s.shot(None, Instant::now());
    assert_eq!(shot.notice, ASKS);
    // a place outside of all that the mouse reaches: inside
    s.look_at((5000, -3));
    assert_eq!(s.place.pointer, (1362, 0));
}

#[test]
fn a_window_of_another_size_keeps_the_mouse_inside() {
    let mut s = State::new(1, "key".into(), true, Feel::default());
    let saved = Place {
        pointer: (500, 550),
        part: (200, 500),
        zoom: 200,
    };
    // smaller than the day before
    s.opened((300, 100), Some(saved));
    let small = Place {
        pointer: (299, 99),
        part: (-90, 20),
        zoom: 200,
    };
    assert_eq!(s.place, small);
    assert_eq!(s.take(), "strip -90 20 200\nat 299 99\n");
    // the plugin makes it larger: nothing moves. Smaller: the mouse comes along
    s.resized(SIZE);
    assert_eq!(s.take(), "strip 0 39 200\n");
    s.resized(SIZE);
    assert_eq!(s.take(), "");
    s.resized((200, 50));
    assert_eq!(s.place.pointer, (199, 49));
    assert_eq!(s.take(), "strip -140 -15 200\nat 199 49\n");
    // a place that the file made up
    let wild = Place {
        pointer: (i32::MAX, i32::MIN),
        part: (i32::MIN, i32::MAX),
        zoom: 50,
    };
    let mut s = State::new(1, "key".into(), true, Feel::default());
    s.opened(SIZE, Some(wild));
    assert_eq!(s.place.pointer, (1199, 0));
    turn(&mut s, CC_ENCODER_1, &[63, 65]);
}

#[test]
fn lines_that_nobody_takes_do_not_pile_up() {
    let mut s = open();
    for _ in 0..LINES * 2 {
        s.key(CC_SCREEN_BOT_1, 127, false);
        s.key(CC_SCREEN_BOT_1, 0, false);
    }
    assert!(s.lines.len() <= LINES + 1, "{}", s.lines.len());
    assert_eq!(
        s.lines.last(),
        Some(&Line::Up(1)),
        "the button is up at the end"
    );
    // the same with both buttons, in turns: each is up at the end, and said once
    for _ in 0..LINES * 2 {
        s.key(CC_SCREEN_BOT_1, 127, false);
        s.key(CC_SCREEN_BOT_2, 127, false);
        s.key(CC_SCREEN_BOT_1, 0, false);
        s.key(CC_SCREEN_BOT_2, 0, false);
    }
    assert!(s.lines.len() <= LINES + 2, "{}", s.lines.len());
    assert_eq!(s.lines[s.lines.len() - 2..], [Line::Up(1), Line::Up(3)]);
    // one request takes what fits, the next one the rest
    let mut s = open();
    for n in 0..80 {
        s.say(Line::At(10_000 + n, 20_000));
        s.say(Line::Down(1));
        s.say(Line::Up(1));
    }
    let mut all = String::new();
    while s.waits() {
        let some = s.take();
        assert!(!some.is_empty() && some.len() <= TEXT && some.ends_with('\n'));
        all.push_str(&some);
    }
    assert_eq!(all.lines().count(), 240);
    assert!(all.len() > TEXT, "more than one request takes");
    assert!(all.ends_with("at 10079 20000\ndown 1\nup 1\n"));
}

#[test]
fn a_mouse_on_the_usb_port_is_the_mouse_of_the_window() {
    let mut s = open();
    // right and down on the table are right and down on the screen. A new layout takes 64 of a
    // hundred of what the mouse counts
    s.mouse(Said::Move { dx: 100, dy: 50 });
    assert_eq!(s.take(), "at 544 112\n");
    // what is less than a pixel is not lost
    s.mouse(Said::Move { dx: 1, dy: 0 });
    assert_eq!(s.take(), "");
    s.mouse(Said::Move { dx: 1, dy: 0 });
    assert_eq!(s.take(), "at 545 112\n");
    // its three buttons, as X counts them
    s.mouse(Said::Down(Button::Left));
    s.mouse(Said::Down(Button::Right));
    s.mouse(Said::Down(Button::Middle));
    assert_eq!(s.take(), "down 1\ndown 3\ndown 2\n");
    let shot = s.shot(None, Instant::now());
    assert!(shot.down && shot.right);
    s.mouse(Said::Up(Button::Middle));
    s.mouse(Said::Up(Button::Right));
    s.mouse(Said::Up(Button::Left));
    assert_eq!(s.take(), "up 2\nup 3\nup 1\n");
    // the wheel: away from the hand is up, and steps that follow each other are one line
    s.mouse(Said::Wheel(1));
    s.mouse(Said::Wheel(2));
    s.mouse(Said::Wheel(-5));
    assert_eq!(s.take(), "wheel -2\n");
    // the left button of the mouse and the left pad are one button: down once, up when both are up
    s.mouse(Said::Down(Button::Left));
    s.touch(Out::Down(Button::Left));
    s.mouse(Said::Up(Button::Left));
    assert_eq!(s.take(), "down 1\n");
    s.touch(Out::Up(Button::Left));
    assert_eq!(s.take(), "up 1\n");
    // a drag: the button, the way, the button. 32 pixels back, less the 28 hundredths that were left
    s.mouse(Said::Down(Button::Left));
    s.mouse(Said::Move { dx: -50, dy: 0 });
    s.mouse(Said::Up(Button::Left));
    assert_eq!(s.take(), "down 1\nat 514 112\nup 1\n");
    // a hand on the mouse is a touch: the layout stays open
    let before = s.touched;
    sleep(Duration::from_millis(5));
    s.mouse(Said::Move { dx: 0, dy: 0 });
    assert!(s.touched > before);
    assert_eq!(s.take(), "");
}

#[test]
fn a_mouse_that_comes_or_goes_says_so_on_the_screen() {
    let mut s = open();
    let notice = |s: &State| s.shot(None, Instant::now()).notice;
    // not its name: a name can have letters that the screen cannot draw
    s.mouse(Said::Here("M\u{e4}use".into()));
    assert_eq!(notice(&s), "Mouse connected");
    s.mouse(Said::Gone);
    assert_eq!(notice(&s), "Mouse disconnected");
    assert!(notice(&s).is_ascii());
    assert_eq!(s.take(), "");
}

#[test]
fn a_window_that_goes_lets_the_buttons_of_the_mouse_go() {
    let mut s = open();
    s.mouse(Said::Down(Button::Left));
    s.mouse(Said::Down(Button::Middle));
    assert_eq!(s.take(), "down 1\ndown 2\n");
    // it comes again while the hand presses: the program may still have them, and gets them up first
    s.opened(SIZE, None);
    assert_eq!(s.take(), "up 1\nup 2\nstrip 0 0 100\nat 480 80\n");
    // the hand lets go later: nothing more to say
    s.mouse(Said::Up(Button::Left));
    s.mouse(Said::Up(Button::Middle));
    assert_eq!(s.take(), "");
    // no window: the mouse says nothing, and holds nothing for later
    s.closed();
    s.mouse(Said::Down(Button::Left));
    s.mouse(Said::Move { dx: 9, dy: 9 });
    s.mouse(Said::Wheel(1));
    s.opened(SIZE, None);
    assert_eq!(s.take(), "strip 0 0 100\nat 480 80\n");
    assert!(!s.shot(None, Instant::now()).down);
}

#[test]
fn knob_5_sets_the_speed_of_the_mouse() {
    let mut s = open();
    let notice = |s: &State| s.shot(None, Instant::now()).notice;
    // a little turn is none: the knob counts fine steps
    turn(&mut s, CC_ENCODER_5, &[1, 1, 1]);
    assert_eq!((s.feel.mouse, notice(&s).as_str()), (MOUSE_SPEED, ""));
    turn(&mut s, CC_ENCODER_5, &[9]);
    assert_eq!(notice(&s), "Mouse speed 6 of 9");
    s.mouse(Said::Move { dx: 100, dy: 0 });
    assert_eq!(s.take(), "at 570 80\n");
    // to the left is slower, and both ends are ends
    turn(&mut s, CC_ENCODER_5, &[116; 30]);
    assert_eq!(notice(&s), "Mouse speed 1 of 9");
    s.mouse(Said::Move { dx: 100, dy: 0 });
    assert_eq!(s.take(), "at 586 80\n");
    turn(&mut s, CC_ENCODER_5, &[60; 10]);
    assert_eq!(notice(&s), "Mouse speed 9 of 9");
    s.mouse(Said::Move { dx: -100, dy: 0 });
    assert_eq!(s.take(), "at 330 80\n");
    // the stick is as it was
    assert_eq!((s.feel.speed, s.feel.curve), (SPEED, CURVE));
    // a new layout has it as the player set it, also one without the pads: the mouse needs none
    let mut next = State::new(2, "key".into(), false, s.feel);
    assert_eq!(next.feel.mouse, MOUSE_SPEEDS.len() - 1);
    next.opened(SIZE, None);
    next.take();
    turn(&mut next, CC_ENCODER_5, &[116]);
    assert_eq!(next.feel.mouse, MOUSE_SPEEDS.len() - 2);
    next.mouse(Said::Move { dx: 10, dy: 0 });
    assert_eq!(next.take(), "at 498 80\n");
}
