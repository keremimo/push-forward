//! Home on the real Push: the presses that open it, and all that the surface does to screen, buttons and
//! lights. As Go's surface_io.go.

use super::home::{self, Entry, Lit, View};
use super::list;
use super::surface::{Io, Owner, is_view};
use super::surface_http::ascii;
use super::{OURS, Push, ask, lock, log};
use push_midi::buttons::*;
use push_screen::Pass;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// So long Help is held to open Home.
const HOLD: Duration = Duration::from_millis(500);
/// Push3 reads a press or a release that we got too.
const SETTLE: Duration = Duration::from_millis(120);

/// Shift + Help, Help held, Help alone. It counts when the button is let go, so Live has seen Shift go up.
/// Another button in between is somebody else's shortcut.
#[derive(Default)]
struct Gesture {
    shift: bool,
    spoiled: bool,
    taps: u32,
    /// Help is down, and was pressed without Shift.
    alone: bool,
    /// Counts those presses: a timer knows its own.
    count: u64,
}

#[derive(PartialEq, Debug)]
enum Fired {
    Nothing,
    /// Shift let go after so many taps on Help.
    Taps(u32),
    HelpAlone,
    /// Time it: `count`.
    HelpDown(u64),
}

impl Gesture {
    fn cc(&mut self, cc: u8, down: bool) -> Fired {
        let button = super::lights::has_light(cc);
        match (cc, down) {
            (CC_SHIFT, true) => {
                (self.shift, self.spoiled, self.taps, self.alone) = (true, false, 0, false);
            }
            (CC_SHIFT, false) => {
                let fire = self.shift && self.taps > 0 && !self.spoiled;
                let taps = self.taps;
                (self.shift, self.taps) = (false, 0);
                if fire {
                    return Fired::Taps(taps);
                }
            }
            (CC_HELP, true) if !self.shift => {
                self.alone = true;
                self.count += 1;
                return Fired::HelpDown(self.count);
            }
            (CC_HELP, false) if !self.shift => {
                if std::mem::take(&mut self.alone) {
                    return Fired::HelpAlone;
                }
            }
            (_, false) => {}
            (CC_HELP, true) => self.taps += 1,
            (_, true) if !button => {}
            (_, true) if self.shift => self.spoiled = true,
            (_, true) => self.alone = false,
        }
        Fired::Nothing
    }

    /// Help is still down since that press, and nothing came in between. Once.
    fn hold(&mut self, count: u64) -> bool {
        self.count == count && std::mem::take(&mut self.alone)
    }
}

/// Session or Note, pressed alone and let go.
#[derive(Default)]
struct Tap(Option<(u8, u8, Instant)>);

impl Tap {
    /// `pads`: the layout before this press.
    fn down(&mut self, cc: u8, pads: u8, now: Instant) {
        self.0 = Some((cc, pads, now));
    }

    fn spoil(&mut self) {
        self.0 = None;
    }

    /// The layout before the press, if it was a tap. Session held is something else, in Push and in an app:
    /// its clips for that time only.
    fn up(&mut self, cc: u8, now: Instant) -> Option<u8> {
        let (_, pads, since) = self.0.take_if(|t| t.0 == cc)?;
        (cc != CC_SESSION || now.duration_since(since) < HOLD).then_some(pads)
    }
}

#[derive(Default)]
pub struct Desk {
    gesture: Mutex<Gesture>,
    tap: Mutex<Tap>,
    /// What Home lit last: only what is new goes to the Push. None: all is new.
    lit: Mutex<Option<(Lit, Lit)>>,
    /// The owner leaves the pads to Live.
    pads_live: AtomicBool,
}

impl Desk {
    /// The reader starts again: one let go meanwhile was not heard.
    pub fn forget_buttons(&self) {
        let mut g = lock(&self.gesture);
        g.shift = false;
        g.alone = false;
        g.taps = 0;
        drop(g);
        lock(&self.tap).spoil();
    }

    fn forget(&self) {
        *lock(&self.lit) = None;
    }
}

/// The buttons that `pass` leaves to Live.
fn kept(pass: &Pass) -> BTreeSet<u8> {
    (0..128).filter(|cc| pass.ccs >> cc & 1 == 1).collect()
}

/// Why the catalog did not start it: the last line it says. None: it did.
fn refusal(status: u16, body: &[u8]) -> Option<String> {
    let answer: Value = serde_json::from_slice(body).unwrap_or_default();
    if status == 200 && answer["ok"] == true {
        return None;
    }
    let text = String::from_utf8_lossy(body);
    let text = answer["output"].as_str().unwrap_or(&text);
    let last = text.lines().rfind(|line| !line.trim().is_empty());
    let last = last.unwrap_or("the catalog refused it").trim();
    Some(ascii(last.strip_prefix("error: ").unwrap_or(last)))
}

impl Push {
    /// Neither Home nor an app has the surface.
    pub(super) fn surface_outside(&self) -> bool {
        self.surface().owner().0 == Owner::Outside
    }

    /// Each press on the Push. true: Home took it, nobody else gets it.
    pub(super) fn surface_cc(self: &Arc<Self>, cc: u8, value: u8) -> bool {
        if self.direct() {
            return false; // another program has screen and buttons
        }
        let down = value > 0;
        if cc == CC_SHIFT {
            // whoever had the press: Home needs to know how Shift really is
            self.surface_soon(move |s, _| s.set_shift(down));
        }
        let (owner, stands_in) = {
            let s = self.surface();
            (s.owner().0, s.stands_in())
        };
        if is_view(cc) && stands_in {
            if down {
                self.surface_soon(move |s, io| s.view_button(io, cc));
            }
            return true; // letting go too: Live never saw the press
        }
        self.layout_cc(cc, down);
        let live_has = || self.filter().is_some_and(|f| !f.on());
        let view = matches!(
            cc,
            CC_DEVICE_VIEW | CC_MIXER_VIEW | CC_CLIP_VIEW | CC_SESSION_VIEW
        );
        if down && view && live_has() {
            self.view_pressed(cc);
        }
        let fired = lock(&self.desk.gesture).cc(cc, down);
        match fired {
            Fired::Taps(taps) => {
                self.surface_soon(move |s, io| s.gesture(io, taps));
                return true;
            }
            Fired::HelpAlone if owner != Owner::Outside => {
                self.surface_soon(|s, io| s.help_alone(io));
                return true;
            }
            Fired::HelpDown(count) => {
                let live_saw = live_has();
                self.later(move |p| {
                    sleep(HOLD);
                    if lock(&p.desk.gesture).hold(count) {
                        p.surface_soon(move |s, io| s.long_help(io, live_saw));
                    }
                });
            }
            Fired::HelpAlone | Fired::Nothing => {}
        }
        if owner == Owner::Home {
            self.surface_soon(move |s, io| s.home_cc(io, cc, value));
            return true;
        }
        false
    }

    /// Session and Note, for the app that shares Push's Session button.
    fn layout_cc(self: &Arc<Self>, cc: u8, down: bool) {
        let layout = matches!(cc, CC_SESSION | CC_NOTE);
        let shift = lock(&self.desk.gesture).shift;
        let mut tap = lock(&self.desk.tap);
        if down && layout && !shift {
            tap.down(cc, self.pad_mode(), Instant::now());
        } else if down && super::lights::has_light(cc) {
            tap.spoil();
        } else if !down
            && layout
            && let Some(was) = tap.up(cc, Instant::now())
        {
            self.surface_soon(move |s, io| s.layout_button(io, cc, was));
        }
    }

    pub(super) fn surface_pad(&self, note: u8, velocity: u8) {
        if note >= PAD_NOTE_MIN && velocity > 0 {
            lock(&self.desk.tap).spoil();
        }
        if !self.direct() && self.surface().owner().0 == Owner::Home {
            self.surface_soon(move |s, io| s.home_pad(io, note, velocity));
        }
    }

    /// Before the intercept goes on. We read "Shift is up" in the same moment as Push3; if the hook takes it
    /// away first, Live believes Shift is held, and Play comes as Shift + Play. So tell Push3 again, and
    /// give it time.
    fn settle(&self) {
        if self.filter().is_none_or(|f| f.on()) {
            return;
        }
        if let Some(to) = self.app_input() {
            let _ = self.midi.cc_to(to, 0, CC_HELP, 0);
            let _ = self.midi.cc_to(to, 0, CC_SHIFT, 0);
        }
        sleep(SETTLE);
    }

    fn cover_with(&self, v: &View) {
        if let Err(e) = self.show(|c| home::render(c, v)) {
            log!("surface: draw Home: {e}");
        }
    }
}

impl Io for Push {
    fn entries(&self) -> Vec<Entry> {
        self.home_entries()
    }

    fn set_star(&self, id: &str, star: bool, first: bool) {
        self.choose_star(id, star, first);
    }

    fn set_device_view(&self, id: &str, on: bool) {
        self.choose_device_view(id, on);
    }

    fn take(&self, pass: Pass) {
        self.settle();
        self.set_filter(true, pass);
        self.desk.forget();
        // what stays Live's keeps its lights: Live does not paint them again
        self.clear_lights_but(CC_HELP, &kept(&pass), pass.pads);
        self.desk.pads_live.store(pass.pads, Ordering::Relaxed);
        self.take_screen();
    }

    fn set_pass(&self, pass: Pass) {
        self.set_filter(true, pass);
        if pass.pads && !self.desk.pads_live.load(Ordering::Relaxed) {
            self.later(|p| p.repaint_pads());
        }
        self.desk.pads_live.store(pass.pads, Ordering::Relaxed);
    }

    fn screen_only(&self) {
        self.desk.pads_live.store(false, Ordering::Relaxed);
        self.desk.forget();
        self.clear_lights(0);
        self.set_filter(false, Pass::default());
    }

    /// All lights dark first: Live paints only those that it has on. The painting is asked for here too, as
    /// `watch_intercept` does not see an app that had the surface for a moment only.
    fn release(&self) {
        self.desk.pads_live.store(false, Ordering::Relaxed);
        self.desk.forget();
        self.clear_lights(0);
        self.free();
        self.me().restore_soon();
    }

    /// While Live still has the buttons. `held`: Live thinks that Help is down.
    fn close_live_help(&self, held: bool) {
        let done = self.taps(|to| {
            if held {
                let _ = self.midi.cc_to(to, 0, CC_HELP, 0);
            }
            sleep(SETTLE);
            self.tap(to, CC_HELP);
        });
        match done {
            Some(()) => log!("surface: closed Live's help"),
            None => log!("surface: Push3 has no input, Live's help stays open"),
        }
    }

    fn cover(&self, v: &View) {
        self.cover_with(v);
        if let Err(e) = self.set_mode(OURS) {
            log!("surface: take the screen: {e}");
        }
    }

    fn show(&self, v: &View) {
        self.cover_with(v);
        self.take_screen();
        let (pads, ccs) = home::lights(v);
        let mut lit = lock(&self.desk.lit);
        let old = lit.take().unwrap_or_default();
        for (note, color) in &pads {
            if old.0.get(note) != Some(color) {
                let _ = self.midi.note(0, *note, *color);
            }
        }
        for (cc, color) in &ccs {
            if old.1.get(cc) != Some(color) {
                let _ = self.midi.cc(0, *cc, *color);
            }
        }
        *lit = Some((pads, ccs));
    }

    fn hide(&self) {
        self.desk.forget();
    }

    fn open_tool(&self, id: &str) {
        self.settle();
        self.set_filter(true, Pass::default());
        self.desk.forget();
        if !self.list.active() {
            self.clear_lights(CC_SETTINGS);
            self.me().list_start();
        }
        self.list_open(id);
    }

    fn close_tool(&self) {
        self.list_stop();
    }

    fn release_held(&self) {
        self.close_tool();
        if self.intercept() || self.mode() != super::LIVE {
            self.release();
        }
    }

    /// The catalog starts its service again.
    fn start_app(&self, id: &str) {
        let path = format!("/api/enable?id={}", list::escape(id));
        let id = id.to_owned();
        self.later(move |p| {
            let limit = Duration::from_secs(30);
            let why = match ask::local(p.at.catalog, "POST", &path, b"", limit) {
                Ok((status, body)) => refusal(status, &body),
                Err(e) => {
                    log!("surface: ask the catalog {path}: {e}");
                    Some("the catalog does not answer".into())
                }
            };
            let Some(why) = why else {
                return log!("surface: asked the catalog: {path}");
            };
            log!("surface: {path}: {why}");
            p.with_surface(|s, io| s.refused(io, &id, &why));
        });
    }

    /// Nor the list, nor an old hack through the web routes, nor direct USB.
    fn live_owns(&self) -> bool {
        let buttons = self.filter().is_some_and(|f| !f.on());
        buttons && self.mode() == super::LIVE && !self.list.active() && !self.direct()
    }

    fn pads(&self) -> u8 {
        self.pad_mode()
    }

    fn set_pads(&self, cc: u8) {
        self.set_pad_mode(cc);
    }

    /// Never between the taps that paint Live's lights.
    fn tap_live(&self, cc: u8) {
        self.later(move |p| {
            sleep(SETTLE);
            if p.taps(|to| p.tap(to, cc)).is_none() {
                log!("surface: Push3 has no input, a view button is lost");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(g: &mut Gesture, presses: &[(u8, bool)]) -> Vec<Fired> {
        let fired = presses.iter().map(|(cc, down)| g.cc(*cc, *down));
        fired.filter(|f| *f != Fired::Nothing).collect()
    }

    #[test]
    fn layout_buttons_are_tapped() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut t = Tap::default();
        t.down(CC_SESSION, CC_NOTE, at(0));
        assert_eq!(t.up(CC_SESSION, at(200)), Some(CC_NOTE));
        assert_eq!(t.up(CC_SESSION, at(210)), None); // once
        t.down(CC_SESSION, CC_NOTE, at(1000));
        assert_eq!(t.up(CC_SESSION, at(1500)), None); // held: Push or the app shows it for that time only
        t.down(CC_NOTE, CC_SESSION, at(2000));
        assert_eq!(t.up(CC_NOTE, at(3000)), Some(CC_SESSION)); // no such thing for Note
        t.down(CC_SESSION, CC_NOTE, at(4000));
        t.spoil(); // a pad, another button
        assert_eq!(t.up(CC_SESSION, at(4100)), None);
        t.down(CC_SESSION, CC_NOTE, at(5000));
        t.down(CC_NOTE, CC_SESSION, at(5010));
        assert_eq!(t.up(CC_SESSION, at(5020)), None);
        assert_eq!(t.up(CC_NOTE, at(5030)), Some(CC_SESSION));
    }

    #[test]
    fn why_the_catalog_refuses() {
        let why = |status, body: &str| refusal(status, body.as_bytes());
        assert_eq!(why(200, r#"{"ok":true,"output":">> enabled a\n"}"#), None);
        let no = r#"{"ok":false,"output":">> x\nerror: add-on 'a' has no service — to enable\n"}"#;
        let text = "add-on 'a' has no service  to enable";
        assert_eq!(why(200, no).as_deref(), Some(text));
        assert_eq!(why(409, "busy\n").as_deref(), Some("busy"));
        let nothing = Some("the catalog refused it");
        assert_eq!(why(200, "").as_deref(), nothing);
    }

    #[test]
    fn shift_and_help() {
        const S: (u8, bool) = (CC_SHIFT, true);
        const S0: (u8, bool) = (CC_SHIFT, false);
        const H: (u8, bool) = (CC_HELP, true);
        const H0: (u8, bool) = (CC_HELP, false);
        const P: (u8, bool) = (CC_PLAY, true);
        const P0: (u8, bool) = (CC_PLAY, false);
        const TURN: (u8, bool) = (71, true);
        let g = &mut Gesture::default();
        assert_eq!(all(g, &[S, H, H0, S0]), [Fired::Taps(1)]);
        assert_eq!(all(g, &[S, H, H0, H, H0, S0]), [Fired::Taps(2)]);
        assert_eq!(all(g, &[S, H, S0, H0]), [Fired::Taps(1)]);
        assert_eq!(all(g, &[S, H, H0, P, P0, S0]), []);
        assert_eq!(all(g, &[S, TURN, H, H0, S0]), [Fired::Taps(1)]);
        assert_eq!(all(g, &[S, S0, P, P0]), []);
        assert_eq!(all(g, &[H, H0]), [Fired::HelpDown(1), Fired::HelpAlone]);
        assert_eq!(all(g, &[H, P, P0, H0]), [Fired::HelpDown(2)]);
        assert_eq!(all(g, &[H, S, H0, S0]), [Fired::HelpDown(3)]);
        assert_eq!(
            all(g, &[H, TURN, H0]),
            [Fired::HelpDown(4), Fired::HelpAlone]
        );
        assert_eq!(all(g, &[H]), [Fired::HelpDown(5)]);
        assert!(!g.hold(4));
        assert!(g.hold(5));
        assert!(!g.hold(5));
        assert_eq!(all(g, &[H0]), []);
    }
}
