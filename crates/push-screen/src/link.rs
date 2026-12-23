//! A path and the mapping of the file there, if we have one. Finds a new file at the same path.

use crate::map::{Id, Map};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A failed try waits this long.
const RETRY: Duration = Duration::from_secs(5);

/// What is at the path now, against what we have mapped.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// We have nothing mapped.
    Nothing,
    Same,
    Gone,
    Other,
    /// Same file, now too short.
    Cut,
}

pub struct Link {
    path: PathBuf,
    len: usize,
    /// Last try to connect. Held while a file is opened: that can wait for the disk.
    slow: Mutex<Option<Instant>>,
    /// Held only for a copy.
    map: Mutex<Option<Map>>,
}

impl Link {
    pub fn at(path: &Path, len: usize) -> Self {
        Link {
            path: path.into(),
            len,
            slow: Mutex::new(None),
            map: Mutex::new(None),
        }
    }

    /// None: not connected, or the file is too short now.
    pub fn with<R>(&self, f: impl FnOnce(&Map) -> R) -> Option<R> {
        let r = lock(&self.map).as_ref().filter(|m| m.whole()).map(f);
        #[cfg(test)]
        crate::map::fake::now(crate::map::fake::Now::Free);
        r
    }

    pub fn connected(&self) -> bool {
        self.with(|_| ()).is_some()
    }

    pub fn mapped(&self) -> Option<Id> {
        lock(&self.map).as_ref().map(Map::id)
    }

    /// Connects if nothing is mapped, at most one try in 5 s. true: this call did it.
    pub fn ensure(&self, open: impl FnOnce(&Path) -> Option<Map>) -> bool {
        if self.mapped().is_some() {
            return false;
        }
        let mut last = lock(&self.slow);
        if self.mapped().is_some() || last.is_some_and(|t| now().duration_since(t) < RETRY) {
            return false;
        }
        *last = Some(now());
        let new = open(&self.path);
        let done = new.is_some();
        if done {
            self.take(new);
        }
        done
    }

    /// true: a new file is in use now, the old one is unmapped. Never connected: nothing, that is
    /// the work of `ensure`.
    pub fn recheck(&self, open: impl FnOnce(&Path, Look) -> Option<Map>) -> bool {
        let _one = lock(&self.slow);
        let new = self.look(open);
        let done = new.is_some();
        if done {
            self.take(new);
        }
        done
    }

    /// Asks `open` for something better than what we have. Not in use before `take`. Two at once
    /// would both find it: the caller lets in one.
    pub fn look(&self, open: impl FnOnce(&Path, Look) -> Option<Map>) -> Option<Map> {
        let look = match (self.mapped(), std::fs::metadata(&self.path)) {
            (None, _) => Look::Nothing,
            (_, Err(_)) => Look::Gone,
            (Some(was), Ok(st)) if Id::of(&st) != was => Look::Other,
            (_, Ok(st)) if st.len() < self.len as u64 => Look::Cut,
            _ => Look::Same,
        };
        open(&self.path, look)
    }

    /// Uses this one from now on, or none. The old one is unmapped.
    pub fn take(&self, new: Option<Map>) {
        let old = std::mem::replace(&mut *lock(&self.map), new);
        drop(old); // after the lock
    }
}

/// A panic elsewhere must not take the screen or the buttons: the lock is still good.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
use clock::now;
#[cfg(not(test))]
fn now() -> Instant {
    Instant::now()
}

/// Tests with recorded times stop the clock.
#[cfg(test)]
pub mod clock {
    use std::cell::Cell;
    use std::time::{Duration, Instant};
    thread_local! { static STOPPED: Cell<Option<Instant>> = const { Cell::new(None) }; }

    pub fn now() -> Instant {
        STOPPED.get().unwrap_or_else(Instant::now)
    }
    pub fn stop() {
        STOPPED.set(Some(Instant::now()));
    }
    pub fn wait(d: Duration) {
        STOPPED.set(Some(now() + d));
    }
}
