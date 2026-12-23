//! `mirror`: the frame that really goes to the screen, also Live's own. Only the hook makes and
//! writes it; here it is mapped for reading only.

use crate::link::{Link, Look};
use crate::map::{Access, Map};
use push_draw::Frame;
use push_shm::{MIRROR_MAGIC, MIRROR_VERSION, Mirror as File};
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::time::Duration;

const SEQ: usize = offset_of!(File, seq);

pub struct Mirror(Link);

impl Mirror {
    pub fn at(path: &Path) -> Self {
        Mirror(Link::at(path, size_of::<File>()))
    }

    pub fn ensure(&self) {
        self.0.ensure(open);
    }

    /// true: a new file.
    pub fn recheck(&self) -> bool {
        self.0.recheck(|path, look| {
            if look == Look::Other {
                open(path)
            } else {
                None
            }
        })
    }

    pub fn connected(&self) -> bool {
        self.0.connected()
    }

    /// Number of the last whole frame, always even. Not connected: 0.
    pub fn seq(&self) -> u32 {
        self.0.with(|m| m.load(SEQ) & !1).unwrap_or_default()
    }

    /// The last whole frame and its number. None: not connected (`out` stays), or the hook wrote
    /// each time we looked (`out` can be a mix).
    pub fn read(&self, out: &mut Frame) -> Option<u32> {
        self.0.with(|m| {
            for _ in 0..4 {
                let seq = m.load(SEQ);
                if seq & 1 != 0 {
                    std::thread::sleep(Duration::from_millis(1)); // half a frame
                    continue;
                }
                m.copy_out(offset_of!(File, pixels), out);
                if m.load_after_copy(SEQ) == seq {
                    from_wire(out);
                    return Some(seq);
                }
            }
            None
        })?
    }
}

/// push_draw::to_wire in place: that one needs a second frame. A test holds them together.
pub(crate) fn from_wire(f: &mut Frame) {
    for p in f.as_chunks_mut().0 {
        *p = (u32::from_le_bytes(*p) ^ 0xffe7_f3e7).to_le_bytes();
    }
}

fn open(path: &Path) -> Option<Map> {
    let file = std::fs::File::open(path).ok()?;
    let m = Map::new(file, size_of::<File>(), Access::Read)?;
    let ready = m.load(offset_of!(File, magic)) == MIRROR_MAGIC
        && m.load(offset_of!(File, version)) == MIRROR_VERSION;
    ready.then_some(m)
}
