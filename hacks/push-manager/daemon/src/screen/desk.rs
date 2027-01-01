//! Home on the real Push: the presses that open it, and all that the surface does to screen, buttons and
//! lights. As Go's surface_io.go.

use super::home::{self, Entry, Lit, View};
use super::list;
use super::surface::{Io, Owner, is_view};
use super::surface_http::ascii;
use super::{OURS, Push, ask, lock, log};
use push_midi::Addr;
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
/// Longer, Session is held. As in Ableton's own scripts.
const LOOK: Duration = Duration::from_millis(300);
/// Longest wait until Push3 has read its buttons, or the whole one if nobody knows.
const SETTLE: Duration = Duration::from_millis(120);
/// After the kernel says that Push3 has read all.
const READ: Duration = Duration::from_millis(5);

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

/// The Session button, while it is down.
#[derive(Default)]
struct Tap {
    since: Option<Instant>,
    used: bool,
}

impl Tap {
    fn down(&mut self, now: Instant) {
        (self.since, self.used) = (Some(now), false);
    }

    /// true: short and alone.
    fn up(&mut self, now: Instant) -> Option<bool> {
        let since = self.since.take()?;
        Some(!self.used && now.duration_since(since) < LOOK)
    }
}

#[derive(Default)]
pub struct Desk {
    gesture: Mutex<Gesture>,
    tap: Mutex<Tap>,
    /// What Home lit last: only what is new goes to the Push. None: all is new.
    lit: Mutex<Option<(Lit, Lit)>>,
    /// The owner leaves the pads to Live: all, or all but a part of them.
    pads_live: AtomicBool,
    /// The hook that the Push app has loaded can leave an owner a part of the pads. From the last look.
    pub(super) regions: AtomicBool,
}

impl Desk {
    /// The reader starts again: one let go meanwhile was not heard.
    pub fn forget_buttons(&self) {
        let mut g = lock(&self.gesture);
        g.shift = false;
        g.alone = false;
        g.taps = 0;
        drop(g);
        lock(&self.tap).since = None;
    }

    fn forget(&self) {
        *lock(&self.lit) = None;
    }
}

/// The buttons that `pass` leaves to Live.
fn kept(pass: &Pass) -> BTreeSet<u8> {
    (0..128).filter(|cc| pass.ccs >> cc & 1 == 1).collect()
}

/// Live plays the pads: all of them, or all but the part that the owner keeps. Then it lights them too.
fn pads_live(pass: &Pass) -> bool {
    pass.pads || pass.region.is_some()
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
        let shift = lock(&self.desk.gesture).shift;
        let mut tap = lock(&self.desk.tap);
        match (cc, down) {
            (CC_SESSION, true) if !shift => {
                tap.down(Instant::now());
                let was = self.pad_mode();
                self.surface_soon(move |s, io| s.session_down(io, was));
            }
            (CC_SESSION, false) => {
                if let Some(tapped) = tap.up(Instant::now()) {
                    self.surface_soon(move |s, io| s.session_up(io, tapped));
                }
            }
            (_, true) if super::lights::has_light(cc) => {
                tap.used = true;
                if cc == CC_NOTE && !shift {
                    self.surface_soon(|s, io| s.note_down(io));
                }
            }
            _ => {}
        }
    }

    pub(super) fn surface_pad(&self, note: u8, velocity: u8) {
        if note >= PAD_NOTE_MIN && velocity > 0 {
            lock(&self.desk.tap).used = true;
        }
        if !self.direct() && self.surface().owner().0 == Owner::Home {
            self.surface_soon(move |s, io| s.home_pad(io, note, velocity));
        }
    }

    /// Before the intercept goes on. We read "Shift is up" in the same moment as Push3; if the hook takes it
    /// away first, Live believes Shift is held, and Play comes as Shift + Play. The same with
    /// Session. So tell Push3 again, and wait until it has read all. That is half a millisecond, as a rule.
    fn settle(&self) {
        self.settle_with(None);
    }

    /// `opened`: the button that brought us here. If it is still down, Push3 never sees it go up, and a
    /// button that Push3 thinks is held changes what the next press of it does.
    pub(super) fn settle_with(&self, opened: Option<u8>) {
        if self.filter().is_none_or(|f| f.on()) {
            return;
        }
        let to = self.app_input();
        if let Some(to) = to {
            // `opened` before Shift, as a hand does: without Shift it is another button
            for cc in opened.into_iter().chain([CC_HELP, CC_SHIFT, CC_SESSION]) {
                let _ = self.midi.cc_to(to, 0, cc, 0);
            }
        }
        self.wait_read(to);
    }

    /// Until Push3 has read all that came to its input `to`: what it reads after that meets the new filter.
    fn wait_read(&self, to: Option<Addr>) {
        let start = Instant::now();
        while let Some(left) = SETTLE.checked_sub(start.elapsed()) {
            match to.and_then(|to| self.unread(to.client)) {
                Some(0) => return sleep(READ), // the hook looks at each one right after the read
                Some(_) => sleep(Duration::from_millis(1)),
                None => sleep(left),
            }
        }
    }

    /// Events that wait for this client.
    fn unread(&self, client: u8) -> Option<u32> {
        let list = std::fs::read(self.at.proc.join("asound/seq/clients")).ok()?;
        push_midi::unread(&String::from_utf8_lossy(&list), client)
    }

    /// Buttons, screen and lights, but for what `pass` leaves to Live. `opened`: see `settle_with`.
    fn take_with(&self, pass: Pass, opened: Option<u8>) {
        self.settle_with(opened);
        self.set_filter(true, pass);
        self.desk.forget();
        // what stays Live's keeps its lights: Live does not paint them again
        let pads = pads_live(&pass);
        self.clear_lights_but(CC_HELP, &kept(&pass), pads);
        self.desk.pads_live.store(pads, Ordering::Relaxed);
        self.take_screen();
    }

    fn cover_with(&self, v: &View) {
        if let Err(e) = self.show(|c| home::render(c, v)) {
            log!("surface: draw Home: {e}");
        }
    }
}

impl Io for Push {
    fn entries(&self) -> Vec<Entry> {
        let mut all = self.home_entries();
        let card = lock(&self.meter.seen).card.clone();
        if !card[0].is_empty()
            && let Some(system) = all.iter_mut().find(|e| e.id == "stats")
        {
            system.about = card;
        }
        all
    }

    fn load(&self) -> Option<home::Load> {
        lock(&self.meter.seen).load
    }

    fn set_star(&self, id: &str, star: bool, first: bool) {
        self.choose_star(id, star, first);
    }

    fn set_device_view(&self, id: &str, on: bool) {
        self.choose_device_view(id, on);
    }

    fn take(&self, pass: Pass) {
        self.take_with(pass, None);
    }

    fn take_after(&self, pass: Pass, opened: u8) {
        self.take_with(pass, Some(opened));
    }

    fn set_pass(&self, pass: Pass) {
        self.set_filter(true, pass);
        let pads = pads_live(&pass);
        if pads && !self.desk.pads_live.load(Ordering::Relaxed) {
            self.later(|p| p.repaint_pads());
        }
        self.desk.pads_live.store(pads, Ordering::Relaxed);
    }

    fn screen_only(&self) {
        self.desk.pads_live.store(false, Ordering::Relaxed);
        self.desk.forget();
        self.lights_back(|| self.set_filter(false, Pass::default()));
    }

    /// The lights are asked for here too, as `watch_intercept` does not see an app that had the surface for a
    /// moment only.
    fn release(&self) {
        self.desk.pads_live.store(false, Ordering::Relaxed);
        self.desk.forget();
        self.lights_back(|| {
            self.free();
        });
    }

    fn release_to(&self, cc: u8) {
        self.desk.pads_live.store(false, Ordering::Relaxed);
        self.desk.forget();
        let Some(to) = self.app_input() else {
            self.release();
            return log!("surface: Push3 has no input, its pads stay as they are");
        };
        self.wait_read(Some(to)); // the press that we answer: Live would get it a second time
        self.lights_back_as(to, cc, || {
            self.free();
        });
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
        // the splash waits for this new hook, and ends by itself
        if self.intercept() || ![super::LIVE, super::SPLASH].contains(&self.mode()) {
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

    fn regions(&self) -> bool {
        self.desk.regions.load(Ordering::Relaxed)
    }

    fn window_left(&self) {
        self.host_left();
    }

    /// Never between the taps that paint Live's lights.
    fn tap_live(&self, cc: u8) {
        self.later(move |p| {
            let tapped = p.taps(|to| {
                p.wait_read(Some(to)); // the press itself
                p.tap(to, cc);
            });
            if tapped.is_none() {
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
    fn how_session_is_held() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut t = Tap::default();
        assert_eq!(t.up(at(0)), None); // its press was not for us
        t.down(at(0));
        assert_eq!(t.up(at(299)), Some(true));
        assert_eq!(t.up(at(300)), None); // once
        t.down(at(1000));
        t.used = true; // a pad, another button
        assert_eq!(t.up(at(1100)), Some(false));
        t.down(at(2000));
        assert_eq!(t.up(at(2100)), Some(true));
        t.down(at(3000));
        assert_eq!(t.up(at(3300)), Some(false));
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
