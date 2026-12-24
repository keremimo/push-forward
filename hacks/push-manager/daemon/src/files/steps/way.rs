//! what is on its way to the disk of /data. see `Steps` for the reason.
//!
//! a file goes out in parts of `PART`; a small one at once when it is whole. all requests together
//! have at most `WAITS` there. nobody waits for the last parts of a request that needs no sync: they
//! stay here, and the next one that needs room waits for them, or `rest`.

use super::super::place::{fault, reason, shown};
use super::{Sync, SyncFn, WAITS};
use crate::log;
use crate::web::Refused;
use rustix::fs::fstat;
use rustix::io::Errno;
use rustix::process::{Resource, getrlimit};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Written out at once. The part before must be on the disk before more comes.
pub const PART: u64 = 4 << 20;
/// Files that we keep open to wait for them. Measured on the Push with so many; and a program may open
/// 1024 there, so 3 of 4 are left for the requests.
const OPEN: usize = 256;
/// After this the disk has it, and `rest` waits for nothing.
const REST: Duration = Duration::from_secs(1);

/// What one request writes. The kernel tells an error of writing back once for each opened file, and
/// we hear it when we wait for a part: maybe in the turn of another request. A later fsync of that file
/// says ok. So it is kept here.
#[derive(Clone)]
pub struct Batch {
    error: Arc<Mutex<Option<Errno>>>,
    way: Arc<Way>,
}

impl Batch {
    pub fn new(way: &Arc<Way>) -> Batch {
        Batch {
            error: Arc::default(),
            way: way.clone(),
        }
    }

    /// Err: some of it did not get to the disk, as far as we know by now.
    pub fn good(&self) -> Result<(), Refused> {
        let error = *lock(&self.error);
        error.map_or(Ok(()), |e| Err(fault(OsStr::new("disk"), e)))
    }

    /// Its files that have been removed: closed, so that their space is free. Nobody waits for them.
    pub fn forget(&self) {
        let gone = |p: &Part| {
            Arc::ptr_eq(&p.error, &self.error) && fstat(&p.file).is_ok_and(|s| s.st_nlink == 0)
        };
        let mut now = lock(&self.way.now);
        now.grows.retain(|p| !gone(p));
        now.out.retain(|p| !gone(p));
    }
}

/// Bytes of one file.
#[derive(Clone)]
struct Part {
    file: Arc<OwnedFd>,
    number: u64,
    from: u64,
    to: u64,
    error: Arc<Mutex<Option<Errno>>>,
    /// Since then on its way.
    began: Instant,
}

impl Part {
    fn len(&self) -> u64 {
        self.to.saturating_sub(self.from)
    }

    fn failed(&self, e: Errno) {
        lock(&self.error).get_or_insert(e);
        // the request can have its answer already: then only the log has it
        let path = std::os::fd::AsRawFd::as_raw_fd(&*self.file);
        let path = std::fs::read_link(format!("/proc/self/fd/{path}")).unwrap_or_default();
        let path = shown(path.as_os_str());
        log::line(&format!(
            "the disk did not take all of {path}: {}",
            reason(e)
        ));
    }
}

#[derive(Default)]
struct Now {
    /// Files that are not whole: what is written and not started yet, less than a part.
    grows: Vec<Part>,
    /// Started, the oldest first.
    out: VecDeque<Part>,
    /// Written since somebody looked at the free space.
    unseen: u64,
    /// `rest` runs.
    rests: bool,
}

pub struct Way {
    /// Held while we wait for this disk: nobody of us writes there beside it.
    now: Mutex<Now>,
    sync: SyncFn,
    open: usize,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    // after a panic too: `add` looks at the file itself
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Way {
    pub fn new(sync: SyncFn) -> Way {
        let may = getrlimit(Resource::Nofile).current.unwrap_or(u64::MAX) / 4;
        Way {
            now: Mutex::default(),
            sync,
            open: OPEN.min(may as usize),
        }
    }

    /// `write` appends to the file, and gets how much may come now. True: time to look at the space.
    pub fn step(
        &self,
        batch: &Batch,
        name: &OsStr,
        to: impl AsFd,
        write: impl FnOnce(u64) -> io::Result<u64>,
    ) -> Result<(io::Result<u64>, bool), Refused> {
        let own = |e| fault(name, e);
        batch.good()?;
        let mut now = lock(&self.now);
        let i = now.grows(batch, &to).map_err(own)?;
        if now.grows[i].len() >= PART {
            self.start(&mut now, i); // after a panic
        }
        let room = loop {
            let room = PART - now.grows[i].len();
            let full = now.bytes() + room > WAITS || now.out.len() + now.grows.len() > self.open;
            if !full {
                break room;
            }
            if let Some(oldest) = now.out.pop_front() {
                self.wait(oldest);
            } else if now.bytes() > 0 {
                self.start_all(&mut now);
            } else {
                break room; // so many files that are not whole: we need them all
            }
        };
        let n = write(room);
        let size = fstat(&to).map_err(own)?.st_size as u64;
        let written = size.saturating_sub(now.grows[i].to);
        now.grows[i].to = size;
        if now.grows[i].len() >= PART {
            self.start(&mut now, i);
            let (number, newest) = (now.grows[i].number, now.out.len() - 1);
            let mut at = 0;
            self.wait_for(&mut now, |p| {
                at += 1;
                p.number == number && at <= newest
            });
        }
        let look = now.unseen(written);
        drop(now);
        batch.good()?;
        Ok((n, look))
    }

    /// Something without data. True: time to look at the space.
    pub fn one_more(&self, bytes: u64) -> bool {
        lock(&self.now).unseen(bytes)
    }

    /// Nothing comes after it: the rest starts now.
    pub fn whole(self: &Arc<Self>, batch: &Batch, to: impl AsFd) -> Result<(), Errno> {
        let mut now = lock(&self.now);
        let i = now.grows(batch, to)?;
        self.start(&mut now, i);
        now.grows.swap_remove(i);
        if !now.rests && !now.out.is_empty() {
            let way = self.clone();
            now.rests = thread::Builder::new().spawn(move || way.rest()).is_ok();
        }
        Ok(())
    }

    /// A real sync, with nothing of ours on its way: of no request, the journal waits for all.
    pub fn settle(
        &self,
        batch: &Batch,
        sync: impl FnOnce() -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        let mut now = lock(&self.now);
        self.start_all(&mut now);
        self.wait_for(&mut now, |_| true);
        batch.good()?;
        sync()
    }

    /// When nobody writes: hears of errors, and closes the files.
    fn rest(&self) {
        loop {
            thread::sleep(REST);
            let mut now = lock(&self.now);
            self.wait_for(&mut now, |p| p.began.elapsed() >= REST);
            if now.out.is_empty() {
                now.rests = false;
                return;
            }
        }
    }

    fn start_all(&self, now: &mut Now) {
        for i in 0..now.grows.len() {
            self.start(now, i);
        }
    }

    fn start(&self, now: &mut Now, i: usize) {
        let grows = &mut now.grows[i];
        let part = Part {
            began: Instant::now(),
            ..grows.clone()
        };
        grows.from = grows.to;
        if part.len() == 0 {
            return;
        }
        let what = Sync::Start(part.from, part.len());
        if let Err(e) = (self.sync)(part.file.as_fd(), what) {
            part.failed(e);
        }
        now.out.push_back(part);
    }

    fn wait_for(&self, now: &mut Now, mut which: impl FnMut(&Part) -> bool) {
        for part in std::mem::take(&mut now.out) {
            if which(&part) {
                self.wait(part);
            } else {
                now.out.push_back(part);
            }
        }
    }

    fn wait(&self, part: Part) {
        let what = Sync::Wait(part.from, part.len());
        if let Err(e) = (self.sync)(part.file.as_fd(), what) {
            part.failed(e);
        }
    }

    /// Bytes on their way, and files that we have open for that.
    #[cfg(test)]
    pub fn all(&self) -> (u64, usize) {
        let now = lock(&self.now);
        (now.bytes(), now.out.len() + now.grows.len())
    }
}

impl Now {
    fn bytes(&self) -> u64 {
        self.grows.iter().chain(&self.out).map(Part::len).sum()
    }

    /// The place of this file, up to its size of now.
    fn grows(&mut self, batch: &Batch, to: impl AsFd) -> Result<usize, Errno> {
        let found = fstat(&to)?;
        let size = found.st_size as u64;
        if let Some(i) = self.grows.iter().position(|p| p.number == found.st_ino) {
            self.grows[i].to = size;
            return Ok(i);
        }
        let file = to.as_fd().try_clone_to_owned();
        let file = file.map_err(|e| Errno::from_io_error(&e).unwrap_or(Errno::IO))?;
        self.grows.push(Part {
            file: Arc::new(file),
            number: found.st_ino,
            from: size,
            to: size,
            error: batch.error.clone(),
            began: Instant::now(),
        });
        Ok(self.grows.len() - 1)
    }

    fn unseen(&mut self, bytes: u64) -> bool {
        self.unseen += bytes;
        let look = self.unseen >= WAITS;
        if look {
            self.unseen = 0;
        }
        look
    }
}
