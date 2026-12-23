//! writing in small steps. Live records to the same disk: when much waits there, its writes wait too.

use super::place::{Folder, failed, fault, reason};
use crate::web::Refused;
use axum::http::StatusCode;
use rustix::fs::{fdatasync, fstat, fstatvfs, fsync, syncfs};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::Mutex;

/// Written and not on the disk yet, at most, by all that we do.
const WAITS: u64 = 16 << 20;
/// A small file or a folder counts as that much.
const BLOCK: u64 = 4096;
/// Stays free on the disk of /data, for Live.
const RESERVE: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sync {
    /// Data of this file.
    Data,
    /// This file, with all that belongs to it.
    File,
    /// Whole disk that it is on.
    Disk,
}

type SyncFn = Box<dyn Fn(BorrowedFd, Sync) -> Result<(), Errno> + Send + std::marker::Sync>;

pub struct Steps {
    ours: u64, // number of the disk with the reserve
    reserve: u64,
    waits: Mutex<Vec<Waits>>,
    sync: SyncFn,
}

/// Of one disk.
struct Waits {
    disk: u64,
    bytes: u64,
    /// All of it is in this file. None: in more than one.
    only: Option<u64>,
}

fn really(on: BorrowedFd, what: Sync) -> Result<(), Errno> {
    match what {
        Sync::Data => fdatasync(on),
        Sync::File => fsync(on),
        Sync::Disk => syncfs(on),
    }
}

fn errno(e: &io::Error) -> Errno {
    Errno::from_io_error(e).unwrap_or(Errno::IO)
}

impl Steps {
    /// `ours`: on the disk that Live records to.
    pub fn new(ours: impl AsFd) -> Steps {
        Steps {
            ours: fstat(ours).map_or(0, |s| s.st_dev),
            reserve: RESERVE,
            waits: Mutex::default(),
            sync: Box::new(really),
        }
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
    pub fn write(&self, name: &OsStr, mut to: &File, mut piece: &[u8]) -> Result<(), Refused> {
        while !piece.is_empty() {
            self.step(name, to, |left| {
                let (now, later) = piece.split_at(piece.len().min(left as usize));
                to.write_all(now)?;
                piece = later;
                Ok(now.len() as u64)
            })?;
        }
        Ok(())
    }

    /// Copies up to `most` bytes, in the kernel if it can. Less: that was the end.
    pub fn copy(&self, name: &OsStr, from: &File, to: &File, most: u64) -> Result<u64, Refused> {
        let mut done = 0;
        while done < most {
            let mut end = false;
            done += self.step(name, to, |left| {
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
        self.step(name, on, |_| Ok(BLOCK)).map(drop)
    }

    /// `write` gets how much may come now. All in one lock, so that nobody writes beside it.
    fn step(
        &self,
        name: &OsStr,
        to: impl AsFd,
        write: impl FnOnce(u64) -> io::Result<u64>,
    ) -> Result<u64, Refused> {
        let own = |e| fault(name, e);
        let file = fstat(&to).map_err(own)?;
        let mut all = self.waits.lock().unwrap();
        let at = all.iter().position(|w| w.disk == file.st_dev);
        let at = at.unwrap_or_else(|| {
            all.push(Waits {
                disk: file.st_dev,
                bytes: 0,
                only: Some(file.st_ino),
            });
            all.len() - 1
        });
        let waits = &mut all[at];
        if waits.only != Some(file.st_ino) {
            waits.only = None;
        }
        // an error: we do not know how much came. The next step syncs sooner
        let n = write(WAITS - waits.bytes).inspect_err(|_| waits.bytes = WAITS - 1);
        waits.bytes += *n.as_ref().unwrap_or(&0);
        let n = n.map_err(|e| match errno(&e) {
            // better with numbers
            Errno::NOSPC => self.room(&to, WAITS).err().unwrap_or(own(Errno::NOSPC)),
            e => own(e),
        })?;
        if waits.bytes >= WAITS {
            let what = waits.only.map_or(Sync::Disk, |_| Sync::Data);
            all.remove(at);
            (self.sync)(to.as_fd(), what).map_err(own)?;
            drop(all);
            self.room(&to, 0)?;
        }
        Ok(n)
    }

    /// All files are on the disk after it: before they take the place of others. One file, or None:
    /// many, all on the disk of `on`. Never one sync for each.
    pub fn settle(&self, on: &Folder, only: Option<&File>) -> Result<(), Refused> {
        let own = |e| fault(OsStr::new("disk"), e);
        if let Some(file) = only {
            return (self.sync)(file.as_fd(), Sync::File).map_err(own);
        }
        let mut all = self.waits.lock().unwrap();
        let disk = on.stat().map_err(own)?.st_dev;
        all.retain(|w| w.disk != disk);
        (self.sync)(on.as_fd(), Sync::Disk).map_err(own)
    }
}

#[cfg(test)]
pub mod tests;
