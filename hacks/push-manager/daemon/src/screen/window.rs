//! The window of the plugin that is selected in Live, on the screen of the Push. A layout, not a tab and
//! not an entry of Home: Push shows its device view and a plugin is selected, then Device View again
//! opens this, and Device View once more gives Push's own view back.
//!
//! The picture is a part of the plugin's real window in Live, 960 x 160 pixels. The plugins' part has it
//! written (plugins/window/push.rs), `App::strip` holds it. The 2 x 2 pads at the bottom right are the
//! mouse: the corner one is a stick as between the keys of a laptop (`push_midi::stick`), the three
//! beside it are the left button, the right button and the wheel. Live plays the other 60. A Push app
//! with an older hook cannot share the pads: then all of them are Live's, and only knobs 1 and 2 move
//! the pointer.
//!
//! Below the screen: 1 CLICK, 2 RIGHT, 3 ZOOM, 4 HOLD, 8 LIVE. Their names go after 3 seconds. The
//! big wheel is the mouse wheel, its press a click. Knob 3 is the speed of the stick, knob 4 how the
//! speed grows with the way of the finger (acceleration).
//!
//! The thread that reads the buttons only notes what was done (state.rs). Each open layout has two
//! threads. One draws (`draw_window`): 60 times a second it lets the pointer go on, reads the picture
//! if there is a new one, and draws if something changed. The other one (`run_window`) asks the
//! plugins' part, which can take its time: the pointer never waits for an answer.
//!
//! The picture of the window comes a moment after the part that it is asked for. Until then the
//! picture that is there is drawn where its part is now (it has more than the screen on each side,
//! strip.rs), and the pointer is drawn where it is. Nothing on the screen jumps when a picture comes.
//!
//! Locks: the surface first, then the layout's. Nobody waits for a route, for Live or for the disk with
//! one of them.

mod hook;
pub(super) mod host;
mod pace;
mod paint;
mod places;
mod state;
#[cfg(test)]
mod tests;

use self::pace::Pace;
use self::state::{LARGEST, Leave, NOTES, REGION, Shot, State};
use super::list::ascii;
use super::list::presets::{Plugin, found, matched, numbers, plugins, why};
use super::surface::{Io, Owner, Surface};
use super::{Push, lock, log};
use crate::safestart::hook::{Hook, hook_in};
use crate::strip::{self, Head};
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, encode, new_frame};
use push_midi::buttons::*;
use push_midi::stick::Pad;
use push_midi::{Settled, Stop, kind, mouse};
use push_screen::Pass;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// One round of the thread that asks.
const ROUND: Duration = Duration::from_millis(8);
/// One round of the thread that draws. The panel takes 60 pictures a second.
const PICTURE: Duration = Duration::from_millis(16);
/// The program is asked so often while the mouse does something, and so often when not.
const FAST: Duration = Duration::from_millis(16);
const SLOW: Duration = Duration::from_millis(250);
/// For one answer of our own routes.
const LIMIT: Duration = Duration::from_secs(10);
/// To open a window: the one before can need time to go.
const OPEN: Duration = Duration::from_secs(40);
/// Without a touch the layout closes. Playing is a touch.
const IDLE: Duration = Duration::from_secs(15 * 60);
/// Our lights go to the Push again: Live paints over them.
const LIGHT: Duration = Duration::from_secs(1);
/// A window that ended without a reason is opened again so often.
const AGAIN: u32 = 2;
/// Open so long, and it counts from the start again.
const STEADY: Duration = Duration::from_secs(60);
/// Lights of the four pads of the mouse, as numbers of the palette: the stick white, the left button
/// green, the right one red, the wheel blue.
const PADS_LIT: [(u8, u8); 4] = [
    (NOTES.stick, 122),
    (NOTES.left, 126),
    (NOTES.right, 127),
    (NOTES.scroll, 125),
];
/// The surface is asked again to end the layout, if it still is there.
const LEFT: Duration = Duration::from_secs(1);

const OPENING: &str = "Opening the plugin's window...";
const CANNOT: &str = "This plugin's window cannot be shown here.";
const RACK: &str = "This rack has more than one plugin. Select one of them in Live.";
const SAME: &str = "Live has this plugin more than once, and they sound the same.\nGo back with Device View, turn a knob of the one you mean, and open this again.";
const MENU: &str = "Close the plugin's menu first.";
const CLOSED: &str = "The plugin's window has closed. Press Device View twice to open it again.";

/// The notes of the pads of the mouse.
fn region_notes() -> impl Iterator<Item = u8> {
    let rows = REGION.row..REGION.row + REGION.height;
    rows.flat_map(|row| {
        let columns = REGION.column..REGION.column + REGION.width;
        columns.map(move |column| PAD_NOTE_MIN + row * 8 + column)
    })
}

/// What Live still gets: all that plays and records. `stick`: the hook can share the pads.
fn pass(stick: bool) -> Pass {
    let scenes = CC_SCENE_14..=CC_SCENE_132T;
    let live = [
        CC_PLAY,
        CC_RECORD,
        CC_CAPTURE,
        CC_METRONOME,
        CC_TAP_TEMPO,
        CC_UNDO,
        CC_OCTAVE_UP,
        CC_OCTAVE_DOWN,
        CC_REPEAT,
        CC_ACCENT,
        CC_NOTE,
        CC_SESSION,
        CC_TEMPO,
        CC_TEMPO_PRESS,
        CC_VOLUME,
        CC_VOLUME_PRESS,
    ];
    let ccs = live.into_iter().chain(scenes);
    Pass {
        ccs: ccs.fold(0, |all, cc| all | 1 << cc),
        pads: !stick,
        region: stick.then_some(REGION),
    }
}

/// Why there is no window, as lines for the screen.
fn reason(e: &str) -> String {
    let e = why(e);
    if e.starts_with("This plugin's window") {
        return e;
    }
    format!("{CANNOT}\n{e}")
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().into()
}

#[derive(Default)]
pub struct Window(Mutex<State>, host::Host);

impl Window {
    pub fn active(&self) -> bool {
        lock(&self.0).active
    }
}

/// What the thread of one layout does next.
enum Step {
    /// Which device in Live is it?
    Find(Vec<Plugin>),
    /// Its window is asked for: bundle and device.
    Open(String, u64),
    /// The plugins' part has it: its name there, bundle and device.
    Has(String, String, u64),
    /// A line says why there is none.
    Nothing,
}

/// What the thread that asks keeps.
struct Run {
    step: Step,
    /// The window was opened again so often.
    again: u32,
    /// Its program knows where the mouse and the part are.
    placed: bool,
    /// The window is open since.
    since: Option<Instant>,
    asked: Instant,
    /// The surface was asked to end the layout.
    left: Option<Instant>,
}

impl Run {
    fn new(plugins: Vec<Plugin>) -> Run {
        Run {
            step: Step::Find(plugins),
            again: 0,
            placed: false,
            since: None,
            asked: Instant::now(),
            left: None,
        }
    }
}

/// What the thread that draws keeps.
struct Draw {
    /// Our lights went to the Push.
    lit: Option<Instant>,
    lights: Option<[u8; 8]>,
    drawn: Option<Shot>,
    /// A message was over our picture.
    covered: bool,
    /// Of the picture in `pixels`.
    head: Option<Head>,
    pixels: Vec<u8>,
    /// Room to read the next one.
    next: Vec<u8>,
    canvas: Canvas,
    frame: Box<Frame>,
    failed: bool,
}

impl Draw {
    fn new() -> Draw {
        Draw {
            lit: None,
            lights: None,
            drawn: None,
            covered: false,
            head: None,
            pixels: Vec::new(),
            next: Vec::new(),
            canvas: Canvas::new(FRAME_W, FRAME_H),
            frame: new_frame(),
            failed: false,
        }
    }
}

impl Push {
    /// Our list or a plugin's window has the screen.
    pub(super) fn tool_open(&self) -> bool {
        self.list.active() || self.window.active()
    }

    /// Device View was pressed while Push showed its device view already. Not in the thread that reads the
    /// buttons: Live is asked.
    pub(super) fn window_wanted(self: &Arc<Self>) {
        let Some(key) = self.free_selection() else {
            return;
        };
        // also later, when Live has answered: the player can have gone to another view meanwhile
        let free = |s: &mut Surface, io: &dyn Io| {
            s.owner().0 == Owner::Outside && io.live_owns() && self.push_shows_device()
        };
        if !self.with_surface(free) {
            return;
        }
        // without the hook nothing of ours shows and no button is held back: the buttons would move a
        // mouse that nobody sees, in the plugin's real window. A start can leave the hook out
        if hook_in(&self.at.proc) != Hook::Yes {
            return log!("window: the Push app runs without the hook");
        }
        // not a plugin: nothing happens, Push stays as it is
        let found = match plugins(self) {
            Ok((_, found)) if !found.is_empty() => found,
            Ok(_) => return,
            Err(e) => return log!("window: {e}"),
        };
        let stick = self.look_for_regions();
        // an app for this, if one is there: then the window is its own, and we only open it (host.rs)
        let viewer = self.plugin_view_app();
        if self.free_selection().as_ref() != Some(&key) {
            return; // another one meanwhile
        }
        let taken = self.with_surface(|s, io| {
            if !free(s, io) {
                return None;
            }
            if viewer.is_some_and(|app| s.plugin_view(io, &app, &key)) {
                return None;
            }
            let mut now = lock(&self.window.0);
            // how the stick is set is the player's: it stays from one window to the next
            let (number, feel) = (now.number + 1, now.feel);
            *now = State::new(number, key, stick, feel);
            drop(now);
            self.take_for(pass(stick), CC_DEVICE_VIEW);
            Some(number)
        });
        let Some(number) = taken else { return };
        log!("window: open, stick {stick}");
        self.spawn("window", move |p| p.run_window(number, found));
        self.spawn("window-draw", move |p| p.draw_window(number));
    }

    /// The layout ends. Who calls gives screen and buttons to the next one. false: it was not open.
    pub(super) fn window_stop(&self) -> bool {
        let (window, keep, stick, feel) = {
            let mut s = lock(&self.window.0);
            if !s.active {
                return false;
            }
            s.active = false;
            s.number += 1;
            let keep = (s.placed && !s.bundle.is_empty()).then(|| (s.bundle.clone(), s.place));
            (s.window.take(), keep, s.stick.take().is_some(), s.feel)
        };
        if stick {
            self.pads_back(region_notes());
        }
        // the plugins' part and the disk can wait: not here, the surface is held
        self.later(move |p| {
            if let Some(window) = window {
                p.window_rest(&window);
            }
            if let Some((bundle, place)) = keep
                && let Err(e) = places::keep_place(&p.at.own, &bundle, place)
            {
                log!("window: its place: {e}");
            }
        });
        // how the player set the stick: the numbers of a new layout come from what hands chose
        log!(
            "window: closed, stick speed {} acceleration {}, mouse speed {}",
            feel.speed + 1,
            feel.curve + 1,
            feel.mouse + 1
        );
        true
    }

    /// Somebody uses the old routes for screen or buttons, an old hack or a page of ours: the layout ends
    /// first, and Live has all until that one has what it asked for. Also when it gives them back: the
    /// layout would go on with a screen that shows Live, and a mouse that nobody sees. The same for an
    /// app that shows a plugin's window.
    pub(super) fn window_gives_way(&self) {
        self.with_surface(|s, io| {
            if self.window_stop() {
                io.release();
            }
            s.plugin_gives_way(io);
        });
    }

    /// Can the hook that the Push app has loaded leave an owner a part of the pads? Looks, and keeps the
    /// answer for the surface. Reads files: never with a lock.
    pub(super) fn look_for_regions(&self) -> bool {
        let can = hook::knows_regions(&self.at.proc);
        self.desk.regions.store(can, Ordering::Relaxed);
        can
    }

    /// The window's program can let go of the mouse and of a menu. It goes by itself later.
    fn window_rest(&self, window: &str) {
        let body = json!({ "window": window }).to_string();
        if let Err(e) = self.get("POST", "/inside/window/rest", &body, LIMIT) {
            log!("window: rest: {e}");
        }
    }

    /// The layout ends, and Live has all again.
    fn window_leave(self: &Arc<Self>, how: Leave) {
        let me = self.clone();
        self.surface_soon(move |_, io| {
            if !me.window_stop() {
                return;
            }
            io.release();
            match how {
                Leave::Live => {}
                // what Push shows now, its lights say
                Leave::Device if me.push_shows_device() => {}
                Leave::Device => io.tap_live(CC_DEVICE_VIEW),
                Leave::Button(cc) => io.tap_live(cc),
            }
            // an app that has the selection can stand in now
            me.later(|p| p.look_at_device());
        });
    }

    /// A button or a knob that Home did not take. In the thread that reads: never waits.
    pub(super) fn window_key(self: &Arc<Self>, cc: u8, value: u8) {
        let shift = self.desk.shift();
        let leave = {
            let mut s = lock(&self.window.0);
            if !s.active {
                return;
            }
            s.key(cc, value, shift)
        };
        if let Some(how) = leave {
            self.window_leave(how);
        }
    }

    /// A note, a bend, a pressure or controller 74 of a pad, as the kernel gives them. The same thread.
    pub(super) fn window_pad(&self, kind: u8, data: &[u8; 12]) {
        let [channel, note, velocity, _, n0, n1, n2, n3, v0, v1, v2, v3] = *data;
        let value = i32::from_le_bytes([v0, v1, v2, v3]);
        let pad = match kind {
            kind::NOTE_ON if velocity > 0 => Pad::Press {
                note,
                channel,
                velocity,
            },
            kind::NOTE_ON | kind::NOTE_OFF => Pad::Release { note },
            kind::PITCH_BEND => Pad::Bend { channel, value },
            kind::CONTROLLER if u32::from_le_bytes([n0, n1, n2, n3]) == 74 => Pad::Slide {
                channel,
                value: value.clamp(0, 127) as u8,
            },
            kind::CHANNEL_PRESS => Pad::Force {
                channel,
                note: None,
                value: value.clamp(0, 127) as u8,
            },
            kind::KEY_PRESS => Pad::Force {
                channel,
                note: Some(note),
                value: velocity,
            },
            _ => return,
        };
        let mut s = lock(&self.window.0);
        if s.active {
            s.pad(pad);
        }
    }

    /// A mouse on the USB port, for as long as we run. It is ours alone, also while no window shows: X
    /// takes every mouse, and each click would go to Live's own window, which nobody sees.
    pub(super) fn read_mouse(&self, settled: &Settled) {
        let stop = match Stop::new() {
            Ok(stop) => stop,
            Err(e) => return log!("mouse: {e}"),
        };
        mouse::listen(settled, &stop, |said| self.window_mouse(said));
    }

    /// What the mouse said. Without a layout it is nothing.
    pub(super) fn window_mouse(&self, said: mouse::Said) {
        let mut s = lock(&self.window.0);
        if s.active {
            s.mouse(said);
        }
    }

    /// Draws, until the layout ends or another one is open. It never asks anybody: a pointer that waits
    /// for an answer is a pointer that jerks.
    fn draw_window(&self, number: u64) {
        let mut draw = Draw::new();
        let mut next = Instant::now();
        let mut pace = Pace::default();
        loop {
            // as often as the panel shows a picture, also after a round that took long
            next = (next + PICTURE).max(Instant::now());
            sleep(next.saturating_duration_since(Instant::now()));
            let woke = Instant::now();
            // the pointer goes on by the clock, and a touch that is over can have been a tap
            if self.in_window(number, State::tick).is_none() {
                break;
            }
            let wrote = self.window_show(number, &mut draw);
            let late = woke.saturating_duration_since(next);
            pace.round(PICTURE, late, woke.elapsed(), wrote);
        }
        // what the Push did, from real use: no test has its processor, shared with Live
        log!("window: drew {pace}");
    }

    /// Asks the plugins' part, until the layout ends or another one is open.
    fn run_window(self: &Arc<Self>, number: u64, plugins: Vec<Plugin>) {
        let mut run = Run::new(plugins);
        loop {
            sleep(ROUND);
            let selection = self.selection();
            let lines = {
                let mut s = lock(&self.window.0);
                if !s.active || s.number != number {
                    return;
                }
                if selection.as_deref() != Some(&*s.key) || s.touched.elapsed() > IDLE {
                    drop(s);
                    // not our end yet: the surface can be behind and lose what we ask of it. Then again
                    if run.left.is_none_or(|at| at.elapsed() >= LEFT) {
                        run.left = Some(Instant::now());
                        self.window_leave(Leave::Live);
                    }
                    continue;
                }
                let wait = if s.waits() { FAST } else { SLOW };
                (run.asked.elapsed() >= wait).then(|| s.take())
            };
            run.step = match std::mem::replace(&mut run.step, Step::Nothing) {
                Step::Find(plugins) => self.window_find(number, &plugins),
                Step::Open(bundle, device) => self.window_open(number, &mut run, bundle, device),
                Step::Has(window, bundle, device) => match lines {
                    Some(lines) => {
                        self.window_tell(number, &mut run, (window, bundle, device), lines)
                    }
                    None => Step::Has(window, bundle, device),
                },
                Step::Nothing => Step::Nothing,
            };
        }
    }

    /// For the layout with this number, if it is still the one. None: it is not.
    fn in_window<T>(&self, number: u64, f: impl FnOnce(&mut State) -> T) -> Option<T> {
        let mut s = lock(&self.window.0);
        (s.active && s.number == number).then(|| f(&mut s))
    }

    /// No window: the screen says why.
    fn window_no(&self, number: u64, why: &str) -> Step {
        let lines: Vec<String> = why.lines().map(|line| ascii(line, 130)).collect();
        self.in_window(number, |s| {
            s.closed();
            s.line = lines.join("\n");
        });
        Step::Nothing
    }

    fn window_find(&self, number: u64, plugins: &[Plugin]) -> Step {
        match self.device_of(plugins) {
            Ok((bundle, device)) => Step::Open(bundle, device),
            Err(why) => self.window_no(number, &why),
        }
    }

    /// Bundle and device in Live of the plugin that is selected. Never a guess: one device, or the one
    /// that a window keeps. Err: why not, as lines for the screen.
    fn device_of(&self, plugins: &[Plugin]) -> Result<(String, u64), String> {
        let [plugin] = plugins else {
            return Err(RACK.into());
        };
        let found = found(self, plugin).map_err(|e| reason(&e))?;
        let device = match numbers(&found["devices"])[..] {
            [one] => one,
            _ => {
                let fits = matched(self, plugin).map_err(|e| reason(&e))?;
                match (&numbers(&fits["fits"])[..], &numbers(&fits["busy"])[..]) {
                    ([one], _) => *one,
                    // a window keeps one of them, so nobody could ask it. That is no guess: until
                    // that window is gone no one can tell them apart, and to open it says what to do
                    (_, [one]) => *one,
                    _ => return Err(SAME.into()),
                }
            }
        };
        Ok((text(&found, "bundle"), device))
    }

    fn window_open(&self, number: u64, run: &mut Run, bundle: String, device: u64) -> Step {
        // the answer can take seconds: another window goes first
        self.in_window(number, |s| {
            if !s.open {
                s.line = OPENING.into();
            }
        });
        let body = json!({ "plugin": bundle, "device": device.to_string() }).to_string();
        let opened = match self.get("POST", "/inside/window/open", &body, OPEN) {
            Ok(opened) => opened,
            Err(e) => return self.window_no(number, &reason(&e)),
        };
        let window = text(&opened, "window");
        let menu = opened["over"].as_bool().unwrap_or(false);
        (run.placed, run.since) = (false, None);
        let there = self.in_window(number, |s| {
            (s.window, s.bundle) = (Some(window.clone()), bundle.clone());
            if menu {
                s.notice(MENU);
            }
        });
        if there.is_none() {
            // closed meanwhile: `window_stop` did not know its name yet
            self.window_rest(&window);
        }
        Step::Has(window, bundle, device)
    }

    /// Gives the program its lines, and hears how the window is.
    fn window_tell(
        &self,
        number: u64,
        run: &mut Run,
        (window, bundle, device): (String, String, u64),
        lines: String,
    ) -> Step {
        run.asked = Instant::now();
        let body = json!({ "window": window, "lines": lines }).to_string();
        // an error: the window is not ours any more. To ask for it again says why
        let said = self.get("POST", "/inside/window/tell", &body, LIMIT);
        let said = said.unwrap_or_else(|e| {
            log!("window: tell: {e}");
            Value::Null
        });
        match &*text(&said, "phase") {
            "starts" => {}
            // it was put to rest, we were away too long: it wakes
            "open" if said["rests"] == true => return Step::Open(bundle, device),
            "open" => {
                let side = |key: &str| said[key].as_i64().unwrap_or(0);
                let side = |key: &str| side(key).clamp(0, LARGEST.into()) as i32;
                let size = (side("width"), side("height"));
                if run.placed {
                    self.in_window(number, |s| s.resized(size));
                } else {
                    let saved = places::place_of(&self.at.own, &bundle);
                    self.in_window(number, |s| s.opened(size, saved));
                    (run.placed, run.since) = (true, Some(Instant::now()));
                }
                // a question of the plugin came up away from its window
                let at = |n: usize| said["look"][n].as_i64();
                if let (Some(x), Some(y)) = (at(0), at(1)) {
                    let side = |n: i64| n.clamp(0, LARGEST.into()) as i32;
                    self.in_window(number, |s| s.look_at((side(x), side(y))));
                }
            }
            // "ended", or it is not ours any more
            _ => {
                let error = text(&said, "error");
                if !error.is_empty() {
                    return self.window_no(number, &reason(&error));
                }
                if run.since.is_some_and(|at| at.elapsed() > STEADY) {
                    run.again = 0;
                }
                run.again += 1;
                if run.again > AGAIN {
                    return self.window_no(number, CLOSED);
                }
                self.in_window(number, |s| s.closed());
                return Step::Open(bundle, device);
            }
        }
        Step::Has(window, bundle, device)
    }

    /// The picture and the lights, if something is new. true: a picture went to the screen.
    fn window_show(&self, number: u64, draw: &mut Draw) -> bool {
        let now = Instant::now();
        let Some(open) = self.in_window(number, |s| s.open) else {
            return false;
        };
        // a message was over our picture, and has gone
        let covered = self.osd.shown.load(Ordering::SeqCst);
        if draw.covered && !covered {
            draw.drawn = None;
        }
        draw.covered = covered;
        match self.app.strip.get().filter(|_| open) {
            Some(file) => {
                // only the head, 32 bytes: the picture is read when it is another one
                let new = strip::head(&file).is_some_and(|head| draw.head != Some(head));
                // into the other one: a picture that changed while we read is never shown
                if new && let Some(head) = strip::read(&file, &mut draw.next) {
                    std::mem::swap(&mut draw.pixels, &mut draw.next);
                    draw.head = Some(head);
                }
            }
            // the next window has another file: its first picture is new, whatever its count
            None => draw.head = None,
        }
        let Some(shot) = self.in_window(number, |s| s.shot(draw.head.as_ref(), now)) else {
            return false;
        };
        let new = draw.drawn.as_ref() != Some(&shot);
        if new {
            paint::paint(&mut draw.canvas, &shot, &draw.pixels);
            encode(&draw.canvas, &mut draw.frame);
        }
        // with the lock: after `window_stop` nothing of ours goes to the Push
        let s = lock(&self.window.0);
        if !s.active || s.number != number {
            return false;
        }
        if new {
            let done = self.write(&draw.frame);
            if let Err(e) = &done
                && !draw.failed
            {
                log!("window: draw: {e}");
            }
            draw.failed = done.is_err();
            draw.drawn = Some(shot);
        }
        // Live paints over ours when it changes its own: all again from time to time
        let again = draw.lit.is_none_or(|at| at.elapsed() >= LIGHT);
        if again {
            (draw.lit, draw.lights) = (Some(now), None);
        }
        let lights = s.lights();
        for (cc, value) in (CC_SCREEN_BOT_1..).zip(lights) {
            let old = draw
                .lights
                .map(|old| old[usize::from(cc - CC_SCREEN_BOT_1)]);
            if old != Some(value) {
                let _ = self.midi.cc(0, cc, value);
            }
        }
        draw.lights = Some(lights);
        if again && s.stick.is_some() {
            for (note, light) in PADS_LIT {
                let _ = self.midi.note(0, note, light);
            }
        }
        new
    }
}
