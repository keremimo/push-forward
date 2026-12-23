//! `framebuf`: the picture for the screen. The hook makes the file and reads it. Only we write it,
//! and we never make it: two makers could each have a file of their own.

use crate::link::{Link, Look};
use crate::map::{Access, Map};
use push_draw::Frame;
use push_shm::{FRAME_BYTES, Framebuf, MODE_PASS, MODE_TAKEOVER, SHM_MAGIC};
use std::fmt;
use std::fs::OpenOptions;
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const MODE: usize = offset_of!(Framebuf, mode);
const SEQ: usize = offset_of!(Framebuf, frame_seq);
const PIXELS: usize = offset_of!(Framebuf, pixels);

/// No framebuf: Push Display is not installed, or Push3 has not started yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NoHook;

impl fmt::Display for NoHook {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("display hook not connected")
    }
}

impl std::error::Error for NoHook {}

pub struct Screen {
    link: Link,
    keep_mode: AtomicBool,
}

impl Screen {
    pub fn at(path: &Path) -> Self {
        Screen {
            link: Link::at(path, size_of::<Framebuf>()),
            keep_mode: AtomicBool::new(false),
        }
    }

    /// Connects if not connected. Some: this call did it, with the number of the last frame. 0 = the
    /// hook has just started and nobody drew yet. A screen that an earlier run of us left taken goes
    /// back to Live.
    pub fn ensure(&self) -> Option<u32> {
        let mut first = None;
        self.link.ensure(|path| {
            let m = open(path)?;
            let seq = m.load(SEQ);
            if seq > 0 && !self.keep_mode.load(Relaxed) && m.swap(MODE, MODE_TAKEOVER, MODE_PASS) {
                crate::log(format_args!(
                    "push-screen: screen was still taken, back to Live"
                ));
            }
            first = Some(seq);
            Some(m)
        });
        first
    }

    /// true: a new file, taken as it is. The new Push app never heard of us: give all back to Live.
    pub fn recheck(&self) -> bool {
        self.link.recheck(|path, look| {
            if look == Look::Other {
                open(path)
            } else {
                None
            }
        })
    }

    /// The next `ensure` leaves the mode alone. For a caller that comes late: 2 is no leftover then,
    /// somebody draws now.
    pub fn keep_mode(&self) {
        self.keep_mode.store(true, Relaxed);
    }

    pub fn connected(&self) -> bool {
        self.link.connected()
    }

    /// Not connected: Live has the screen.
    pub fn mode(&self) -> u32 {
        self.link.with(|m| m.load(MODE)).unwrap_or(MODE_PASS)
    }

    pub fn set_mode(&self, mode: u32) -> Result<(), NoHook> {
        self.link.with(|m| m.store(MODE, mode)).ok_or(NoHook)
    }

    /// Only if the mode is `from` now: takes nothing from somebody who came in between.
    pub fn swap_mode(&self, from: u32, to: u32) -> bool {
        self.link
            .with(|m| m.swap(MODE, from, to))
            .unwrap_or_default()
    }

    /// Not connected: 0.
    pub fn frame_seq(&self) -> u32 {
        self.link.with(|m| m.load(SEQ)).unwrap_or_default()
    }

    /// Both halves (Push 3 sends each frame twice), then the number.
    pub fn write(&self, f: &Frame) -> Result<(), NoHook> {
        self.link
            .with(|m| {
                m.copy_in(PIXELS, f);
                m.copy_in(PIXELS + FRAME_BYTES, f);
                m.count_up(SEQ);
            })
            .ok_or(NoHook)
    }

    /// What we drew last, and the mode. None: not connected, `out` stays.
    pub fn read(&self, out: &mut Frame) -> Option<u32> {
        self.link.with(|m| {
            m.copy_out(PIXELS, out);
            m.load(MODE)
        })
    }
}

// None: not there or not ready. No create, see above.
fn open(path: &Path) -> Option<Map> {
    let file = OpenOptions::new().read(true).write(true).open(path).ok()?;
    let m = Map::new(file, size_of::<Framebuf>(), Access::Write)?;
    (m.load(offset_of!(Framebuf, magic)) == SHM_MAGIC).then_some(m)
}
