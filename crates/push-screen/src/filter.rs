//! `midiflt` and `midipass`: while the filter is on, Live gets no buttons and pads, but for the
//! ones in the pass lists. Both files are made here if they are missing, and never made shorter: the
//! hook can have them mapped.

use crate::link::{Link, Look};
use crate::map::{Access, Map, reserve};
use push_shm::{MIDI_FILT_MAGIC, MIDI_PASS_MAGIC, MidiFilter, MidiPass};
use std::fs::{File, OpenOptions, Permissions};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::Path;

const LEN: usize = 16;
const _: () = assert!(size_of::<MidiFilter>() == LEN && size_of::<MidiPass>() == LEN);

const MAGIC: usize = 0;
const _: () =
    assert!(offset_of!(MidiFilter, magic) == MAGIC && offset_of!(MidiPass, magic) == MAGIC);
const ENABLED: usize = offset_of!(MidiFilter, enabled);
const LOW: usize = offset_of!(MidiFilter, pass_cc);
const LOW_BYTES: usize = 11; // CC 0-87
const PADS: usize = offset_of!(MidiPass, pads);
const HIGH: usize = offset_of!(MidiPass, pass_hi);
const HIGH_BYTES: usize = 5; // CC 88-127
const _: () =
    assert!(LOW + LOW_BYTES == LEN && HIGH + HIGH_BYTES == offset_of!(MidiPass, reserved));

/// What Live still gets while the filter is on.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Pass {
    /// Bit n: CC n, a button or knob.
    pub ccs: u128,
    /// The pads, their pressure and the touch strip.
    pub pads: bool,
}

pub struct Filter {
    filt: Link,
    pass: Link,
}

impl Filter {
    /// `dir`: the folder of Push Display.
    pub fn at(dir: &Path) -> Self {
        Filter {
            filt: Link::at(&dir.join("midiflt"), LEN),
            pass: Link::at(&dir.join("midipass"), LEN),
        }
    }

    /// Connects both files and makes them if needed. true: the filter can be used. The other calls
    /// do not connect. Never call this in a quiet start (before an AbletonOS update): it makes files.
    pub fn ensure(&self) -> bool {
        self.filt.ensure(|p| make(p, true).map(filt));
        self.pass.ensure(|p| make(p, true).map(pass));
        self.filt.connected()
    }

    /// true: a new file is in use, with its own state. The new Push app never heard of us: give all
    /// back to Live.
    pub fn recheck(&self) -> bool {
        // midiflt: the hook makes a new one first. Until it is ready it is not ours.
        let new = self.filt.recheck(|path, look| match look {
            Look::Other => {
                let file = OpenOptions::new().read(true).write(true).open(path).ok()?;
                if !ready(&file) {
                    return None;
                }
                prepare(path, file).map(filt)
            }
            Look::Cut => make(path, false).map(filt),
            Look::Same | Look::Gone => None,
        });
        // midipass is ours to make, but only beside a new midiflt
        let other = self.pass.recheck(|path, look| match look {
            Look::Other | Look::Cut => make(path, false).map(pass),
            Look::Gone if new => make(path, true).map(pass),
            Look::Same | Look::Gone => None,
        });
        new || other
    }

    /// As the hook sees it: any value but 0 is on. Not connected: off.
    pub fn on(&self) -> bool {
        self.filt
            .with(|m| m.load_byte(ENABLED) != 0)
            .unwrap_or_default()
    }

    /// Write the pass lists first: [`Filter::set_pass`]. Not connected: nothing.
    pub fn set_on(&self, on: bool) {
        self.filt.with(|m| m.store_byte(ENABLED, on.into()));
    }

    pub fn pass(&self) -> Pass {
        let mut ccs = [0; 16];
        let (low, high) = ccs.split_at_mut(LOW_BYTES);
        let get = |m: &Map, at: usize, to: &mut [u8]| {
            (at..).zip(to).for_each(|(at, b)| *b = m.load_byte(at));
        };
        self.filt.with(|m| get(m, LOW, low));
        let pads = self.pass.with(|m| {
            get(m, HIGH, high);
            m.load_byte(PADS) == 1
        });
        Pass {
            ccs: u128::from_le_bytes(ccs),
            pads: pads.unwrap_or_default(),
        }
    }

    /// Not connected: nothing.
    pub fn set_pass(&self, p: Pass) {
        let ccs = p.ccs.to_le_bytes();
        let (low, high) = ccs.split_at(LOW_BYTES);
        let put = |m: &Map, at: usize, from: &[u8]| {
            (at..).zip(from).for_each(|(at, b)| m.store_byte(at, *b));
        };
        self.filt.with(|m| put(m, LOW, low));
        self.pass.with(|m| {
            put(m, HIGH, high);
            m.store_byte(PADS, p.pads.into());
        });
    }

    #[cfg(test)]
    pub(crate) fn pass_connected(&self) -> bool {
        self.pass.connected()
    }
}

// --- the files ---

fn filt(m: Map) -> Map {
    if m.load(MAGIC) != MIDI_FILT_MAGIC {
        m.store(MAGIC, MIDI_FILT_MAGIC);
        m.store_byte(ENABLED, 0); // the pass list stays, as in Go
    }
    m
}

fn pass(m: Map) -> Map {
    if m.load(MAGIC) != MIDI_PASS_MAGIC {
        m.copy_in(0, &[0; LEN]);
        m.store(MAGIC, MIDI_PASS_MAGIC);
    }
    m
}

/// The hook has finished its midiflt.
fn ready(file: &File) -> bool {
    let mut start = [0; LEN];
    file.read_exact_at(&mut start, 0).is_ok() && start.starts_with(&MIDI_FILT_MAGIC.to_le_bytes())
}

fn make(path: &Path, create: bool) -> Option<Map> {
    let mut how = OpenOptions::new();
    how.read(true).write(true).create(create).mode(0o666);
    let file = how.open(path).map_err(|e| failed(path, &e)).ok()?;
    prepare(path, file)
}

/// Everybody may write it, and it belongs to the owner of the folder: Push3 does not run as root and
/// could not open a file that root made. Then real space, then the mapping.
fn prepare(path: &Path, file: File) -> Option<Map> {
    let _ = file.set_permissions(Permissions::from_mode(0o666));
    if let Some(dir) = path.parent().and_then(|d| d.metadata().ok()) {
        let _ = fchown(&file, Some(dir.uid()), Some(dir.gid()));
    }
    reserve(&file, LEN).map_err(|e| failed(path, &e)).ok()?;
    Map::new(file, LEN, Access::Write)
}

fn failed(path: &Path, e: &io::Error) {
    crate::log(format_args!("push-screen: {}: {e}", path.display()));
}
