//! `framebuf`: the picture for the screen. The hook makes the file and reads it. Only we write it,
//! and we never make it: two makers could each have a file of their own. [`Watch`] is for a program
//! beside the one that draws.

use crate::link::{Link, Look, lock};
use crate::map::{Access, Id, Map};
use push_draw::Frame;
use push_shm::{FRAME_BYTES, Framebuf, MODE_PASS, MODE_TAKEOVER, SHM_MAGIC};
use std::fmt;
use std::fs::OpenOptions;
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::*, fence};
use std::time::Duration;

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
    /// File and number of the last frame, as we know them.
    last: Mutex<Option<(Id, u32)>>,
    restarted: AtomicBool,
}

impl Screen {
    /// Only looks: for a program that does not draw.
    pub fn watch(path: &Path) -> Watch {
        Watch(Link::at(path, size_of::<Framebuf>()))
    }

    pub fn at(path: &Path) -> Self {
        Screen {
            link: Link::at(path, size_of::<Framebuf>()),
            keep_mode: AtomicBool::new(false),
            last: Mutex::new(None),
            restarted: AtomicBool::new(false),
        }
    }

    /// Connects if not connected. Some: this call did it, with the number of the last frame. 0 = the
    /// hook has just started and nobody drew yet. A screen that an earlier run of us left taken goes
    /// back to Live.
    pub fn ensure(&self) -> Option<u32> {
        let mut first = None;
        self.link.ensure(|path| {
            let m = open(path, Access::Write)?;
            let seq = m.load(SEQ);
            if seq > 0 && !self.keep_mode.load(Relaxed) && m.swap(MODE, MODE_TAKEOVER, MODE_PASS) {
                crate::log(format_args!(
                    "push-screen: screen was still taken, back to Live"
                ));
            }
            self.look_at(&m, seq, seq);
            first = Some(seq);
            Some(m)
        });
        first
    }

    /// true: a new file, taken as it is. The new Push app never heard of us: give all back to Live.
    /// This also answers [`Screen::restarted`]: a restart before the new file is not said again.
    pub fn recheck(&self) -> bool {
        let new = self.link.recheck(|path, look| {
            let m = if look == Look::Other {
                open(path, Access::Write)
            } else {
                None
            }?;
            let seq = m.load(SEQ);
            self.look_at(&m, seq, seq);
            Some(m)
        });
        if new {
            self.restarted.store(false, Relaxed);
        }
        new
    }

    /// true, once: Push3 has started again on the same files (a crash, a restart). `recheck` does not
    /// see that. The screen shows Live again, but a filter that was on is still on: Live gets no
    /// buttons. The caller does what it does after a true `recheck`. Ask on the same timer.
    ///
    /// Only the hook sets the number of the last frame back to 0, so this needs one frame of us before
    /// the restart. Write one before you take the buttons. And only one program may draw, through one
    /// `Screen`: frames of another one can hide a restart.
    pub fn restarted(&self) -> bool {
        self.link.with(|m| {
            let seq = m.load(SEQ);
            self.look_at(m, seq, seq);
        });
        self.restarted.swap(false, Relaxed)
    }

    /// The number is `found` now, and `left` after us.
    fn look_at(&self, m: &Map, found: u32, left: u32) {
        let mut last = lock(&self.last);
        if last.is_some_and(|(id, seq)| id == m.id() && found < seq) {
            self.restarted.store(true, Relaxed);
        }
        *last = Some((m.id(), left));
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
                let was = m.count_up(SEQ);
                self.look_at(m, was, was.wrapping_add(1));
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

/// Tries for a whole picture. The writer needs far less than 1 ms for one.
const TRIES: usize = 10;

/// `framebuf` while another program draws. Mapped for reading only, and nothing here writes: only one
/// program may draw, and `Screen::ensure` would take the screen away from it.
pub struct Watch(Link);

impl Watch {
    pub fn ensure(&self) {
        self.0.ensure(|path| open(path, Access::Read));
    }

    /// true: a new file.
    pub fn recheck(&self) -> bool {
        self.0.recheck(|path, look| {
            if look == Look::Other {
                open(path, Access::Read)
            } else {
                None
            }
        })
    }

    pub fn connected(&self) -> bool {
        self.0.connected()
    }

    /// What was drawn last, and the mode. None: not connected (`out` stays).
    ///
    /// Not half of two pictures: the writer fills the first half, then the second. We read them the
    /// other way round. A byte that was new in the second one is new in all of the first one, so the
    /// same bytes in both are one picture. Else again after 1 ms. After 10 tries the first half as it
    /// is: somebody keeps two different ones there, or never stops writing.
    pub fn read_whole(&self, out: &mut Frame) -> Option<u32> {
        for left in (0..TRIES).rev() {
            let (whole, mode) = self.0.with(|m| {
                m.copy_out(PIXELS + FRAME_BYTES, out);
                fence(Acquire); // then the other one
                (first_half(m, out), m.load_after_copy(MODE))
            })?;
            if whole || left == 0 {
                return Some(mode);
            }
            std::thread::sleep(Duration::from_millis(1)); // nothing is locked
        }
        None
    }
}

/// Copies the first half into `out`. true: the same was there. In small pieces, so nobody needs a
/// second frame.
fn first_half(m: &Map, out: &mut Frame) -> bool {
    let mut piece = [0; 4096];
    let mut same = true;
    for (i, there) in out.as_chunks_mut().0.iter_mut().enumerate() {
        m.copy_out(PIXELS + i * piece.len(), &mut piece);
        if *there != piece {
            *there = piece;
            same = false;
        }
    }
    same
}

const _: () = assert!(FRAME_BYTES.is_multiple_of(4096));

// None: not there or not ready. No create, see above.
fn open(path: &Path, access: Access) -> Option<Map> {
    let write = access == Access::Write;
    let file = OpenOptions::new().read(true).write(write).open(path).ok()?;
    let m = Map::new(file, size_of::<Framebuf>(), access)?;
    (m.load(offset_of!(Framebuf, magic)) == SHM_MAGIC).then_some(m)
}
