//! A pace for the pictures of the plugin on Live's screen, only while its window is used.
//!
//! Live's screen has no monitor. Without one, X shows a new picture of a program only once in a
//! second: what a click did would be seen seconds later. An output that is switched on has a clock
//! of its own, and X shows the pictures at its rate. So we switch on an output that nothing is
//! plugged into, with a mode of our own, while mouse and keys come, and off soon after: a plugin
//! that draws all the time costs a part of a processor for each picture.
//!
//! The mode is as large as the plugin's window, and made again when the window grows. X holds the
//! mouse inside of the outputs that are on: with a smaller mode the mouse did not reach the rest of a
//! large window. How large a window is depends on the plugin and on the screen of the user's computer.
//!
//! Nothing here is needed for the window to work. Each error means: no pace.

use std::cell::Cell;
use std::error::Error;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::randr::{
    self, Connection as Plugged, ConnectionExt as _, Crtc, Mode, ModeFlag, ModeInfo, Output,
    SetConfig,
};
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

type Done<T = ()> = Result<T, Box<dyn Error>>;

/// So long after the last thing the user did.
const HOLD: Duration = Duration::from_secs(2);
/// So long a window that grows must be still before the pace for its new size is made.
const SETTLE: Duration = Duration::from_millis(400);
/// A mode with this name is ours, also one that an earlier window left.
const NAME: &[u8] = b"push-hack-pace";
/// A mode is this large at least: the size that the Push is known to take, with a clock above SLOWEST.
const LEAST: (u16, u16) = (1024, 768);
/// Pictures in a second.
const RATE: u64 = 30;
/// Clocks that an HDMI output takes with no monitor to ask, in Hz. Below SLOWEST a small screen gets
/// no pace, above FASTEST a large one gets fewer pictures in a second.
const SLOWEST: u32 = 25_000_000;
const FASTEST: u32 = 160_000_000;

/// A mode of this size, with the short pauses of a flat screen.
fn mode(id: u32, width: u16, height: u16) -> ModeInfo {
    let (htotal, vtotal) = (width.saturating_add(160), height.saturating_add(46));
    let clock = u64::from(htotal) * u64::from(vtotal) * RATE;
    ModeInfo {
        id,
        width,
        height,
        dot_clock: clock.min(FASTEST.into()) as u32,
        hsync_start: width.saturating_add(48),
        hsync_end: width.saturating_add(80),
        htotal,
        hskew: 0,
        vsync_start: height.saturating_add(3),
        vsync_end: height.saturating_add(9),
        vtotal,
        name_len: NAME.len() as u16,
        mode_flags: ModeFlag::HSYNC_POSITIVE | ModeFlag::VSYNC_NEGATIVE,
    }
}

/// The sizes to try for a window of this size, best first: as large as the window, then as large as
/// the screen, if no output takes the first. Never smaller than the window, but for what of the window
/// is outside of the screen: X shows nothing there.
fn sizes(window: (u32, u32), screen: (u16, u16)) -> Vec<(u16, u16)> {
    let fit = |n: u32, least: u16, most: u16| n.max(least.into()).min(most.into()) as u16;
    let near = (
        fit(window.0, LEAST.0, screen.0),
        fit(window.1, LEAST.1, screen.1),
    );
    let mut all = vec![near];
    if near != screen {
        all.push(screen);
    }
    all.retain(|(width, height)| mode(0, *width, *height).dot_clock >= SLOWEST);
    all
}

/// The names of the modes lie one after the other.
fn named<'a>(modes: &'a [ModeInfo], names: &[u8], name: &[u8]) -> Option<&'a ModeInfo> {
    let mut at = 0;
    for mode in modes {
        let end = at + usize::from(mode.name_len);
        if names.get(at..end) == Some(name) {
            return Some(mode);
        }
        at = end;
    }
    None
}

/// HDMI first: it needs no answer from a monitor.
fn order(name: &[u8]) -> u8 {
    u8::from(!name.starts_with(b"HDMI"))
}

/// A window that grows step by step (the user pulls its corner, or a plugin finds its size after it
/// opened) must not switch the graphics chip at each step. The old pace goes at the first step, so
/// that the mouse reaches the new part at once. The new one is made when the size has been still.
#[derive(Default)]
pub struct Settle(Option<Instant>);

impl Settle {
    /// The window has a new size. `held`: the pace covers it, or there is none. True: the pace must go now.
    pub fn changed(&mut self, held: bool, now: Instant) -> bool {
        let goes = self.0.is_none() && !held;
        if self.0.is_some() || goes {
            self.0 = Some(now);
        }
        goes
    }

    /// True once: the size has been still for long enough, the new pace can be made.
    pub fn done(&mut self, now: Instant) -> bool {
        let done = self.due(now).is_some_and(|left| left.is_zero());
        if done {
            self.0 = None;
        }
        done
    }

    /// How long until then. None: nothing waits.
    pub fn due(&self, now: Instant) -> Option<Duration> {
        self.0
            .map(|at| SETTLE.saturating_sub(now.duration_since(at)))
    }
}

pub struct Pace {
    root: Window,
    crtc: Crtc,
    output: Output,
    mode: Mode,
    /// of the mode: the mouse stays inside of it while it is on
    room: (u16, u16),
    on: Cell<bool>,
    used: Cell<Instant>,
}

impl Pace {
    /// For a window of this size. None: the screen has a clock already, or no output of it can be used.
    pub fn open(x: &RustConnection, root: Window, window: (u32, u32)) -> Option<Pace> {
        Pace::find(x, root, window).ok().flatten()
    }

    fn find(x: &RustConnection, root: Window, window: (u32, u32)) -> Done<Option<Pace>> {
        x.randr_query_version(1, 3)?.reply()?;
        let screen = x.get_geometry(root)?.reply()?;
        let sizes = sizes(window, (screen.width, screen.height));
        let Some(first) = sizes.first().copied() else {
            return Ok(None);
        };
        let all = x.randr_get_screen_resources_current(root)?.reply()?;
        // an earlier window of ours ended before it could take its mode away
        let old = named(&all.modes, &all.names, NAME);
        // of another size (another window, or an older version): it would hold the mouse in a part
        let fits = |m: &ModeInfo| (m.width, m.height) == first;
        let ours = old.filter(|m| fits(m));
        let mut free = Vec::new();
        for crtc in &all.crtcs {
            let info = x
                .randr_get_crtc_info(*crtc, all.config_timestamp)?
                .reply()?;
            match (info.mode, old) {
                (0, _) => free.push(*crtc),
                (mode, Some(old)) if mode == old.id => {
                    let Some(output) = info.outputs.first().copied() else {
                        continue;
                    };
                    let pace = Pace::new(root, *crtc, output, old);
                    if fits(old) {
                        pace.on.set(true);
                        return Ok(Some(pace));
                    }
                    if !pace.switch(x, false)? {
                        return Ok(None);
                    }
                    free.push(*crtc);
                }
                _ => return Ok(None), // a monitor: it has a clock
            }
        }
        if let Some(old) = old.filter(|m| !fits(m)) {
            // an output that does not have it: an error that changes nothing
            for output in &all.outputs {
                let _ = x.randr_delete_output_mode(*output, old.id)?.check();
            }
            let _ = x.randr_destroy_mode(old.id)?.check();
        }
        let mut outputs = Vec::new();
        for output in &all.outputs {
            let info = x
                .randr_get_output_info(*output, all.config_timestamp)?
                .reply()?;
            if info.connection == Plugged::CONNECTED || info.crtc != 0 {
                return Ok(None);
            }
            let crtc = info.crtcs.iter().find(|c| free.contains(c)).copied();
            if let Some(crtc) = crtc {
                outputs.push((order(&info.name), *output, crtc));
            }
        }
        outputs.sort();
        let mut ours = ours.copied();
        for (width, height) in sizes {
            let wanted = mode(0, width, height);
            let mode = match ours.take() {
                Some(mode) => mode,
                None => ModeInfo {
                    id: x.randr_create_mode(root, wanted, NAME)?.reply()?.mode,
                    ..wanted
                },
            };
            for (_, output, crtc) in &outputs {
                // it has it already: an error that changes nothing
                let _ = x.randr_add_output_mode(*output, mode.id)?.check();
                let pace = Pace::new(root, *crtc, *output, &mode);
                if pace.switch(x, true).unwrap_or(false) {
                    pace.on.set(true);
                    return Ok(Some(pace));
                }
                let _ = x.randr_delete_output_mode(*output, mode.id)?.check();
            }
            // no output takes this size: the next one
            let _ = x.randr_destroy_mode(mode.id)?.check();
        }
        Ok(None)
    }

    fn new(root: Window, crtc: Crtc, output: Output, mode: &ModeInfo) -> Pace {
        Pace {
            root,
            crtc,
            output,
            mode: mode.id,
            room: (mode.width, mode.height),
            on: Cell::new(false),
            used: Cell::new(Instant::now()),
        }
    }

    /// False: the mouse could not reach all of a window of this size while the pace is on.
    pub fn holds(&self, width: u32, height: u32) -> bool {
        width <= self.room.0.into() && height <= self.room.1.into()
    }

    /// The size of the screen stays as it is: we only give a part of it a clock.
    fn switch(&self, x: &RustConnection, on: bool) -> Done<bool> {
        let now = x.randr_get_screen_resources_current(self.root)?.reply()?;
        let (mode, outputs) = if on {
            (self.mode, vec![self.output])
        } else {
            (0, Vec::new())
        };
        let done = x
            .randr_set_crtc_config(
                self.crtc,
                x11rb::CURRENT_TIME,
                now.config_timestamp,
                0,
                0,
                mode,
                randr::Rotation::ROTATE0,
                &outputs,
            )?
            .reply()?;
        Ok(done.status == SetConfig::SUCCESS)
    }

    /// The user did something: pictures at full rate from now on.
    pub fn used(&self, x: &RustConnection) {
        self.used.set(Instant::now());
        if !self.on.get() && self.switch(x, true).unwrap_or(false) {
            self.on.set(true);
        }
    }

    /// How long until it can be switched off. None: it is off.
    pub fn due(&self) -> Option<Duration> {
        self.on
            .get()
            .then(|| HOLD.saturating_sub(self.used.get().elapsed()))
    }

    /// Off, if nothing was done for long enough.
    pub fn rest(&self, x: &RustConnection) {
        if self.due().is_some_and(|left| left.is_zero()) {
            self.off(x);
        }
    }

    fn off(&self, x: &RustConnection) {
        // not off after an error: we try again at the next turn, and at the end
        if self.on.get() && self.switch(x, false).unwrap_or(false) {
            self.on.set(false);
        }
    }

    /// Off, and our mode away. Before Live's screen gets its old size back.
    pub fn close(&self, x: &RustConnection) {
        self.off(x);
        let gone = |x: &RustConnection| -> Done {
            x.randr_delete_output_mode(self.output, self.mode)?
                .check()?;
            x.randr_destroy_mode(self.mode)?.check()?;
            Ok(())
        };
        if !self.on.get() {
            let _ = gone(x);
        }
        let _ = x.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate(m: &ModeInfo) -> f64 {
        f64::from(m.dot_clock) / (f64::from(m.htotal) * f64::from(m.vtotal))
    }

    #[test]
    fn our_mode_is_found_by_its_name_among_the_others() {
        let modes = [
            ModeInfo {
                name_len: 8,
                ..mode(7, 1024, 768)
            },
            mode(9, 2560, 1600),
        ];
        let mut names = b"1024x768".to_vec();
        names.extend_from_slice(NAME);
        let found = named(&modes, &names, NAME).map(|m| (m.id, m.width, m.height));
        assert_eq!(found, Some((9, 2560, 1600)));
        assert!(named(&modes[..1], b"1024x768", NAME).is_none());
        assert!(named(&modes, b"short", NAME).is_none());
    }

    /// X holds the mouse inside of the outputs that are on. A mode smaller than the screen kept it
    /// out of the right and lower part of a large window (Vital, seen on a Push on 2026-12-27).
    #[test]
    fn the_mode_is_never_smaller_than_the_window() {
        let screen = (2560, 1600);
        // Vital on a plain screen: as large as the window, else as large as the screen
        assert_eq!(sizes((1400, 820), screen), [(1400, 820), screen]);
        // a small plugin: the size that the Push is known to take
        assert_eq!(sizes((500, 300), screen), [LEAST, screen]);
        assert_eq!(sizes((1500, 300), screen), [(1500, 768), screen]);
        // Vital on a screen with two pixels for one: the link has made the screen as large
        assert_eq!(sizes((2800, 1640), (2800, 1640)), [(2800, 1640)]);
        assert_eq!(sizes((2560, 1600), screen), [screen]);
        for window in [(1, 1), (1400, 820), (2560, 1600), (2000, 1600), (2560, 900)] {
            for (width, height) in sizes(window, screen) {
                assert!(u32::from(width) >= window.0 && u32::from(height) >= window.1);
                assert!(width <= screen.0 && height <= screen.1);
            }
        }
        // a screen too small for a clock that an output takes: no pace
        assert!(sizes((300, 200), (640, 480)).is_empty());
    }

    #[test]
    fn a_mode_has_the_size_asked_for() {
        for (width, height) in [(1024, 768), (1400, 820), (2560, 1600), (2800, 1640)] {
            let m = mode(0, width, height);
            assert_eq!((m.width, m.height), (width, height));
            assert!(m.hsync_start > width && m.hsync_end > m.hsync_start);
            assert!(m.htotal > m.hsync_end);
            assert!(m.vsync_start > height && m.vsync_end > m.vsync_start);
            assert!(m.vtotal > m.vsync_end);
        }
    }

    #[test]
    fn the_mode_shows_thirty_pictures_a_second() {
        for (width, height) in [(1024, 768), (2560, 1600)] {
            let rate = rate(&mode(0, width, height));
            assert!((rate - 30.0).abs() < 0.1, "{rate}");
        }
    }

    #[test]
    fn the_clock_is_one_that_an_output_without_a_monitor_takes() {
        // a small screen gets no pace
        assert!(mode(0, LEAST.0, LEAST.1).dot_clock >= SLOWEST);
        assert!(mode(0, 640, 480).dot_clock < SLOWEST);
        // a very large one: fewer pictures, never a faster clock
        let large = mode(0, 7680, 4320);
        assert!(large.dot_clock <= FASTEST, "{}", large.dot_clock);
        let rate = rate(&large);
        assert!((3.0..30.0).contains(&rate), "{rate}");
    }

    #[test]
    fn a_window_larger_than_the_mode_is_not_held() {
        let pace = Pace::new(1, 2, 3, &mode(4, 2560, 1600));
        assert!(pace.holds(2560, 1600));
        assert!(pace.holds(1400, 820));
        assert!(!pace.holds(2561, 1600));
        assert!(!pace.holds(1400, 1601));
    }

    #[test]
    fn a_window_that_grows_step_by_step_gets_one_new_pace() {
        let (start, ms) = (Instant::now(), Duration::from_millis);
        let mut settle = Settle::default();
        // the first step: the old pace goes at once, the mouse must reach the new part
        assert!(settle.changed(false, start));
        // more steps: nothing is switched, also when the size is one that the old pace covered
        assert!(!settle.changed(false, start + ms(100)));
        assert!(!settle.changed(true, start + ms(200)));
        assert!(!settle.done(start + ms(450)));
        assert!(!settle.changed(false, start + ms(500)));
        assert_eq!(settle.due(start + ms(600)), Some(ms(300)));
        assert!(!settle.done(start + ms(899)));
        // still for long enough: one new pace, once
        assert!(settle.done(start + ms(900)));
        assert!(!settle.done(start + ms(1000)));
        assert_eq!(settle.due(start + ms(1000)), None);
    }

    #[test]
    fn a_window_that_the_pace_covers_changes_nothing() {
        let now = Instant::now();
        let mut settle = Settle::default();
        assert!(!settle.changed(true, now));
        assert_eq!(settle.due(now), None);
        assert!(!settle.done(now + SETTLE));
    }

    #[test]
    fn an_output_that_needs_no_monitor_comes_first() {
        let mut names = [&b"DP-1"[..], b"HDMI-1", b"DP-2", b"HDMI-2"];
        names.sort_by_key(|n| order(n));
        assert_eq!(names, [&b"HDMI-1"[..], b"HDMI-2", b"DP-1", b"DP-2"]);
    }
}
