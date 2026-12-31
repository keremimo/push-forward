//! writing in small steps. Live records to the same disk: when much waits there, its writes wait too.
//!
//! on the disk of /data the journal waits for all our data that is on its way when it closes (ordered
//! mode), and the next write of Live waits for the journal, which has only 4 MB on the Push. each sync
//! closes it. so no sync between the steps there, and nothing of ours on its way when one begins.
//! `way` does that. only our own new files and folders are synced: a sync of the whole disk writes what
//! others left waiting too. a group of them with one sync, see `each`: many fill the journal, and Live
//! waits until it is empty again. drives have no Live: there a sync after each 16 MB.

mod range;
mod way;

use super::place::{Folder, failed, fault, reason};
use crate::web::Refused;
use axum::http::StatusCode;
use rustix::fs::{FileType, Timespec, Timestamps, UTIME_OMIT};
use rustix::fs::{fdatasync, fstat, fstatvfs, fsync, futimens, major, minor, syncfs};
use rustix::io::Errno;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
pub use way::Batch;
use way::Way;

/// Written and not on the disk yet, at most, on each disk by all that we do. A look at the free space
/// comes after so much too.
const WAITS: u64 = 16 << 20;
/// A small file or a folder counts as that much.
const BLOCK: u64 = 4096;
/// Stays free on the disk of /data, for Live.
pub const RESERVE: u64 = 1 << 30;
/// So many new things are synced in one go on the disk of /data, then others have their turn.
pub const GROUP: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sync {
    /// Data of this file.
    Data,
    /// This file, with all that belongs to it.
    File,
    /// Whole disk that it is on.
    Disk,
    /// From, length: begins to write that, no promise. Only on the disk of /data.
    Start(u64, u64),
    /// Until that is written, no promise.
    Wait(u64, u64),
}

/// Files and folders that a request has made on its shelf and that wait for their sync: path from there,
/// and number.
#[derive(Default)]
pub struct Made {
    files: Vec<(PathBuf, u64)>,
    folders: Vec<(PathBuf, u64)>,
}

impl Made {
    /// It is whole.
    pub fn file(&mut self, path: impl Into<PathBuf>, number: u64) {
        self.files.push((path.into(), number));
    }

    /// Nothing comes into it any more, and all that is in it was told before.
    pub fn folder(&mut self, path: impl Into<PathBuf>, number: u64) {
        self.folders.push((path.into(), number));
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.folders.is_empty()
    }

    /// Time to sync them.
    pub fn is_group(&self) -> bool {
        self.files.len() + self.folders.len() >= GROUP
    }

    #[cfg(test)]
    pub fn numbers(&self) -> Vec<u64> {
        let all = self.files.iter().chain(&self.folders);
        all.map(|(_, number)| *number).collect()
    }
}

/// For `settle`.
pub enum New<'a> {
    One(&'a File),
    Each(&'a Made),
    /// We do not know them.
    All,
}

type SyncFn = Arc<dyn Fn(BorrowedFd, Sync) -> Result<(), Errno> + Send + std::marker::Sync>;

pub struct Steps {
    ours: u64, // number of the disk with the reserve
    reserve: u64,
    /// That disk is ext4 with a journal, so one sync is enough for a group.
    journal: bool,
    /// For the disk of /data.
    way: Arc<Way>,
    /// One lock for each drive: one that hangs must not stop the others.
    waits: Mutex<HashMap<u64, Arc<Mutex<Waits>>>>,
    sync: SyncFn,
}

/// Of one disk.
#[derive(Default)]
struct Waits {
    bytes: u64,
    /// All of it is in this file. None: in more than one.
    only: Option<u64>,
}

fn really(on: BorrowedFd, what: Sync) -> Result<(), Errno> {
    match what {
        Sync::Data => fdatasync(on),
        Sync::File => fsync(on),
        Sync::Disk => syncfs(on),
        Sync::Start(from, len) => range::start(on, from, len),
        Sync::Wait(from, len) => range::wait(on, from, len),
    }
}

/// Not known: false.
fn has_journal(disk: u64) -> bool {
    let device = format!("/sys/dev/block/{}:{}", major(disk), minor(disk));
    let device = fs::canonicalize(device).unwrap_or_default();
    let known = Path::new("/sys/fs/ext4").join(device.file_name().unwrap_or_default());
    // the number of a thread, or "<none>"
    let thread = fs::read_to_string(known.join("journal_task")).unwrap_or_default();
    thread.trim().parse::<u32>().is_ok()
}

fn lock(waits: &Mutex<Waits>) -> MutexGuard<'_, Waits> {
    waits.lock().unwrap_or_else(|panicked| {
        waits.clear_poison();
        let mut waits = panicked.into_inner();
        waits.bytes = WAITS - 1; // we do not know how much came. The next step syncs sooner
        waits.only = None;
        waits
    })
}

fn errno(e: &io::Error) -> Errno {
    Errno::from_io_error(e).unwrap_or(Errno::IO)
}

impl Steps {
    /// `ours`: on the disk that Live records to.
    pub fn new(ours: impl AsFd) -> Steps {
        let ours = fstat(ours).map_or(0, |s| s.st_dev);
        Steps::with(ours, RESERVE, Arc::new(really))
    }

    fn with(ours: u64, reserve: u64, sync: SyncFn) -> Steps {
        Steps {
            ours,
            reserve,
            journal: has_journal(ours),
            way: Arc::new(Way::new(sync.clone())),
            waits: Mutex::default(),
            sync,
        }
    }

    /// For a new request.
    pub fn batch(&self) -> Batch {
        Batch::new(&self.way)
    }

    fn waits(&self, disk: u64) -> Arc<Mutex<Waits>> {
        let mut all = super::lock(&self.waits);
        // nobody has it and nothing waits there: a drive that went, maybe
        all.retain(|_, w| Arc::strong_count(w) > 1 || lock(w).bytes > 0);
        all.entry(disk).or_default().clone()
    }

    /// `more` bytes fit on this disk, and the reserve stays.
    pub fn room(&self, on: impl AsFd, more: u64) -> Result<(), Refused> {
        let own = |e| failed(format!("cannot see how much space there is: {}", reason(e)));
        let disk = fstatvfs(&on).map_err(own)?;
        let is_ours = fstat(&on).map_err(own)?.st_dev == self.ours;
        // on a drive only its own limit counts, and root may use all of it
        let (reserve, free) = match is_ours {
            true => (self.reserve, disk.f_bavail),
            false => (0, disk.f_bfree),
        };
        let free = free.saturating_mul(disk.f_frsize);
        let need = reserve.saturating_add(more);
        if free < need {
            let (need, free) = (need.div_ceil(1 << 20), free >> 20);
            let text = format!("Not enough space: {need} MB must be free, {free} MB are.");
            return Err(Refused::new(StatusCode::INSUFFICIENT_STORAGE, text));
        }
        Ok(())
    }

    /// `name` is for the error text.
    pub fn write(
        &self,
        batch: &Batch,
        name: &OsStr,
        mut to: &File,
        mut piece: &[u8],
    ) -> Result<(), Refused> {
        while !piece.is_empty() {
            self.step(batch, name, to, |left| {
                let (now, later) = piece.split_at(piece.len().min(left as usize));
                to.write_all(now)?;
                piece = later;
                Ok(now.len() as u64)
            })?;
        }
        Ok(())
    }

    /// Copies up to `most` bytes, in the kernel if it can. Less: that was the end.
    pub fn copy(
        &self,
        batch: &Batch,
        name: &OsStr,
        from: &File,
        to: &File,
        most: u64,
    ) -> Result<u64, Refused> {
        let mut done = 0;
        while done < most {
            let mut end = false;
            done += self.step(batch, name, to, |left| {
                let part = left.min(most - done);
                let (mut from, mut to) = (from.take(part), to);
                let n = io::copy(&mut from, &mut to)?;
                end = n < part;
                Ok(n)
            })?;
            if end {
                break;
            }
        }
        Ok(done)
    }

    /// A new file or folder: many small ones are much too.
    pub fn one_more(&self, name: &OsStr, on: impl AsFd) -> Result<(), Refused> {
        let disk = fstat(&on).map_err(|e| fault(name, e))?.st_dev;
        if !self.is_ours(disk) {
            return self.step_on_drive(name, on, |_| Ok(BLOCK)).map(drop);
        }
        match self.way.one_more(BLOCK) {
            true => self.room(on, 0),
            false => Ok(()),
        }
    }

    /// All of this file is written: the disk begins with the rest of it.
    pub fn whole(&self, batch: &Batch, name: &OsStr, file: &File) -> Result<(), Refused> {
        let own = |e| fault(name, e);
        match self.is_ours(fstat(file).map_err(own)?.st_dev) {
            true => self.way.whole(batch, file).map_err(own),
            false => Ok(()),
        }
    }

    /// `write` gets how much may come now, and appends it to the file.
    fn step(
        &self,
        batch: &Batch,
        name: &OsStr,
        to: impl AsFd,
        write: impl FnOnce(u64) -> io::Result<u64>,
    ) -> Result<u64, Refused> {
        if !self.is_ours(fstat(&to).map_err(|e| fault(name, e))?.st_dev) {
            return self.step_on_drive(name, to, write);
        }
        let (n, look) = self.way.step(batch, name, &to, write)?;
        let n = n.map_err(|e| self.not_written(name, &to, errno(&e)))?;
        if look {
            self.room(&to, 0)?;
        }
        Ok(n)
    }

    fn not_written(&self, name: &OsStr, to: impl AsFd, e: Errno) -> Refused {
        let numbers = match e {
            Errno::NOSPC => self.room(to, WAITS).err(), // better with numbers
            _ => None,
        };
        numbers.unwrap_or_else(|| fault(name, e))
    }

    /// `write` gets how much may come now. In one lock, so that nobody of us
    /// writes to this disk beside it.
    fn step_on_drive(
        &self,
        name: &OsStr,
        to: impl AsFd,
        write: impl FnOnce(u64) -> io::Result<u64>,
    ) -> Result<u64, Refused> {
        let own = |e| fault(name, e);
        let file = fstat(&to).map_err(own)?;
        let waits = self.waits(file.st_dev);
        let mut waits = lock(&waits);
        if waits.bytes == 0 {
            waits.only = Some(file.st_ino);
        } else if waits.only != Some(file.st_ino) {
            waits.only = None;
        }
        // an error: we do not know how much came. The next step syncs sooner
        let n = write(WAITS - waits.bytes).inspect_err(|_| waits.bytes = WAITS - 1);
        waits.bytes += *n.as_ref().unwrap_or(&0);
        let n = n.map_err(|e| self.not_written(name, &to, errno(&e)))?;
        if waits.bytes >= WAITS {
            let what = waits.only.map_or(Sync::Disk, |_| Sync::Data);
            waits.bytes = 0;
            (self.sync)(to.as_fd(), what).map_err(own)?;
            drop(waits);
            self.room(&to, 0)?;
        }
        Ok(n)
    }

    /// All that is `new` is on the disk after it: before it takes the place of others. `on`: the shelf.
    ///
    /// On the disk of /data a sync of the whole disk writes also what others left waiting there, and
    /// Live waits for that. So only what is new. Many: in more than one call, see `GROUP`,
    /// nobody else can write there meanwhile. On a drive: never one sync for each.
    pub fn settle(&self, batch: &Batch, on: &Folder, new: New) -> Result<(), Refused> {
        let own = |e| fault(OsStr::new("disk"), e);
        let disk = on.stat().map_err(own)?.st_dev;
        if self.is_ours(disk) {
            return self.way.settle(batch, || {
                match new {
                    New::One(file) => (self.sync)(file.as_fd(), Sync::File),
                    New::Each(made) => self.each(on, disk, made),
                    New::All => (self.sync)(on.as_fd(), Sync::Disk),
                }
                .map_err(own)
            });
        }
        if let New::One(file) = new {
            return (self.sync)(file.as_fd(), Sync::File).map_err(own);
        }
        let waits = self.waits(disk);
        let mut waits = lock(&waits);
        waits.bytes = 0;
        (self.sync)(on.as_fd(), Sync::Disk).map_err(own)
    }

    /// Folders after what is in them.
    ///
    /// ext4: one sync for all. The journal has the changes of all files in their order: names, sizes and
    /// places. So first the data of each is written, which also gives it its place. Then the last one
    /// changes once more: its sync takes with it all that came before, and empties the memory of the
    /// disk, with the data. 64 syncs would be up to 64 parts of the journal, each with a flush of its own.
    /// Any other disk promises nothing like that: a sync for each.
    fn each(&self, on: &Folder, disk: u64, made: &Made) -> Result<(), Errno> {
        let mut last = None;
        for (path, number) in made.files.iter().rev().chain(&made.folders) {
            // opened one at a time. An error from before is in `Batch`
            let Ok(one) = on.open_made(path, disk, *number) else {
                return (self.sync)(on.as_fd(), Sync::Disk); // somebody has moved it
            };
            if !self.journal {
                (self.sync)(one.as_fd(), Sync::File)?;
                continue;
            }
            let s = fstat(&one)?;
            if FileType::from_raw_mode(s.st_mode).is_file() {
                (self.sync)(one.as_fd(), Sync::Wait(0, s.st_size as u64))?;
            }
            last = Some((one, s));
        }
        let Some((last, s)) = last else {
            return Ok(());
        };
        // the time that it has: a change too, and it takes no bit of the mode away
        let time = |tv_sec, tv_nsec| Timespec { tv_sec, tv_nsec };
        let same = Timestamps {
            last_access: time(0, UTIME_OMIT),
            last_modification: time(s.st_mtime as _, s.st_mtime_nsec as _),
        };
        if futimens(&last, &same).is_err() {
            return (self.sync)(on.as_fd(), Sync::Disk);
        }
        (self.sync)(last.as_fd(), Sync::File)
    }

    /// The disk of /data.
    pub fn is_ours(&self, disk: u64) -> bool {
        disk == self.ours
    }

    /// Number of its disk, if it is a drive that can be pulled out. The disk of /data is none: it is
    /// ext4, after a power cut a name has the old or the new file.
    pub fn drive(&self, on: &Folder) -> Option<u64> {
        let disk = on.stat().map_or(0, |s| s.st_dev);
        (disk != self.ours).then_some(disk)
    }

    /// After a rename over an old file. FAT: the name still points to the old data, which is free now.
    /// Only a sync of the moved file writes the new start. Not later: the sync of the next one would
    /// tell the disk that the old data is free, and both files are lost.
    pub fn moved(&self, to: &Folder, file: &File) -> Result<(), Refused> {
        self.drive(to)
            .map_or(Ok(()), |_| self.saved(file, Sync::File))
    }

    /// Ends a request, also one that failed: what it changed on a drive is there before the answer.
    /// `on`: opened before the first change.
    pub fn land(&self, on: &Folder) -> Result<(), Refused> {
        let Some(disk) = self.drive(on) else {
            return Ok(());
        };
        let waits = self.waits(disk);
        let mut waits = lock(&waits);
        waits.bytes = 0;
        self.saved(on, Sync::Disk)?;
        self.saved(on, Sync::File) // syncfs leaves it in the drive's own memory (FAT)
    }

    fn saved(&self, on: impl AsFd, what: Sync) -> Result<(), Refused> {
        (self.sync)(on.as_fd(), what).map_err(|e| {
            failed(format!("The drive reported an error while saving. The change may be lost or not complete: {}", reason(e)))
        })
    }
}

#[cfg(test)]
pub mod tests;
