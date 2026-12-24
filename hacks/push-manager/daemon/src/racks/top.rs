//! A folder that we change. New files lie hidden until they are whole, no link in it is followed, and
//! a file that somebody saved meanwhile stays.

use crate::files::place::{Folder, Kind, Owner, kind, reason, rename_new, rename_over, temporary};
use crate::files::steps::{Batch, Steps};
use crate::log;
use crate::web::App;
use rustix::fs::{OFlags, fsync};
use rustix::io::Errno;
use rustix::process::{getegid, geteuid};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::{DirBuilder, File};
use std::io::{self, Read};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::sync::Arc;

/// Bigger is no rack, list or parameter file of ours.
pub const MOST: u64 = 1 << 20;

const ENDS: &str = "Push Manager is ending.";
const CHANGED: &str = "somebody saved it just now, so it stays";

pub type Hash = [u8; 32];

pub fn hash(data: &[u8]) -> Hash {
    Sha256::digest(data).into()
}

/// Asked before each step. false: Go has ended, and the next owner can be there already.
pub type May = Arc<dyn Fn() -> bool + Send + Sync>;

/// Paths in it are texts with "/" between the names.
pub struct Top {
    folder: Folder,
    /// Where new files lie: files-tmp, or the folder itself on another disk.
    hidden: Folder,
    /// Of all that is new in it.
    owner: Owner,
    steps: Arc<Steps>,
    may: May,
}

/// What is at a path.
pub enum There {
    Nothing,
    File(Vec<u8>),
    /// A folder, a link, a pipe, or a file that is too big to be ours.
    Else,
}

/// A whole file without its place. Gone when dropped before it has one.
pub struct New<'a> {
    top: &'a Top,
    pub path: String,
    hidden: OsString,
    batch: Batch,
    placed: bool,
}

fn why(e: Errno) -> String {
    reason(e)
}

fn not_plain(name: &str) -> String {
    format!("{name} is not a plain folder")
}

fn parts(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn names(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|name| !name.is_empty())
}

impl Top {
    /// A folder of ours, made if it is not there.
    pub fn ours(app: &App, may: &May, path: &Path) -> Result<Top, String> {
        let made = DirBuilder::new().recursive(true).mode(0o755).create(path);
        made.map_err(|e| e.to_string())?;
        let owner = Owner {
            uid: geteuid().as_raw(),
            gid: getegid().as_raw(),
            setgid: false,
        };
        Top::at(app, may, path, Some(owner))
    }

    /// Fixed folders only: links in `path` are followed. No `owner`: that of the folder.
    pub fn at(app: &App, may: &May, path: &Path, owner: Option<Owner>) -> Result<Top, String> {
        let open = || {
            let mut options = File::options();
            options.read(true);
            options.custom_flags(OFlags::DIRECTORY.bits() as i32);
            let folder = Folder::of(options.open(path).map_err(errno)?)?;
            let owner = owner.map_or_else(|| folder.owner(), Ok)?;
            Ok((folder, owner))
        };
        let (folder, owner) = open().map_err(why)?;
        Top::new(app.steps(), may, folder, owner, app.tmp()).map_err(why)
    }

    fn new(
        steps: Arc<Steps>,
        may: &May,
        folder: Folder,
        owner: Owner,
        tmp: impl AsFd,
    ) -> Result<Top, Errno> {
        let tmp = Folder::of(tmp)?;
        let same = tmp.mount()? == folder.mount()?;
        Ok(Top {
            hidden: if same { tmp } else { folder.again()? },
            folder,
            owner,
            steps,
            may: may.clone(),
        })
    }

    /// A folder in it. New things there get the owner of the folder that it is in. `make`: also when
    /// it is not there.
    pub fn below(&self, path: &str, make: bool) -> Result<Option<Top>, String> {
        let mut at = self.folder.again().map_err(why)?;
        let mut owner = self.owner;
        for name in names(path) {
            owner = at.owner().map_err(why)?;
            match self.enter(&at, name, make.then_some(owner))? {
                Some(next) => at = next,
                None => return Ok(None),
            }
        }
        let top = Top::new(self.steps.clone(), &self.may, at, owner, &self.hidden);
        top.map(Some).map_err(why)
    }

    /// `new`: owner of the folder if it must be made.
    fn enter(&self, at: &Folder, name: &str, new: Option<Owner>) -> Result<Option<Folder>, String> {
        let os = OsStr::new(name);
        match (at.open(os), new) {
            (Ok(folder), _) => Ok(Some(folder)),
            (Err(Errno::NOENT), None) => Ok(None),
            (Err(Errno::NOENT), Some(owner)) => {
                self.step()?;
                match at.make_folder(os, 0o755, owner, &self.hidden) {
                    Err(Errno::EXIST) => at.open(os), // somebody was faster
                    made => made,
                }
                .map(Some)
                .map_err(why)
            }
            (Err(Errno::NOTDIR | Errno::LOOP), _) => Err(not_plain(name)),
            (Err(e), _) => Err(why(e)),
        }
    }

    /// The folder of a path. None: not there.
    fn folder_of(&self, path: &str, make: bool) -> Result<Option<Folder>, String> {
        let mut at = self.folder.again().map_err(why)?;
        for name in names(parts(path).0) {
            match self.enter(&at, name, make.then_some(self.owner))? {
                Some(next) => at = next,
                None => return Ok(None),
            }
        }
        Ok(Some(at))
    }

    fn step(&self) -> Result<(), String> {
        (self.may)().then_some(()).ok_or_else(|| ENDS.into())
    }

    fn kind(&self, path: &str) -> Result<Option<(Folder, Kind)>, String> {
        let Some(folder) = self.folder_of(path, false)? else {
            return Ok(None);
        };
        match folder.look(OsStr::new(parts(path).1)) {
            Ok(s) => Ok(Some((folder, kind(&s)))),
            Err(Errno::NOENT) => Ok(None),
            Err(e) => Err(why(e)),
        }
    }

    pub fn is_there(&self, path: &str) -> Result<bool, String> {
        Ok(self.kind(path)?.is_some())
    }

    /// Err: a disk that cannot say, or a folder on the way that is none.
    pub fn read(&self, path: &str, most: u64) -> Result<There, String> {
        let folder = match self.kind(path)? {
            None => return Ok(There::Nothing),
            Some((folder, Kind::File)) => folder,
            Some(_) => return Ok(There::Else),
        };
        let file = folder.plain(OsStr::new(parts(path).1));
        let mut data = Vec::new();
        file.map_err(|e| e.text)?
            .take(most + 1)
            .read_to_end(&mut data)
            .map_err(|e| why(errno(e)))?;
        Ok(match data.len() as u64 > most {
            true => There::Else,
            false => There::File(data),
        })
    }

    /// Writes a new file, 0644, where nobody sees it.
    pub fn hide(&self, path: &str, data: &[u8]) -> Result<New<'_>, String> {
        self.step()?;
        let hidden = temporary();
        let file = self.hidden.new_file(&hidden).map_err(why)?;
        let new = New {
            top: self,
            path: path.into(),
            hidden,
            batch: self.steps.batch(),
            placed: false,
        };
        let disk = OsStr::new("disk");
        let written = self.steps.write(&new.batch, disk, &file, data);
        written.map_err(|e| e.text)?;
        self.owner.give(&file, 0o644);
        let whole = self.steps.whole(&new.batch, disk, &file);
        whole.map_err(|e| e.text)?;
        Ok(new)
    }

    /// All are on the disk after it, with one sync.
    pub fn settle<'a>(&self, new: impl Iterator<Item = &'a New<'a>>) -> Result<(), String> {
        let new: Vec<_> = new.collect();
        let Some(first) = new.first() else {
            return Ok(());
        };
        let only = match new.len() {
            1 => Some(self.hidden.open_new(&first.hidden).map_err(why)?),
            _ => None,
        };
        let done = self
            .steps
            .settle(&first.batch, &self.hidden, only.as_ref())
            // it waited for all of them, but told only of the first
            .and_then(|()| new.iter().try_for_each(|one| one.batch.good()));
        done.map_err(|e| e.text)
    }

    /// Replaces a file of ours in one step: old or new, also after a power cut.
    pub fn put(&self, name: &str, data: &[u8]) -> Result<(), String> {
        let mut new = self.hide(name, data)?;
        self.settle([&new].into_iter())?;
        self.step()?;
        let os = OsStr::new(name);
        rename_over(&self.hidden, &new.hidden, &self.folder, os).map_err(why)?;
        new.placed = true;
        let Err(e) = fsync(&self.folder).map_err(why) else {
            return Ok(());
        };
        // too late to say no: only a power cut now can lose it
        match self.read(name, data.len() as u64)? {
            There::File(now) if now == data => {}
            _ => return Err(e),
        }
        log::line(&format!("{name}: in place, but its folder: {e}"));
        Ok(())
    }

    /// `ours` looks at it right before. false: it is not there, or not ours.
    pub fn remove(&self, path: &str, ours: impl Fn(&[u8]) -> bool) -> Result<bool, String> {
        let Some(folder) = self.folder_of(path, false)? else {
            return Ok(false);
        };
        self.step()?; // before the look: nothing slow after it
        match self.read(path, MOST)? {
            There::File(now) if ours(&now) => {}
            _ => return Ok(false),
        }
        let gone = folder.unlink(OsStr::new(parts(path).1));
        gone.map(|()| true).map_err(why)
    }

    /// The same for a file of ours with this name.
    pub fn remove_ours(&self, name: &str) -> Result<(), String> {
        self.step()?;
        match self.folder.unlink(OsStr::new(name)) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(e) => Err(why(e)),
        }
    }

    /// true: it is gone. A folder with something in it stays.
    pub fn remove_folder(&self, path: &str) -> Result<bool, String> {
        let folder = match self.kind(path)? {
            None => return Ok(true),
            Some((folder, Kind::Folder)) => folder,
            Some(_) => return Err(not_plain(parts(path).1)),
        };
        self.step()?;
        Ok(folder.unlink_folder(OsStr::new(parts(path).1)).is_ok())
    }

    /// Removes those that are empty from the disk and from the list, deepest first.
    pub fn prune(&self, folders: &mut BTreeSet<String>, mut trouble: impl FnMut(String)) {
        // what is in a folder comes after it
        for folder in folders.clone().iter().rev() {
            match self.remove_folder(folder) {
                Ok(true) => _ = folders.remove(folder),
                Ok(false) => {}
                Err(e) => trouble(format!("{folder}: {e}")),
            }
        }
    }

    /// Folders that a new file here needs and that are not there.
    pub fn missing(&self, path: &str) -> Vec<String> {
        let folder = parts(path).0;
        let ends = folder.match_indices('/').map(|(n, _)| n);
        let all = ends.chain([folder.len()]).map(|n| &folder[..n]);
        let missing = |f: &&str| !f.is_empty() && self.is_there(f) == Ok(false);
        all.filter(missing).map(String::from).collect()
    }
}

impl New<'_> {
    /// `ours` looks right before at a file that is there already.
    pub fn place(mut self, ours: impl Fn(&[u8]) -> bool) -> Result<(), String> {
        let top = self.top;
        let folder = top.folder_of(&self.path, true)?;
        let folder = folder.ok_or("its folder is gone")?;
        let name = OsStr::new(parts(&self.path).1);
        top.step()?; // before the look: nothing slow after it
        let old = match top.read(&self.path, MOST)? {
            There::Nothing => false,
            There::File(now) if ours(&now) => true,
            _ => return Err(CHANGED.into()),
        };
        let rename = if old { rename_over } else { rename_new };
        rename(&top.hidden, &self.hidden, &folder, name).map_err(|e| match e {
            Errno::EXIST => CHANGED.into(),
            e => why(e),
        })?;
        self.placed = true;
        Ok(())
    }
}

impl Drop for New<'_> {
    fn drop(&mut self) {
        if !self.placed && (self.top.may)() {
            let _ = self.top.hidden.unlink(&self.hidden);
            self.batch.forget();
        }
    }
}

fn errno(e: io::Error) -> Errno {
    Errno::from_io_error(&e).unwrap_or(Errno::INVAL)
}
