//! `lights`: what Push3 wants each light to be. Only the hook writes it, also while it holds the lights
//! back for a hack. Here it is mapped for reading only.

use crate::link::{Link, Look};
use crate::map::{Access, Map};
use push_shm::{LIGHT_COUNT, LIGHTS_MAGIC, LIGHTS_VERSION, Lights as File, light_sends};
use std::fs;
use std::mem::{offset_of, size_of};
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering::SeqCst, fence};

pub struct Lights {
    file: Link,
    proc: PathBuf,
}

/// All lights in one moment.
#[derive(Clone, PartialEq, Eq)]
pub struct Lit([u32; LIGHT_COUNT]);

/// Channel and value to send, one after the other.
pub type Sends = [Option<(u8, u8)>; 2];

impl Lights {
    /// `proc`: /proc, to see if the Push3 that wrote it still runs.
    pub fn at(path: &Path, proc: &Path) -> Self {
        Lights {
            file: Link::at(path, size_of::<File>()),
            proc: proc.into(),
        }
    }

    pub fn ensure(&self) {
        self.file.ensure(open);
    }

    /// true: a new file.
    pub fn recheck(&self) -> bool {
        self.file.recheck(|path, look| match look {
            Look::Other => open(path),
            _ => None,
        })
    }

    /// None: not connected, no light yet, or not of the Push3 that runs now: an older hook does not write
    /// this file. If the filter goes off first, no light is missed that the hook held back.
    pub fn read(&self) -> Option<Lit> {
        fence(SeqCst); // other half: lights_noted in the hook
        let (pid, boot, lit) = self.file.with(|m| {
            let head = |at| m.load(at);
            let ready = head(offset_of!(File, magic)) == LIGHTS_MAGIC
                && head(offset_of!(File, version)) == LIGHTS_VERSION;
            let lit = std::array::from_fn(|i| m.load(offset_of!(File, all) + 4 * i));
            let whose = (head(offset_of!(File, pid)), head(offset_of!(File, boot)));
            ready.then_some((whose.0, whose.1, Lit(lit)))
        })??;
        let known = lit.0.iter().any(|l| *l != 0);
        (known && self.runs(pid, boot)).then_some(lit)
    }

    fn runs(&self, pid: u32, boot: u32) -> bool {
        let text = |path: &str| fs::read_to_string(self.proc.join(path)).unwrap_or_default();
        let id = text("sys/kernel/random/boot_id");
        let now = id.get(..8).and_then(|id| u32::from_str_radix(id, 16).ok());
        now == Some(boot) && text(&format!("{pid}/comm")) == "Push3\n"
    }
}

impl Lit {
    pub fn pad(&self, note: u8) -> Sends {
        self.sends(usize::from(note))
    }

    pub fn button(&self, cc: u8) -> Sends {
        self.sends(128 + usize::from(cc))
    }

    /// One that Push3 never lit is dark.
    fn sends(&self, place: usize) -> Sends {
        match light_sends(self.0.get(place).copied().unwrap_or_default()) {
            [None, _] => [Some((0, 0)), None],
            sends => sends,
        }
    }
}

fn open(path: &Path) -> Option<Map> {
    Map::open(path, size_of::<File>(), Access::Read)
}
