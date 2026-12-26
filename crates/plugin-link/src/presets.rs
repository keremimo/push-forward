//! the sounds that Push Manager has listed for a plugin, for the Preset knob. small files, read on
//! Live's own threads and on the link's thread. never in process().

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// of our parameter. a plugin that has it too gets no knob
pub const ID: u32 = 0x5046_5052;
/// a folder for each class, 32 hex digits
const BASE: &str = "/data/push-hack/plugins/preset-lists";
/// one name in each line. line N belongs to `N.state`, from 0
const NAMES: &str = "names";
const MOST: usize = 4096;
/// what Push shows of a name
const LONG: usize = 60;
const TEXT: u64 = 1 << 20;
const STATE: u64 = 64 << 20;

pub struct Presets {
    folder: PathBuf,
    names: Vec<String>,
    now: AtomicUsize,
}

impl Presets {
    pub fn of(class: &[u8; 16]) -> Option<Presets> {
        let hex: String = class.iter().map(|b| format!("{b:02X}")).collect();
        Self::open(&Path::new(BASE).join(hex))
    }

    /// None: no list, or one sound only. then there is nothing to turn
    pub fn open(folder: &Path) -> Option<Presets> {
        let mut text = String::new();
        let file = File::open(folder.join(NAMES)).ok()?;
        file.take(TEXT).read_to_string(&mut text).ok()?;
        let name = |(n, line): (usize, &str)| {
            let seen = |c: &char| !c.is_control();
            let name: String = line.chars().filter(seen).collect();
            match name.trim() {
                "" => format!("Preset {}", n + 1),
                name => name.chars().take(LONG).collect(),
            }
        };
        let names: Vec<String> = text.lines().take(MOST).enumerate().map(name).collect();
        (names.len() >= 2).then(|| Presets {
            folder: folder.into(),
            names,
            now: AtomicUsize::new(0),
        })
    }

    pub fn steps(&self) -> i32 {
        self.names.len() as i32 - 1
    }

    /// of a value from 0 to 1
    pub fn index(&self, value: f64) -> usize {
        let last = self.names.len() - 1;
        // not a number: 0
        ((value.clamp(0.0, 1.0) * last as f64).round() as usize).min(last)
    }

    pub fn value(&self, index: usize) -> f64 {
        let last = self.names.len() - 1;
        index.min(last) as f64 / last as f64
    }

    pub fn name(&self, index: usize) -> &str {
        self.names.get(index).map_or("", String::as_str)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name.trim())
    }

    pub fn now(&self) -> usize {
        self.now.load(Ordering::Relaxed)
    }

    pub fn turn(&self, index: usize) {
        self.now.store(index, Ordering::Relaxed);
    }

    /// the whole sound. None: gone, empty or too large
    pub fn state(&self, index: usize) -> Option<Vec<u8>> {
        let mut state = Vec::new();
        let file = File::open(self.folder.join(format!("{index}.state"))).ok()?;
        file.take(STATE + 1).read_to_end(&mut state).ok()?;
        (!state.is_empty() && state.len() as u64 <= STATE).then_some(state)
    }
}
