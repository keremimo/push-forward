//! The scan switch: one byte in Live's Preferences.cfg, AreSystemPathsEnabled. Live reads it only at
//! its start.

use crate::files::place::{
    Folder, Kind, Owner, is_temporary, reason, rename_over, shown, temporary,
};
use rustix::fs::fsync;
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fmt::{self, Display, Formatter};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

const NAME: &str = "Preferences.cfg";
/// It has about 100 KB.
const MOST: u64 = 16 << 20;

const MARKER: &[u8] = b"\x0fVst3Preferences";
/// After the marker: number of fields, then the byte. Live 12.3 and older: 4 fields. Live 12.4: 3, and
/// then the list of fields (first marker) must name AreSystemPathsEnabled first.
const FIELDS: [u8; 4] = [4, 0, 0, 0];
const FIELDS_124: [u8; 4] = [3, 0, 0, 0];
const FIRST_124: &str = "AreSystemPathsEnabled";

#[derive(Debug, PartialEq)]
pub enum No {
    Layout,
    File,
    Else(String),
}

impl Display for No {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(match self {
            No::Layout => "unexpected Preferences.cfg layout",
            No::File => "no Live Preferences.cfg found",
            No::Else(text) => text,
        })
    }
}

/// Where the byte is, and its value. The last marker wins.
pub fn flag(data: &[u8]) -> Result<(usize, bool), No> {
    let find = |w: &[u8]| w[0] == MARKER[0] && w == MARKER; // the first alone is fast
    let last = data.windows(MARKER.len()).rposition(find);
    let last = last.ok_or(No::Layout)?;
    let at = last + MARKER.len() + FIELDS.len();
    let on = match data.get(at) {
        Some(0) => false,
        Some(1) => true,
        _ => return Err(No::Layout),
    };
    let fields = &data[at - FIELDS.len()..at];
    if fields == FIELDS_124 {
        let first = data.windows(MARKER.len()).position(find).unwrap_or(last);
        let mut want = FIELDS_124.to_vec();
        want.extend((FIRST_124.len() as u32).to_le_bytes());
        want.extend(FIRST_124.encode_utf16().flat_map(u16::to_le_bytes));
        if first == last || !data[first + MARKER.len()..].starts_with(&want) {
            return Err(No::Layout);
        }
    } else if fields != FIELDS {
        return Err(No::Layout);
    }
    Ok((at, on))
}

/// The same with the switch there. Nothing else changes.
pub fn with_flag(data: &[u8], on: bool) -> Result<Vec<u8>, No> {
    let (at, _) = flag(data)?;
    let mut data = data.to_vec();
    data[at] = on.into();
    Ok(data)
}

/// "Live 12.4.25b1" is 12, 4, 25, 1. No "b": after its betas.
fn version(name: &str) -> Option<[u32; 4]> {
    let number = |text: &str| {
        let good = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        good.then(|| text.parse().unwrap_or(u32::MAX))
    };
    let rest = name.strip_prefix("Live ")?;
    let (rest, beta) = match rest.split_once('b') {
        Some((rest, beta)) => (rest, number(beta)?),
        None => (rest, u32::MAX),
    };
    let all: Option<Vec<_>> = rest.split('.').map(number).collect();
    match all?[..] {
        [a, b] => Some([a, b, 0, beta]),
        [a, b, c] => Some([a, b, c, beta]),
        _ => None,
    }
}

/// The steps of `replace`, in order. Rename before the data is on the disk: an empty file after a power
/// cut. Folder not synced: the old file can come back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Write,
    Sync,
    Rename,
    SyncFolder,
}

/// Before each step. For tests; an error: the step fails.
pub type Before = dyn Fn(Step, &OsStr) -> io::Result<()> + Send + Sync;

pub struct Prefs {
    /// folder with "Live 12..." in it
    pub configs: PathBuf,
    pub backup: PathBuf,
    pub before: Option<Box<Before>>,
}

/// The file of the newest Live.
pub struct Found {
    pub path: PathBuf,
    folder: Folder,
}

struct Content {
    data: Vec<u8>,
    mode: u32,
    owner: Owner,
}

impl Prefs {
    pub fn new(configs: &Path, backup: &Path) -> Prefs {
        Prefs {
            configs: configs.into(),
            backup: backup.into(),
            before: None,
        }
    }

    /// Follows no link below `configs`.
    pub fn find(&self) -> Result<Found, No> {
        let top = open(&self.configs).map_err(|_| No::File)?;
        let names = top.names().map_err(|_| No::File)?;
        let mut all: Vec<_> = names
            .into_iter()
            .filter(|(_, kind)| *kind == Kind::Folder)
            .filter_map(|(name, _)| Some((version(name.to_str()?)?, name)))
            .collect();
        all.sort();
        for (_, name) in all.into_iter().rev() {
            if let Ok(folder) = top.open(&name)
                && folder.look(NAME.as_ref()).is_ok()
            {
                let path = self.configs.join(name).join(NAME);
                return Ok(Found { path, folder });
            }
        }
        Err(No::File)
    }

    /// Our new files that a cut left, beside the settings and beside the backup.
    pub fn tidy(&self) {
        let found = self.find().ok().map(|found| found.folder);
        let backup = self.backup.parent().and_then(|dir| open(dir).ok());
        for folder in found.into_iter().chain(backup) {
            for (name, kind) in folder.names().unwrap_or_default() {
                if kind == Kind::File && is_temporary(&name) {
                    let _ = folder.unlink(&name);
                }
            }
        }
    }

    /// The switch, as the file says it.
    pub fn read(&self, found: &Found) -> Result<bool, No> {
        flag(&read(found)?.data).map(|(_, on)| on)
    }

    /// Every check that must pass before Live stops, and the backup. false: it is so already.
    pub fn prepare(&self, on: bool) -> Result<bool, No> {
        Ok(self.checked(on)?.is_some())
    }

    fn checked(&self, on: bool) -> Result<Option<(Found, Content)>, No> {
        let found = self.find()?;
        let old = read(&found)?;
        if flag(&old.data)?.1 == on {
            return Ok(None);
        }
        // the switch in it can be read: never a bad file over a good backup
        let backup = |e: String| No::Else(format!("backup: {e}"));
        let (Some(dir), Some(name)) = (self.backup.parent(), self.backup.file_name()) else {
            return Err(backup("no path".into()));
        };
        fs::create_dir_all(dir).map_err(|e| backup(e.to_string()))?;
        let dir = open(dir).map_err(|e| backup(reason(e)))?;
        let ours = dir.owner().map_err(|e| backup(reason(e)))?;
        self.replace(&dir, name, &old.data, 0o644, ours)
            .map_err(|e| backup(e.to_string()))?;
        Ok(Some((found, old)))
    }

    /// While Live is stopped. Reads the file only now: Live saves it while it runs, and that must not
    /// be lost. So all checks are done again. After `until` nothing changes: somebody else may have
    /// started Live.
    pub fn change(&self, on: bool, until: Instant) -> Result<(), No> {
        let Some((found, old)) = self.checked(on)? else {
            return Ok(());
        };
        if Instant::now() >= until {
            return Err(No::Else("there was not enough time".into()));
        }
        let new = with_flag(&old.data, on)?;
        let write = |data| self.replace(&found.folder, NAME.as_ref(), data, old.mode, old.owner);
        write(&new).map_err(|e| No::Else(e.to_string()))?;
        if read(&found).is_ok_and(|now| now.data == new) {
            return Ok(());
        }
        let back = write(&old.data).err().map(|e| format!(": {e}"));
        let back = back.unwrap_or_default();
        Err(No::Else(format!("flag check after write failed{back}")))
    }

    /// A power cut leaves the whole old or the whole new file.
    fn replace(
        &self,
        folder: &Folder,
        name: &OsStr,
        data: &[u8],
        mode: u32,
        owner: Owner,
    ) -> io::Result<()> {
        let before = |step| match &self.before {
            Some(before) => before(step, name),
            None => Ok(()),
        };
        let new = temporary();
        let put = || -> io::Result<()> {
            before(Step::Write)?;
            let mut file = folder.new_file(&new)?;
            file.write_all(data)?;
            owner.give(&file, mode & 0o777);
            before(Step::Sync)?;
            file.sync_all()?;
            before(Step::Rename)?;
            Ok(rename_over(folder, &new, folder, name)?)
        };
        if let Err(e) = put() {
            let _ = folder.unlink(&new);
            return Err(e);
        }
        let synced = before(Step::SyncFolder).and_then(|()| Ok(fsync(folder)?));
        if let Err(e) = synced {
            // too late to say no: it is in its place, only a power cut now can lose it
            crate::log::line(&format!("{}: in place, but its folder: {e}", shown(name)));
        }
        Ok(())
    }
}

fn open(path: &Path) -> Result<Folder, Errno> {
    let file = File::open(path).map_err(|e| Errno::from_io_error(&e).unwrap_or(Errno::INVAL))?;
    Folder::of(file)
}

fn read(found: &Found) -> Result<Content, No> {
    let bad = |e: String| No::Else(format!("{NAME}: {e}"));
    let file = found.folder.plain(NAME.as_ref());
    let file = file.map_err(|e| bad(e.text))?;
    let about = file.metadata().map_err(|e| bad(e.to_string()))?;
    let mut data = Vec::with_capacity(about.len().min(MOST) as usize + 1);
    let size = file.take(MOST + 1).read_to_end(&mut data);
    if size.map_err(|e| bad(e.to_string()))? as u64 > MOST {
        return Err(bad("too big".into()));
    }
    Ok(Content {
        data,
        mode: about.mode(),
        owner: Owner {
            uid: about.uid(),
            gid: about.gid(),
            setgid: false,
        },
    })
}

/// How many names end in ".vst3".
pub fn plugins(folder: &Path) -> usize {
    let names = fs::read_dir(folder).into_iter().flatten().flatten();
    names
        .map(|e: fs::DirEntry| -> OsString { e.file_name() })
        .filter(|name| name.as_encoded_bytes().ends_with(b".vst3"))
        .count()
}

#[cfg(test)]
#[path = "tests/prefs.rs"]
pub mod tests;
