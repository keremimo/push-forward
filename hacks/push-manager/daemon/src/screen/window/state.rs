//! What an open layout knows: where the player is in the plugin's window, which lines wait for the
//! window's program, and what the next picture is made of. Nothing here waits and nothing here knows the
//! Push: window.rs has the lock and the threads.

use super::super::lights::is_bottom;
use super::super::surface::is_view;
use crate::strip::{self, Head};
use push_midi::buttons::*;
use push_midi::mouse::Said;
use push_midi::stick::{Button, Notes, Numbers, Out, Outs, Pad, Stick};
use push_screen::Region;
use std::time::{Duration, Instant};

/// The pads of the mouse: 2 x 2 at the bottom right.
pub(super) const REGION: Region = Region {
    column: 6,
    row: 0,
    width: 2,
    height: 2,
};

/// A pad of them, counted from their left and from their bottom.
const fn pad(column: u8, row: u8) -> u8 {
    PAD_NOTE_MIN + (REGION.row + row) * 8 + REGION.column + column
}

/// The stick is the corner of the Push: a finger that slides off it finds a pad of ours or no pad,
/// never one that plays.
pub(super) const NOTES: Notes = Notes {
    stick: pad(1, 0),
    left: pad(0, 0),
    right: pad(1, 1),
    scroll: pad(0, 1),
};

/// The speeds of the stick that knob 3 chooses from, as parts of a hundred of its own.
const SPEEDS: [u16; 9] = [40, 50, 64, 80, 100, 125, 156, 195, 244];
/// The one of a new layout: the stick's own.
const SPEED: usize = 4;
/// How the speed grows with the way of the finger, for knob 4 to choose from: `Numbers::curve`. The
/// first is even, the last is slow near the stick and steep far from it.
const CURVES: [f32; 5] = [1.0, 1.2, 1.4, 1.7, 2.0];
/// The stick's own.
const CURVE: usize = 2;
/// The speeds of a mouse on the USB port that knob 5 chooses from: hundredths of a pixel of the
/// screen for one count of the mouse. Mice count 400 to some thousand times on an inch, and nobody
/// says which: so the steps are wide.
const MOUSE_SPEEDS: [u16; 9] = [16, 22, 32, 45, 64, 90, 128, 180, 256];
/// The one of a new layout: an inch of the table is the width of the screen, for a mouse that counts
/// 1600 times on it.
const MOUSE_SPEED: usize = 4;
/// Steps of knob 3, 4 or 5 for the next one.
const TURN: i32 = 12;

/// What a knob sets.
#[derive(Clone, Copy)]
enum Set {
    Speed,
    Curve,
    Mouse,
}

/// How the player set the stick. It stays from one window to the next.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Feel {
    /// One of `SPEEDS`.
    pub(super) speed: usize,
    /// One of `CURVES`.
    pub(super) curve: usize,
    /// One of `MOUSE_SPEEDS`.
    pub(super) mouse: usize,
}

impl Default for Feel {
    fn default() -> Feel {
        Feel {
            speed: SPEED,
            curve: CURVE,
            mouse: MOUSE_SPEED,
        }
    }
}

/// The names of the buttons, after a press.
const NAMES: Duration = Duration::from_secs(3);
/// A line over the picture.
const NOTICE: Duration = Duration::from_secs(6);
/// Pixels of the screen for one step of knob 1 or 2.
const KNOB: i32 = 4;
/// So near the edge of the picture, in pixels of the screen, the pointer takes the picture with it.
const EDGE: (i32, i32) = (160, 40);
/// Lines for the program that wait, at most. A button that goes up is never lost.
const LINES: usize = 256;
/// Bytes of them in one request: plugins/window/push.rs takes less than 2048.
const TEXT: usize = 1800;
/// No window is so large: X counts to 32767.
pub(super) const LARGEST: i32 = 32767;

/// Lights of the buttons below the screen, as numbers of the palette.
const LIT: u8 = 122;
const AMBER_LIT: u8 = 8;

pub(super) const LOOKING: &str = "Looking for the plugin...";
const ASKS: &str = "The plugin has opened another window.";
const MOUSE_HERE: &str = "Mouse connected";
const MOUSE_GONE: &str = "Mouse disconnected";
const NO_PADS: &str = "For the stick on the pads, restart Live once: tool SYSTEM, Restart Live. Until then: knobs 1 and 2.";

/// Where the player left a plugin's window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Place {
    /// The mouse, in pixels of the window.
    pub(super) pointer: (i32, i32),
    /// Left and top of the part that the screen shows.
    pub(super) part: (i32, i32),
    /// Percent, one of `strip::ZOOMS`.
    pub(super) zoom: u32,
}

impl Place {
    /// For a window that was never open here: its top left corner.
    pub(super) fn new(size: (i32, i32)) -> Place {
        let (_, _, wide, high) = strip::part(0, 0, strip::ZOOMS[0]);
        Place {
            pointer: ((size.0 / 2).min(wide / 2), (size.1 / 2).min(high / 2)),
            part: (0, 0),
            zoom: strip::ZOOMS[0],
        }
        .inside(size)
    }

    /// The same place in a window of this size: it can be another one than last time.
    pub(super) fn inside(mut self, size: (i32, i32)) -> Place {
        let most = |size: i32| size.clamp(1, LARGEST) - 1;
        self.pointer = (
            self.pointer.0.clamp(0, most(size.0)),
            self.pointer.1.clamp(0, most(size.1)),
        );
        self.part = follow(self.part, self.pointer, size, self.zoom);
        self
    }
}

/// Left and top of the part of a window of `size` that the screen shows at `zoom`, so that the pointer is
/// in it and away from its edge. `part`: where it was, it moves as little as it can. A window that is
/// smaller than the screen is in the middle.
pub(super) fn follow(
    part: (i32, i32),
    pointer: (i32, i32),
    size: (i32, i32),
    zoom: u32,
) -> (i32, i32) {
    let (_, _, wide, high) = strip::part(0, 0, zoom);
    let zoom = zoom.clamp(1, 1600) as i32;
    let one = |part: i32, pointer: i32, size: i32, shown: i32, edge: i32| {
        // numbers of a file can be anything: no sum may be too large
        let (size, pointer) = (size.clamp(0, LARGEST), pointer.clamp(0, LARGEST));
        if size <= shown {
            return (size - shown) / 2;
        }
        let edge = (edge * 100 / zoom).min(shown / 2);
        let part = part.clamp(pointer + edge - shown, pointer - edge);
        part.clamp(0, size - shown)
    };
    (
        one(part.0, pointer.0, size.0, wide, EDGE.0),
        one(part.1, pointer.1, size.1, high, EDGE.1),
    )
}

/// Where a pixel of the window is on a screen that shows the part at `part` with `zoom`.
pub(super) fn on_screen(pointer: (i32, i32), part: (i32, i32), zoom: u32) -> (i32, i32) {
    // the file with the picture can say anything too
    let one = |pointer: i32, part: i32| {
        let at = (i64::from(pointer) - i64::from(part)) * i64::from(zoom.min(1600)) / 100;
        at.clamp(i32::MIN.into(), i32::MAX.into()) as i32
    };
    (one(pointer.0, part.0), one(pointer.1, part.1))
}

/// A line for the window's program.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Line {
    At(i32, i32),
    /// A button of the mouse, as X counts them: 1 left, 2 middle, 3 right.
    Down(u8),
    Up(u8),
    Wheel(i32),
    Part(i32, i32, u32),
}

/// How the layout ends.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Leave {
    Live,
    /// Push's own device view.
    Device,
    /// And Live gets this button.
    Button(u8),
}

pub(super) struct State {
    pub(super) active: bool,
    /// Counts the layouts: the thread of an older one ends.
    pub(super) number: u64,
    /// The selection in Live that this is for.
    pub(super) key: String,
    /// The four pads of the mouse. None: all pads are Live's.
    pub(super) stick: Option<Stick>,
    /// For its times.
    began: Instant,
    /// The window, as the plugins' part names it.
    pub(super) window: Option<String>,
    pub(super) bundle: String,
    /// Its program has the window open, and takes lines.
    pub(super) open: bool,
    /// Of the window, in pixels.
    size: (i32, i32),
    pub(super) place: Place,
    /// `place` is where the player is in this layout, not what the file says.
    pub(super) placed: bool,
    /// What is left of a move: hundredths of a pixel of the screen.
    rest: (i32, i32),
    /// In place of the picture.
    pub(super) line: String,
    /// Over the picture, for a moment.
    notice: Option<(String, Instant)>,
    /// The names of the buttons show since.
    names: Option<Instant>,
    /// What holds the left button of the mouse down: HOLD, CLICK, the wheel, the left pad.
    held: bool,
    click: bool,
    wheel: bool,
    pressed: bool,
    /// And the right one: RIGHT below the screen, the right pad.
    right: (bool, bool),
    /// What a mouse on the USB port holds down: left, right, middle.
    mouse: [bool; 3],
    /// Stick and mouse as the player set them, and what knobs 3, 4 and 5 turned on the way to the
    /// next step.
    pub(super) feel: Feel,
    turned: [i32; 3],
    pub(super) touched: Instant,
    lines: Vec<Line>,
}

impl Default for State {
    fn default() -> State {
        let now = Instant::now();
        State {
            active: false,
            number: 0,
            key: String::new(),
            stick: None,
            began: now,
            window: None,
            bundle: String::new(),
            open: false,
            size: (0, 0),
            place: Place::new((0, 0)),
            placed: false,
            rest: (0, 0),
            line: String::new(),
            notice: None,
            names: None,
            held: false,
            click: false,
            wheel: false,
            pressed: false,
            right: (false, false),
            mouse: [false; 3],
            feel: Feel::default(),
            turned: [0; 3],
            touched: now,
            lines: Vec::new(),
        }
    }
}

impl State {
    /// `stick`: the hook can leave us a part of the pads. `feel`: as the player set it the last time.
    pub(super) fn new(number: u64, key: String, stick: bool, feel: Feel) -> State {
        let now = Instant::now();
        let mut new = State {
            active: true,
            number,
            key,
            stick: stick.then(|| Stick::new(NOTES, Numbers::default())),
            line: LOOKING.into(),
            notice: (!stick).then(|| (NO_PADS.into(), now)),
            names: Some(now),
            feel: Feel {
                speed: feel.speed.min(SPEEDS.len() - 1),
                curve: feel.curve.min(CURVES.len() - 1),
                mouse: feel.mouse.min(MOUSE_SPEEDS.len() - 1),
            },
            ..State::default()
        };
        new.pace();
        new
    }

    /// The stick is as `feel` says.
    fn pace(&mut self) {
        let numbers = Numbers::default();
        if let Some(stick) = self.stick.as_mut() {
            stick.pace(numbers.top * f32::from(SPEEDS[self.feel.speed]) / 100.0);
            stick.shape(CURVES[self.feel.curve]);
        }
    }

    /// Knob 3 chooses the speed of the stick. Knob 4 chooses how it grows with the way of the finger:
    /// what a mouse calls acceleration. Knob 5 chooses the speed of a mouse on the USB port.
    fn turn(&mut self, set: Set, by: i32) {
        if self.stick.is_none() && !matches!(set, Set::Mouse) {
            return;
        }
        let [speed, curve, mouse] = &mut self.turned;
        let (turned, now, all, name) = match set {
            Set::Speed => (speed, &mut self.feel.speed, SPEEDS.len(), "Stick speed"),
            Set::Curve => (
                curve,
                &mut self.feel.curve,
                CURVES.len(),
                "Stick acceleration",
            ),
            Set::Mouse => (
                mouse,
                &mut self.feel.mouse,
                MOUSE_SPEEDS.len(),
                "Mouse speed",
            ),
        };
        *turned = turned.saturating_add(by);
        let steps = *turned / TURN;
        if steps == 0 {
            return;
        }
        *turned -= steps * TURN;
        *now = (*now as i32).saturating_add(steps).clamp(0, all as i32 - 1) as usize;
        let said = format!("{name} {} of {all}", *now + 1);
        self.pace();
        self.notice(&said);
    }

    /// Over the picture, for a moment.
    pub(super) fn notice(&mut self, text: &str) {
        self.notice = Some((text.into(), Instant::now()));
    }

    /// The left button of the mouse is down.
    fn down(&self) -> bool {
        self.held || self.click || self.wheel || self.pressed || self.mouse[0]
    }

    /// The right one is.
    fn right_down(&self) -> bool {
        self.right.0 || self.right.1 || self.mouse[1]
    }

    /// The middle one is: only a mouse on the USB port holds it.
    fn middle_down(&self) -> bool {
        self.mouse[2]
    }

    /// For the program, when its window is open. Moves that follow each other are one: where the mouse
    /// and the part were on the way says nothing, as long as no button changed there.
    fn say(&mut self, line: Line) {
        if !self.open {
            return;
        }
        let moves = |line: &Line| matches!(line, Line::At(..) | Line::Part(..));
        if moves(&line) {
            let run = self.lines.iter().rev().take_while(|old| moves(old)).count();
            let start = self.lines.len() - run;
            let same =
                |old: &&mut Line| matches!(old, Line::At(..)) == matches!(line, Line::At(..));
            if let Some(old) = self.lines[start..].iter_mut().find(same) {
                *old = line;
                return;
            }
        }
        let full = self.lines.len() >= LINES;
        // a button that goes up is never lost, and once is enough: the last lines say it already
        let ups = self.lines.iter().rev();
        let said = full
            && ups
                .take_while(|old| matches!(old, Line::Up(_)))
                .any(|old| *old == line);
        match (self.lines.last_mut(), line) {
            (Some(Line::Wheel(steps)), Line::Wheel(by)) => *steps = steps.saturating_add(by),
            (_, Line::Up(_)) if !said => self.lines.push(line),
            _ if !full => self.lines.push(line),
            _ => {}
        }
    }

    /// Lines wait for the program.
    pub(super) fn waits(&self) -> bool {
        !self.lines.is_empty()
    }

    /// As many of the waiting lines as one request takes.
    pub(super) fn take(&mut self) -> String {
        let mut text = String::new();
        let mut sent = 0;
        for line in &self.lines {
            let one = match *line {
                Line::At(x, y) => format!("at {x} {y}\n"),
                Line::Down(button) => format!("down {button}\n"),
                Line::Up(button) => format!("up {button}\n"),
                Line::Wheel(0) => String::new(),
                Line::Wheel(steps) => format!("wheel {steps}\n"),
                Line::Part(x, y, zoom) => format!("strip {x} {y} {zoom}\n"),
            };
            if text.len() + one.len() > TEXT {
                break;
            }
            text.push_str(&one);
            sent += 1;
        }
        self.lines.drain(..sent);
        text
    }

    /// The pointer goes by so many pixels of the screen, and the picture with it.
    fn step(&mut self, dx: i32, dy: i32) {
        self.slide(dx.saturating_mul(100), dy.saturating_mul(100));
    }

    /// By so many hundredths of a pixel of the screen.
    fn slide(&mut self, dx: i32, dy: i32) {
        if !self.open {
            return;
        }
        let zoom = self.place.zoom.max(1) as i32;
        // at 200 percent, two pixels of the screen are one of the window: nothing is lost
        let go = |rest: &mut i32, by: i32| {
            *rest = rest.saturating_add(by);
            let whole = *rest / zoom;
            *rest -= whole * zoom;
            whole
        };
        let by = (go(&mut self.rest.0, dx), go(&mut self.rest.1, dy));
        let old = self.place;
        self.place.pointer = (
            old.pointer.0.saturating_add(by.0),
            old.pointer.1.saturating_add(by.1),
        );
        self.place = self.place.inside(self.size);
        if self.place.part != old.part {
            let (x, y) = self.place.part;
            self.say(Line::Part(x, y, self.place.zoom));
        }
        if self.place.pointer != old.pointer {
            let (x, y) = self.place.pointer;
            self.say(Line::At(x, y));
        }
    }

    /// Something of the plugin came up away from its window: a question that Windows puts in the middle
    /// of the screen. The pointer goes there, and the picture with it. Else the player never sees it,
    /// and the plugin waits for an answer for ever.
    pub(super) fn look_at(&mut self, to: (i32, i32)) {
        if !self.open {
            return;
        }
        // a drag ends here: the question has the mouse now
        self.button(State::let_go);
        let (_, _, wide, high) = strip::part(0, 0, self.place.zoom);
        self.place.pointer = to;
        self.place.part = (to.0.saturating_sub(wide / 2), to.1.saturating_sub(high / 2));
        self.place = self.place.inside(self.size);
        self.rest = (0, 0);
        let ((x, y), (px, py)) = (self.place.part, self.place.pointer);
        self.say(Line::Part(x, y, self.place.zoom));
        self.say(Line::At(px, py));
        self.notice(ASKS);
    }

    /// The next zoom. The pointer stays where it is on the screen, if the window allows it.
    fn zoom(&mut self) {
        if !self.open {
            return;
        }
        let at = strip::ZOOMS.iter().position(|z| *z == self.place.zoom);
        let new = strip::ZOOMS[(at.unwrap_or(0) + 1) % strip::ZOOMS.len()];
        let (old, to) = (self.place.zoom as i32, new as i32);
        let keep = |part: i32, pointer: i32| pointer - (pointer - part) * old / to;
        let Place { pointer, part, .. } = self.place;
        self.place.part = (keep(part.0, pointer.0), keep(part.1, pointer.1));
        self.place.zoom = new;
        self.place = self.place.inside(self.size);
        self.rest = (0, 0);
        let (x, y) = self.place.part;
        self.say(Line::Part(x, y, new));
    }

    /// Nothing holds a button of the mouse any more.
    fn let_go(&mut self) {
        (self.held, self.click, self.wheel, self.pressed) = (false, false, false, false);
        self.right = (false, false);
        self.mouse = [false; 3];
    }

    /// Something changes what holds the buttons of the mouse.
    fn button(&mut self, change: impl FnOnce(&mut State)) {
        if !self.open {
            return;
        }
        let all = |s: &State| [s.down(), s.right_down(), s.middle_down()];
        let was = all(self);
        change(self);
        let now = all(self);
        for (button, (was, now)) in [1, 3, 2].into_iter().zip(was.into_iter().zip(now)) {
            match (was, now) {
                (false, true) => self.say(Line::Down(button)),
                (true, false) => self.say(Line::Up(button)),
                _ => {}
            }
        }
    }

    /// What the stick and its three pads made of what the pads said.
    fn touch(&mut self, out: Out) {
        match out {
            // up on the pad is up on the screen
            Out::Move { dx, dy } => self.step(dx, dy.saturating_neg()),
            Out::Down(Button::Left) => self.button(|s| s.pressed = true),
            Out::Up(Button::Left) => self.button(|s| s.pressed = false),
            Out::Down(Button::Right) => self.button(|s| s.right.1 = true),
            Out::Up(Button::Right) => self.button(|s| s.right.1 = false),
            // the middle one comes as a click only: nothing of ours holds it
            Out::Down(Button::Middle) => self.say(Line::Down(2)),
            Out::Up(Button::Middle) => self.say(Line::Up(2)),
            Out::Wheel(steps) => self.say(Line::Wheel(steps)),
        }
    }

    /// What a mouse on the USB port said. Its buttons are the buttons of the pads and of the screen:
    /// one is down while anything holds it.
    pub(super) fn mouse(&mut self, said: Said) {
        self.touched = Instant::now();
        let at = |button: Button| match button {
            Button::Left => 0,
            Button::Right => 1,
            Button::Middle => 2,
        };
        match said {
            Said::Move { dx, dy } => {
                let speed = i32::from(MOUSE_SPEEDS[self.feel.mouse]);
                self.slide(dx.saturating_mul(speed), dy.saturating_mul(speed));
            }
            Said::Down(button) => self.button(|s| s.mouse[at(button)] = true),
            Said::Up(button) => self.button(|s| s.mouse[at(button)] = false),
            Said::Wheel(steps) => self.say(Line::Wheel(steps)),
            // not its name: it can have letters that the screen has no picture of
            Said::Here(_) => self.notice(MOUSE_HERE),
            Said::Gone => self.notice(MOUSE_GONE),
        }
    }

    fn touches(&mut self, outs: Option<Outs>) {
        for out in outs.into_iter().flatten().flatten() {
            self.touch(out);
        }
    }

    /// The stick counts in milliseconds.
    fn clock(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    /// A pad was pressed, let go, or a finger moved on it. Playing counts as a touch too.
    pub(super) fn pad(&mut self, pad: Pad) {
        self.touched = Instant::now();
        self.pad_at(self.clock(), pad);
    }

    fn pad_at(&mut self, at: u64, pad: Pad) {
        let outs = self.stick.as_mut().map(|stick| stick.hear(at, pad));
        self.touches(outs);
    }

    /// Time went by: the pointer goes on while the finger is away from the stick, and a button whose
    /// finger went goes up.
    pub(super) fn tick(&mut self) {
        self.tick_at(self.clock());
    }

    fn tick_at(&mut self, at: u64) {
        let outs = self.stick.as_mut().map(|stick| stick.tick(at));
        self.touches(outs);
    }

    /// A button or a knob. Some: the layout ends.
    pub(super) fn key(&mut self, cc: u8, value: u8, shift: bool) -> Option<Leave> {
        let down = value > 0;
        let now = Instant::now();
        if down {
            self.touched = now;
        }
        if down && is_bottom(cc) {
            self.names = Some(now);
        }
        match cc {
            CC_SCREEN_BOT_8 if down => return Some(Leave::Live),
            CC_DEVICE_VIEW if down => return Some(Leave::Device),
            // let go, and not held: then it is Home's. With Shift it is Home's too
            CC_HELP if !down && !shift => return Some(Leave::Live),
            _ if down && is_view(cc) => return Some(Leave::Button(cc)),
            CC_ENCODER_1 => self.step(decode_rel(value).saturating_mul(KNOB), 0),
            // to the right is up, as with a knob for the height
            CC_ENCODER_2 => self.step(0, decode_rel(value).saturating_mul(-KNOB)),
            CC_ENCODER_3 => self.turn(Set::Speed, decode_rel(value)),
            CC_ENCODER_4 => self.turn(Set::Curve, decode_rel(value)),
            CC_ENCODER_5 => self.turn(Set::Mouse, decode_rel(value)),
            // to the right is down, as in a list
            CC_JOG_WHEEL => self.say(Line::Wheel(decode_rel(value).saturating_neg())),
            CC_JOG_PRESS => self.button(|s| s.wheel = down),
            CC_SCREEN_BOT_1 => self.button(|s| s.click = down),
            CC_SCREEN_BOT_2 => self.button(|s| s.right.0 = down),
            CC_SCREEN_BOT_3 if down => self.zoom(),
            CC_SCREEN_BOT_4 if down => self.button(|s| s.held = !s.held),
            _ => {}
        }
        None
    }

    /// The lights of the eight buttons below the screen.
    pub(super) fn lights(&self) -> [u8; 8] {
        let hold = if self.held { AMBER_LIT } else { LIT };
        [LIT, LIT, LIT, hold, 0, 0, 0, LIT]
    }

    /// The program has the window open, or has it open again. `saved`: where the player left this plugin's
    /// window another time.
    pub(super) fn opened(&mut self, size: (i32, i32), saved: Option<Place>) {
        // it woke, or came again: the player is where they were
        let before = if self.placed { Some(self.place) } else { saved };
        (self.open, self.size, self.placed) = (true, size, true);
        self.place = before.unwrap_or(Place::new(size)).inside(size);
        self.line.clear();
        // held when the window went: the program may still have the button, and would drag from now on
        let ups = [
            self.down().then_some(Line::Up(1)),
            self.right_down().then_some(Line::Up(3)),
            self.middle_down().then_some(Line::Up(2)),
        ];
        self.let_go();
        self.rest = (0, 0);
        let Place {
            pointer,
            part,
            zoom,
        } = self.place;
        // the program starts at the top left, with the mouse outside
        self.lines = ups.into_iter().flatten().collect();
        self.lines.extend([
            Line::Part(part.0, part.1, zoom),
            Line::At(pointer.0, pointer.1),
        ]);
    }

    /// The plugin made its window larger or smaller.
    pub(super) fn resized(&mut self, size: (i32, i32)) {
        if self.size != size {
            self.size = size;
            self.step(0, 0);
        }
    }

    /// No window any more, or not yet again.
    pub(super) fn closed(&mut self) {
        (self.open, self.window) = (false, None);
        self.let_go();
        self.lines.clear();
    }

    pub(super) fn shot(&self, head: Option<&Head>, now: Instant) -> Shot {
        let picture = self.open && self.line.is_empty();
        let head = head.filter(|_| picture);
        let fresh = |(text, at): &(String, Instant)| {
            (now.saturating_duration_since(*at) < NOTICE).then(|| text.clone())
        };
        let names = |at: Instant| now.saturating_duration_since(at) < NAMES;
        let Place {
            pointer,
            part,
            zoom,
        } = self.place;
        // the picture that is there can be of another part: one for the new part comes a moment
        // later. It goes to where its part is now, and the pointer never waits for it. At another
        // zoom that cannot be: there the pointer is drawn where it is on the picture that is there
        let (pointer, at) = match head {
            Some(head) if head.zoom == zoom => (
                on_screen(pointer, part, zoom),
                on_screen((head.x, head.y), part, zoom),
            ),
            Some(head) => (on_screen(pointer, (head.x, head.y), head.zoom), (0, 0)),
            None => (on_screen(pointer, part, zoom), (0, 0)),
        };
        Shot {
            line: self.line.clone(),
            notice: self.notice.as_ref().and_then(fresh).unwrap_or_default(),
            names: self.names.is_some_and(names),
            pointer: picture.then_some(pointer),
            at,
            down: self.down(),
            right: self.right_down(),
            wheel: self.stick.as_ref().is_some_and(Stick::scrolls),
            held: self.held,
            zoom: self.place.zoom,
            count: head.map(|head| head.count),
        }
    }
}

/// All that a picture is made of, but the pixels of the window. Another one: draw again.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) struct Shot {
    /// In place of the picture. Can have more than one line.
    pub(super) line: String,
    pub(super) notice: String,
    /// The names of the buttons show.
    pub(super) names: bool,
    /// On the screen. None: no window is shown.
    pub(super) pointer: Option<(i32, i32)>,
    /// Where on the screen the picture's part for the screen begins: 0, 0 when it is of the part that
    /// the player is at.
    pub(super) at: (i32, i32),
    /// The left button of the mouse is down, the right one is.
    pub(super) down: bool,
    pub(super) right: bool,
    /// The stick is the wheel now.
    pub(super) wheel: bool,
    pub(super) held: bool,
    pub(super) zoom: u32,
    /// Of the window's picture. None: there is none.
    pub(super) count: Option<u32>,
}

#[cfg(test)]
mod tests;
