//! `midiflt` and `midipass`: while the filter is on, Live gets no buttons and pads, but for the
//! ones in the pass lists. Both files are made here if they are missing, and never made shorter: the
//! hook can have them mapped.

use crate::link::{Link, Look, lock};
use crate::map::{Access, Map, reserve};
use push_shm::{MIDI_FILT_MAGIC, MIDI_PASS_MAGIC, MidiFilter, MidiPass, Region};
use rustix::fs::OFlags;
use std::fs::{File, OpenOptions, Permissions};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::Path;
use std::sync::Mutex;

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
const REGION: usize = offset_of!(MidiPass, region);
const REGION_BYTES: usize = 5; // mark, column, row, width, height
const _: () = assert!(LOW + LOW_BYTES == LEN && HIGH + HIGH_BYTES == REGION);
const _: () = assert!(REGION + REGION_BYTES == offset_of!(MidiPass, reserved));

/// What Live still gets while the filter is on.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Pass {
    /// Bit n: CC n, a button or knob.
    pub ccs: u128,
    /// The pads, their pressure and the touch strip.
    pub pads: bool,
    /// With `pads` off: these pads stay ours, Live gets the other pads, their pressure and the touch
    /// strip. Only a hook with [`push_shm::CAN_REGION`] in its file knows this. An older one holds
    /// all pads back.
    pub region: Option<Region>,
}

pub struct Filter {
    filt: Link,
    pass: Link,
    /// One `ensure` or `recheck` at a time: they open files, that can wait for the disk.
    slow: Mutex<()>,
    /// What `set` wrote last into this midiflt. Held while both files are written or exchanged, so
    /// "on" and its lists are always in the same files.
    last: Mutex<Option<Pass>>,
    taken: Option<fn()>,
}

impl Filter {
    /// `dir`: the folder of Push Display.
    pub fn at(dir: &Path) -> Self {
        Filter {
            filt: Link::at(&dir.join("midiflt"), LEN),
            pass: Link::at(&dir.join("midipass"), LEN),
            slow: Mutex::new(()),
            last: Mutex::new(None),
            taken: None,
        }
    }

    /// `taken` runs each time after the filter went on.
    pub fn on_take(mut self, taken: fn()) -> Self {
        self.taken = Some(taken);
        self
    }

    /// Connects both files and makes them if needed. true: the filter can be used. The other calls
    /// do not connect. Never call this in a quiet start (before an AbletonOS update): it makes files.
    pub fn ensure(&self) -> bool {
        let _one = lock(&self.slow);
        self.filt.ensure(|p| make(p, true).map(filt));
        if self.pass.ensure(|p| make(p, true).map(pass)) {
            self.set_pass(*lock(&self.last));
        }
        self.filt.connected()
    }

    /// true: a new file is in use. The new Push app never heard of us: give all back to Live. A new
    /// midiflt starts off, as the hook made it, and what `set` wrote before is forgotten. A new
    /// midipass beside the same midiflt gets the last list.
    ///
    /// Push3 started again on the same files: false. See [`crate::Screen::restarted`].
    pub fn recheck(&self) -> bool {
        let _one = lock(&self.slow);
        // midiflt: the hook makes a new one first. Until it is ready it is not ours.
        let new_filt = self.filt.look(|path, look| match look {
            Look::Other => {
                let file = open(path, false).ok()?;
                if !ready(&file) {
                    return None;
                }
                prepare(path, file).map(filt)
            }
            Look::Cut => make(path, false).map(filt),
            Look::Nothing | Look::Same | Look::Gone => None,
        });
        // midipass is ours to make, but only beside a midiflt
        let new = new_filt.is_some();
        let had = self.pass.mapped().is_some();
        let mut old = false;
        let new_pass = self.pass.look(|path, look| {
            old = new && look != Look::Same;
            match look {
                Look::Other | Look::Cut => make(path, false).map(pass),
                Look::Gone if new => make(path, true).map(pass),
                Look::Nothing if new || self.filt.connected() => make(path, true).map(pass),
                Look::Nothing | Look::Same | Look::Gone => None,
            }
        });
        // all files are open: from here on nothing waits for the disk
        let mut last = lock(&self.last);
        if new {
            // an old Push3 that still runs reads the old file, and nobody can reach that one later
            if self.on() {
                self.enable(false);
            }
            self.filt.take(new_filt);
            *last = None;
        }
        let changed = new_pass.is_some();
        // the hook does not see the old midipass any more. None is better, the next round tries again
        if changed || old {
            self.pass.take(new_pass);
            self.set_pass(*last);
        }
        new || (changed && had)
    }

    /// As the hook sees it: any value but 0 is on. Not connected: off.
    pub fn on(&self) -> bool {
        self.filt
            .with(|m| m.load_byte(ENABLED) != 0)
            .unwrap_or_default()
    }

    pub fn pass(&self) -> Pass {
        let _both = lock(&self.last);
        let mut ccs = [0; 16];
        let (low, high) = ccs.split_at_mut(LOW_BYTES);
        let get = |m: &Map, at: usize, to: &mut [u8]| {
            (at..).zip(to).for_each(|(at, b)| *b = m.load_byte(at));
        };
        self.filt.with(|m| get(m, LOW, low));
        let mut region = [0; REGION_BYTES];
        let pads = self.pass.with(|m| {
            get(m, HIGH, high);
            get(m, REGION, &mut region);
            m.load_byte(PADS) == 1
        });
        Pass {
            ccs: u128::from_le_bytes(ccs),
            pads: pads.unwrap_or_default(),
            region: Region::read(region),
        }
    }

    /// On: Live gets only what is in `pass`. Off: Live gets all, `pass` is only stored. Not
    /// connected: nothing.
    pub fn set(&self, on: bool, pass: Pass) {
        let mut last = lock(&self.last);
        if self.filt.connected() {
            *last = Some(pass);
        }
        // "on" only beside its lists. The hook can meet a mix for one event, if it has just read "on"
        if !on {
            self.enable(false);
        }
        self.filt
            .with(|m| put(m, LOW, &pass.ccs.to_le_bytes()[..LOW_BYTES]));
        self.set_pass(Some(pass));
        if on {
            let was = self.on();
            self.enable(true);
            if let Some(taken) = self.taken.filter(|_| !was) {
                taken();
            }
        }
    }

    /// Only if Live gets the pads. The buttons, and "on", stay as they are: who turns the filter off at the
    /// same time wins. Nothing before the first `set`.
    pub fn let_pads(&self, pads: bool) {
        let mut last = lock(&self.last);
        if let Some(pass) = &mut *last {
            pass.pads = pads;
        }
        self.set_pass(*last);
    }

    fn enable(&self, on: bool) {
        self.filt.with(|m| m.store_byte(ENABLED, on.into()));
    }

    /// The part in midipass. The caller holds `last`.
    fn set_pass(&self, p: Option<Pass>) {
        let Some(p) = p else { return };
        self.pass.with(|m| {
            put(m, HIGH, &p.ccs.to_le_bytes()[LOW_BYTES..]);
            let mut now = [0; REGION_BYTES];
            (REGION..)
                .zip(&mut now)
                .for_each(|(at, b)| *b = m.load_byte(at));
            for (at, byte) in stores(now, p.pads, p.region) {
                m.store_byte(at, byte);
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn pass_connected(&self) -> bool {
        self.pass.connected()
    }
}

fn put(m: &Map, at: usize, from: &[u8]) {
    (at..).zip(from).for_each(|(at, b)| m.store_byte(at, *b));
}

/// The bytes to store for `pads` and `region`, in this order. `now`: the bytes of the region as they are.
///
/// The hook reads while we write. So what stands there between two stores is, for the pads, what
/// stood there before or what stands there after: when Live gets all pads, `pads` goes first, since
/// no region counts from then on. When they are taken from it, `pads` goes last. A region has all its
/// numbers before its mark comes. The same region is not written again. Only from one region to
/// another there is a moment with none, in which all pads are ours.
///
/// The hook reads the bytes one by one, so one event in these nanoseconds can still meet a mix. The
/// worst case is one press that goes to the wrong side: its release follows it, see the hook.
pub(crate) fn stores(
    now: [u8; REGION_BYTES],
    pads: bool,
    region: Option<Region>,
) -> impl Iterator<Item = (usize, u8)> {
    let want = region.map_or([0; REGION_BYTES], Region::write);
    // no Vec: `set` takes no new memory
    let region = (now != want).then(|| {
        let [mark, column, row, width, height] = want;
        [
            (REGION, 0),
            (REGION + 1, column),
            (REGION + 2, row),
            (REGION + 3, width),
            (REGION + 4, height),
            (REGION, mark),
        ]
    });
    let (first, last) = (pads.then_some((PADS, 1)), (!pads).then_some((PADS, 0)));
    first
        .into_iter()
        .chain(region.into_iter().flatten())
        .chain(last)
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

/// Never through a link: the folder belongs to user ableton, we are root and change mode and owner.
fn open(path: &Path, create: bool) -> io::Result<File> {
    let mut how = OpenOptions::new();
    how.read(true).write(true).create(create).mode(0o666);
    how.custom_flags(OFlags::NOFOLLOW.bits() as i32).open(path)
}

fn make(path: &Path, create: bool) -> Option<Map> {
    let file = open(path, create).map_err(|e| failed(path, &e)).ok()?;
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
