//! places for work on drives. a drive that hangs keeps its threads, so it gets only a few of those in
//! `web::work`, and all drives together not all. work on /data, stats and the picture always find one.
//!
//! which drive: the name right below /run/media. it stands in the path, or a link leads there: `Roots`
//! walks the links and stops before a drive that this work has no place for (`enter`). then the
//! request waits for a place without a thread, and begins again.

use crate::log;
use crate::web::{Refused, THREAD_WAIT, busy, work_until};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::ops::Deref;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout_at};

/// Threads on one drive at the same time.
const EACH: usize = 3;
/// On all drives. Of 24: roots and stats can hold 4 each.
const ALL: usize = 12;

/// Some drives. "": the folder that they are all in: to list it looks at each of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Names(Vec<OsString>);

impl Names {
    /// false: it was there.
    pub fn add(&mut self, name: OsString) -> bool {
        let new = !self.0.contains(&name);
        if new {
            self.0.push(name);
        }
        new
    }

    pub fn and(&self, more: &Names) -> Names {
        let mut all = self.clone();
        more.0.iter().for_each(|name| _ = all.add(name.clone()));
        all
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Default)]
struct State {
    busy: HashMap<OsString, usize>,
    all: usize,
    /// First come, first served, among those that want the same drive.
    waits: VecDeque<(Names, oneshot::Sender<Claim>)>,
}

/// Who works on which drive.
#[derive(Clone, Default)]
pub struct Drives(Arc<Mutex<State>>);

/// A place on each of these drives, until dropped.
pub struct Claim {
    drives: Drives,
    names: Names,
}

impl State {
    fn take(&mut self, drives: &Drives, names: &Names) -> Option<Claim> {
        let full = |name| self.busy.get(name).is_some_and(|n| *n >= EACH);
        if self.all >= ALL || names.0.iter().any(full) {
            return None;
        }
        self.all += 1;
        for name in &names.0 {
            *self.busy.entry(name.clone()).or_default() += 1;
        }
        Some(Claim {
            drives: drives.clone(),
            names: names.clone(),
        })
    }
}

impl Drives {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// All of them or none: who waits for one drive holds no other. So two that want the same two do
    /// not block each other, and a copy to a drive that hangs takes nothing from the good one. Too
    /// long: 503. Nobody waits any more: its turn goes to the next.
    pub async fn claim(&self, names: &Names, until: Instant) -> Result<Option<Claim>, Refused> {
        if names.is_empty() {
            return Ok(None);
        }
        let come = {
            let mut state = self.lock();
            // who waits already has no room now, see `next`: so nobody is overtaken who could go. Only
            // one that wants two drives can be
            if let Some(claim) = state.take(self, names) {
                return Ok(Some(claim));
            }
            state.waits.retain(|(_, to)| !to.is_closed()); // clients that have gone
            let (to, come) = oneshot::channel();
            state.waits.push_back((names.clone(), to));
            come
        };
        match timeout_at(until, come).await {
            Ok(Ok(claim)) => Ok(Some(claim)),
            _ => Err(busy()),
        }
    }

    /// Gives free places to those that wait.
    fn next(&self) {
        let mut unwanted = Vec::new(); // dropped without the lock: that comes here again
        let mut state = self.lock();
        for (names, to) in std::mem::take(&mut state.waits) {
            if to.is_closed() {
                continue;
            }
            match state.take(self, &names) {
                Some(claim) => unwanted.extend(to.send(claim).err()),
                None => state.waits.push_back((names, to)),
            }
        }
        drop(state);
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        {
            let mut state = self.drives.lock();
            state.all -= 1;
            for name in &self.names.0 {
                if let Some(n) = state.busy.get_mut(name) {
                    *n -= 1;
                }
            }
            state.busy.retain(|_, n| *n > 0);
        }
        self.drives.next();
    }
}

/// Of the work on this thread.
struct Now {
    may: Names,
    /// Went into these.
    passed: Names,
    /// Would need this one too.
    missed: Option<OsString>,
}

thread_local! {
    /// None: not in a work (tests, the end of a shelf). Then nothing is refused.
    static NOW: RefCell<Option<Now>> = const { RefCell::new(None) };
}

/// Called before anything of this drive is touched. Err: no place there, see `missed`.
pub fn enter(name: &OsStr) -> Result<(), Refused> {
    NOW.with_borrow_mut(|now| {
        let Some(now) = now else {
            return Ok(());
        };
        if !now.may.0.iter().any(|n| n == name) {
            now.missed = Some(name.into());
            return Err(busy());
        }
        now.passed.add(name.into());
        Ok(())
    })
}

/// The same question, but nothing is wanted.
pub fn may_enter(name: &OsStr) -> bool {
    NOW.with_borrow(|now| {
        now.as_ref()
            .is_none_or(|now| now.may.0.iter().any(|n| n == name))
    })
}

/// Drives that this work went into since the last call.
pub fn passed() -> Names {
    NOW.with_borrow_mut(|now| {
        now.as_mut()
            .map(|now| std::mem::take(&mut now.passed))
            .unwrap_or_default()
    })
}

/// The drive that the last `enter` wanted.
pub fn missed() -> Option<OsString> {
    NOW.with_borrow_mut(|now| now.as_mut().and_then(|now| now.missed.take()))
}

/// The last `enter` wanted one.
pub fn is_missed() -> bool {
    NOW.with_borrow(|now| now.as_ref().is_some_and(|now| now.missed.is_some()))
}

/// A file or folder that can stay open between two works. A driver that hangs can hang in close() too,
/// and a client that goes, or a wait that ends, drops it on the one thread of the server: so not there.
/// A `Folder` has one inside.
pub struct Opened(Option<File>);

impl From<File> for Opened {
    fn from(file: File) -> Opened {
        Opened(Some(file))
    }
}

impl From<OwnedFd> for Opened {
    fn from(file: OwnedFd) -> Opened {
        File::from(file).into()
    }
}

impl AsFd for Opened {
    fn as_fd(&self) -> BorrowedFd<'_> {
        (**self).as_fd()
    }
}

impl Deref for Opened {
    type Target = File;

    fn deref(&self) -> &File {
        self.0.as_ref().expect("only drop takes it")
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let file = self.0.take();
        // threads that belong to no server (the end of the program, tests) can wait
        let of_server = NOW.with_borrow(Option::is_none) && Handle::try_current().is_ok();
        if of_server && let Err(e) = thread::Builder::new().spawn(move || drop(file)) {
            log::line(&format!("closed on the thread of the server: {e}"));
        }
    }
}

struct Clean;

impl Drop for Clean {
    fn drop(&mut self) {
        NOW.set(None); // also after a panic: the thread is used again
    }
}

fn with_names<T>(may: Names, f: impl FnOnce() -> T) -> T {
    let _clean = Clean;
    NOW.set(Some(Now {
        may,
        passed: Names::default(),
        missed: None,
    }));
    f()
}

/// `web::work` that touches these drives and no other. The place stays with the work, also when the
/// client has gone.
pub async fn work_on<T: Send + 'static>(
    drives: &Drives,
    names: &Names,
    f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    let until = Instant::now() + THREAD_WAIT;
    let claim = drives.claim(names, until).await?;
    claimed(claim, names.clone(), until, f).await
}

/// The same with a place that is there already.
pub async fn claimed<T: Send + 'static>(
    claim: Option<Claim>,
    names: Names,
    until: Instant,
    f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    work_until(until, move || {
        let _claim = claim;
        with_names(names, f) // what `f` holds goes in there too: `Opened`
    })
    .await
}

/// The same for work that finds out itself where it goes. A link leads to one more drive: it begins
/// again with a place there too. So `f` changes nothing before it knows its way. `names` are all in
/// the end.
pub async fn find_on<T: Send + 'static>(
    drives: &Drives,
    names: &mut Names,
    mut f: impl FnMut() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    let until = Instant::now() + THREAD_WAIT;
    loop {
        let claim = drives.claim(names, until).await?;
        let (again, done, more) = claimed(claim, names.clone(), until, move || {
            let done = f();
            Ok((f, done, missed()))
        })
        .await?;
        match more {
            Some(name) if done.is_err() && names.add(name.clone()) => f = again,
            _ => return done,
        }
    }
}

#[cfg(test)]
mod tests;
