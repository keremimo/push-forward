//! A pace for the pictures of the plugin on Live's screen, only while its window is used.
//!
//! Live's screen has no monitor. Without one, X shows a new picture of a program only once in a
//! second: what a click did would be seen seconds later. An output that is switched on has a clock
//! of its own, and X shows the pictures at its rate. So we switch on an output that nothing is
//! plugged into, with a mode of our own, while mouse and keys come, and off soon after: a plugin
//! that draws all the time costs a part of a processor for each picture.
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
/// A mode with this name is ours, also one that an earlier window left.
const NAME: &[u8] = b"push-hack-pace";
/// 1024x768, 30 times a second: the timing of the standard mode with half its clock.
const WIDTH: u16 = 1024;
const HEIGHT: u16 = 768;
const CLOCK: u32 = 32_500_000;

fn mode(id: u32) -> ModeInfo {
    ModeInfo {
        id,
        width: WIDTH,
        height: HEIGHT,
        dot_clock: CLOCK,
        hsync_start: 1048,
        hsync_end: 1184,
        htotal: 1344,
        hskew: 0,
        vsync_start: 771,
        vsync_end: 777,
        vtotal: 806,
        name_len: NAME.len() as u16,
        mode_flags: ModeFlag::HSYNC_NEGATIVE | ModeFlag::VSYNC_NEGATIVE,
    }
}

/// The names of the modes lie one after the other.
fn named(modes: &[ModeInfo], names: &[u8], name: &[u8]) -> Option<Mode> {
    let mut at = 0;
    for mode in modes {
        let end = at + usize::from(mode.name_len);
        if names.get(at..end) == Some(name) {
            return Some(mode.id);
        }
        at = end;
    }
    None
}

/// HDMI first: it needs no answer from a monitor.
fn order(name: &[u8]) -> u8 {
    u8::from(!name.starts_with(b"HDMI"))
}

pub struct Pace {
    root: Window,
    crtc: Crtc,
    output: Output,
    mode: Mode,
    on: Cell<bool>,
    used: Cell<Instant>,
}

impl Pace {
    /// None: the screen has a clock already, or no output of it can be used.
    pub fn open(x: &RustConnection, root: Window) -> Option<Pace> {
        Pace::find(x, root).ok().flatten()
    }

    fn find(x: &RustConnection, root: Window) -> Done<Option<Pace>> {
        x.randr_query_version(1, 3)?.reply()?;
        let screen = x.get_geometry(root)?.reply()?;
        if screen.width < WIDTH || screen.height < HEIGHT {
            return Ok(None);
        }
        let all = x.randr_get_screen_resources_current(root)?.reply()?;
        let ours = named(&all.modes, &all.names, NAME);
        let mut free = Vec::new();
        for crtc in &all.crtcs {
            let info = x
                .randr_get_crtc_info(*crtc, all.config_timestamp)?
                .reply()?;
            match (info.mode, ours) {
                (0, _) => free.push(*crtc),
                // an earlier window of ours ended before it could switch it off
                (mode, Some(ours)) if mode == ours => {
                    let Some(output) = info.outputs.first().copied() else {
                        continue;
                    };
                    let pace = Pace::new(root, *crtc, output, ours);
                    pace.on.set(true);
                    return Ok(Some(pace));
                }
                _ => return Ok(None), // a monitor: it has a clock
            }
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
        let mode = match ours {
            Some(mode) => mode,
            None => x.randr_create_mode(root, mode(0), NAME)?.reply()?.mode,
        };
        for (_, output, crtc) in outputs {
            // it has it already: an error that changes nothing
            let _ = x.randr_add_output_mode(output, mode)?.check();
            let pace = Pace::new(root, crtc, output, mode);
            if pace.switch(x, true).unwrap_or(false) {
                pace.on.set(true);
                return Ok(Some(pace));
            }
            let _ = x.randr_delete_output_mode(output, mode)?.check();
        }
        let _ = x.randr_destroy_mode(mode)?.check();
        Ok(None)
    }

    fn new(root: Window, crtc: Crtc, output: Output, mode: Mode) -> Pace {
        Pace {
            root,
            crtc,
            output,
            mode,
            on: Cell::new(false),
            used: Cell::new(Instant::now()),
        }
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

    #[test]
    fn our_mode_is_found_by_its_name_among_the_others() {
        let modes = [
            ModeInfo {
                name_len: 8,
                ..mode(7)
            },
            mode(9),
        ];
        let mut names = b"1024x768".to_vec();
        names.extend_from_slice(NAME);
        assert_eq!(named(&modes, &names, NAME), Some(9));
        assert_eq!(named(&modes[..1], b"1024x768", NAME), None);
        assert_eq!(named(&modes, b"short", NAME), None);
    }

    #[test]
    fn the_mode_shows_thirty_pictures_a_second() {
        let m = mode(0);
        let rate = f64::from(m.dot_clock) / (f64::from(m.htotal) * f64::from(m.vtotal));
        assert!((rate - 30.0).abs() < 0.1, "{rate}");
    }

    #[test]
    fn an_output_that_needs_no_monitor_comes_first() {
        let mut names = [&b"DP-1"[..], b"HDMI-1", b"DP-2", b"HDMI-2"];
        names.sort_by_key(|n| order(n));
        assert_eq!(names, [&b"HDMI-1"[..], b"HDMI-2", b"DP-1", b"DP-2"]);
    }
}
