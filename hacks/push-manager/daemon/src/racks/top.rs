//! A folder that we change. New files lie hidden until they are whole, no link in it is followed, and
//! a file that somebody saved meanwhile stays.

use crate::files::place::{Folder, Kind, Owner, kind, reason, rename_new, rename_over, temporary};
use crate::files::steps::{self, Batch, GROUP, Made, Steps};
use crate::log;
use crate::web::App;
use rustix::fs::{OFlags, RenameFlags, Stat, fstat, fsync, renameat_with};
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
use std::time::{Duration, SystemTime};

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
    number: u64,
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
        Ok(self.look(path, most)?.0)
    }

    /// With the time since the last write.
    pub fn look(&self, path: &str, most: u64) -> Result<(There, Duration), String> {
        match self.folder_of(path, false)? {
            Some(folder) => look(&folder, OsStr::new(parts(path).1), most),
            None => Ok((There::Nothing, Duration::ZERO)),
        }
    }

    /// Writes a new file, 0644, where nobody sees it.
    pub fn hide(&self, path: &str, data: &[u8]) -> Result<New<'_>, String> {
        self.step()?;
        let hidden = temporary();
        let file = self.hidden.new_file(&hidden).map_err(why)?;
        let new = New {
            top: self,
            path: path.into(),
            number: fstat(&file).map_err(why)?.st_ino,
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

    /// All are on the disk after it. Each is synced alone, some at a time: a sync of the whole disk writes
    /// also what others left waiting there, and Live waits for that.
    pub fn settle<'a>(&self, new: impl Iterator<Item = &'a New<'a>>) -> Result<(), String> {
        let new: Vec<_> = new.collect();
        let (steps, on) = (&self.steps, &self.hidden);
        let done = match new[..] {
            [] => return Ok(()),
            [one] => {
                let file = on.open_new(&one.hidden).map_err(why)?;
                steps.settle(&one.batch, on, steps::New::One(&file))
            }
            _ => new.chunks(GROUP).try_for_each(|some| {
                let mut made = Made::default();
                some.iter()
                    .for_each(|one| made.file(&one.hidden, one.number));
                steps.settle(&some[0].batch, on, steps::New::Each(&made))
            }),
        };
        // it waited for all of them, but told only of the first
        done.and_then(|()| new.iter().try_for_each(|one| one.batch.good()))
            .map_err(|e| e.text)?;
        match new.len() {
            1 => Ok(()), // `put` syncs the folder that it goes to
            _ => fsync(on).map_err(why),
        }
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

    /// `ours` gets what is there and the time since its last write, and looks twice: before, and at
    /// what came out. false: it is not there, or not ours.
    pub fn remove(&self, path: &str, ours: impl Ours) -> Result<bool, String> {
        let Some(folder) = self.folder_of(path, false)? else {
            return Ok(false);
        };
        self.step()?;
        let (name, hidden) = (OsStr::new(parts(path).1), temporary());
        if !is_ours(&folder, name, &ours)? {
            return Ok(false);
        }
        // no `step` from here: a cut must not leave the user's file in `hidden`
        match rename_new(&folder, name, &self.hidden, &hidden) {
            Err(Errno::NOENT) => return Ok(false),
            done => done.map_err(why)?,
        }
        let found = is_ours(&self.hidden, &hidden, &ours);
        if found == Ok(true) {
            return self.hidden.unlink(&hidden).map(|()| true).map_err(why);
        }
        match rename_new(&self.hidden, &hidden, &folder, name) {
            // the user saved once more: the newer one stays
            Err(Errno::EXIST) => _ = self.hidden.unlink(&hidden),
            done => done.map_err(why)?,
        }
        found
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
    /// `ours` as in `remove`, for a file that is there already.
    pub fn place(mut self, ours: impl Ours) -> Result<(), String> {
        let top = self.top;
        let path = self.path.clone();
        let folder = top.folder_of(&path, true)?;
        let folder = folder.ok_or("its folder is gone")?;
        let name = OsStr::new(parts(&path).1);
        top.step()?;
        let new = || match rename_new(&top.hidden, &self.hidden, &folder, name) {
            Err(Errno::EXIST) => Err(CHANGED.into()),
            done => done.map_err(why),
        };
        // open until the end, so that no other file gets its number
        let new_one = top.hidden.open_new(&self.hidden).map_err(why)?;
        let done = match look(&folder, name, MOST)? {
            (There::Nothing, _) => new(),
            (There::File(now), age) if ours(&now, age) => match self.swap(&folder, name) {
                Ok(()) => self.look_again(&folder, name, &new_one, &ours),
                Err(Errno::NOENT) => new(),
                // this disk cannot
                Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
                    rename_over(&top.hidden, &self.hidden, &folder, name).map_err(why)
                }
                Err(e) => Err(why(e)),
            },
            _ => Err(CHANGED.into()),
        };
        self.placed |= done.is_ok();
        done
    }

    fn swap(&self, folder: &Folder, name: &OsStr) -> Result<(), Errno> {
        let from = &self.top.hidden;
        renameat_with(from, &self.hidden, folder, name, RenameFlags::EXCHANGE)
    }

    /// After a swap. What came out is the user's: it goes back. No `step` here: a cut must not leave
    /// it in `hidden`.
    fn look_again(
        &mut self,
        folder: &Folder,
        name: &OsStr,
        put: &File,
        ours: impl Ours,
    ) -> Result<(), String> {
        let hidden = &self.top.hidden;
        let found = is_ours(hidden, &self.hidden, ours);
        if found == Ok(true) {
            let _ = hidden.unlink(&self.hidden);
            return Ok(());
        }
        self.placed = true; // `drop` may not remove it
        let number = |s: Result<Stat, _>| s.map(|s| s.st_ino);
        // another one than we have put there comes out: the user saved once more, that one goes back
        let mut put = number(fstat(put));
        loop {
            let next = number(hidden.look(&self.hidden));
            match self.swap(folder, name) {
                Err(Errno::NOENT) => {
                    rename_new(hidden, &self.hidden, folder, name).map_err(why)?;
                    break;
                }
                done => done.map_err(why)?,
            }
            if number(hidden.look(&self.hidden)) == put {
                self.placed = false;
                break;
            }
            put = next;
        }
        found?;
        Err(CHANGED.into())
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

/// See `Top::remove`.
pub trait Ours: Fn(&[u8], Duration) -> bool {}
impl<F: Fn(&[u8], Duration) -> bool> Ours for F {}

fn is_ours(folder: &Folder, name: &OsStr, ours: impl Ours) -> Result<bool, String> {
    let (there, age) = look(folder, name, MOST)?;
    Ok(matches!(there, There::File(now) if ours(&now, age)))
}

fn look(folder: &Folder, name: &OsStr, most: u64) -> Result<(There, Duration), String> {
    let none = |there| Ok((there, Duration::ZERO));
    match folder.look(name).map(|s| kind(&s)) {
        Ok(Kind::File) => {}
        Ok(_) => return none(There::Else),
        Err(Errno::NOENT) => return none(There::Nothing),
        Err(e) => return Err(why(e)),
    }
    let file = folder.plain(name).map_err(|e| e.text)?;
    let own = |e| why(errno(e));
    let mut data = Vec::new();
    (&file).take(most + 1).read_to_end(&mut data).map_err(own)?;
    let time = file.metadata().and_then(|m| m.modified()).map_err(own)?;
    let age = SystemTime::now().duration_since(time).unwrap_or_default();
    Ok(match data.len() as u64 > most {
        true => (There::Else, age),
        false => (There::File(data), age),
    })
}

fn errno(e: io::Error) -> Errno {
    Errno::from_io_error(&e).unwrap_or(Errno::INVAL)
}

#[cfg(test)]
mod tests;
