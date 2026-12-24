//! What live, plugins, racks and folders share: one thing at a time here, then the turn of Go.

use crate::link::{Held, Paths, Turn};
use crate::web::{App, Refused};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Clones are the same one.
#[allow(dead_code)] // plugins need it
#[derive(Clone)]
pub struct Owner {
    pub app: Arc<App>,
    pub paths: Paths,
    now: Arc<Mutex<Now>>,
}

/// What we do now.
#[allow(dead_code)] // plugins need it
#[derive(Clone, Debug, PartialEq)]
pub enum Now {
    /// The lock or the clean-up of the start is not done. Nothing may be read or changed.
    Starts,
    /// It cannot start. Why, for the user.
    Broken(String),
    Nothing,
    /// `Turn::Restart`: until the rest after it is done. Does Live still restart? Ask `Live::busy`.
    Does(Turn),
}

/// The turn here and at Go. Gives both back when dropped, also after a panic.
#[must_use]
pub struct Busy {
    // first: Go has it back before the next one here can ask
    _held: Held,
    _here: Here,
}

struct Here(Arc<Mutex<Now>>);

#[allow(dead_code)] // plugins need it
impl Owner {
    /// None: a Go that does not know this slice.
    pub fn new(app: &Arc<App>) -> Option<Owner> {
        Some(Owner {
            app: app.clone(),
            paths: app.hello.plugins.clone()?,
            now: Arc::new(Mutex::new(Now::Starts)),
        })
    }

    pub fn now(&self) -> Now {
        lock(&self.now).clone()
    }

    /// The start is done. Err: why it cannot be done.
    pub fn started(&self, how: Result<(), String>) {
        *lock(&self.now) = how.map_or_else(Now::Broken, |()| Now::Nothing);
    }

    /// Takes the turn, here first. `refuse` makes the error when we do something already: each route
    /// has its own words. Asks Go, up to 5 s: call it from a thread.
    pub fn begin(&self, what: Turn, refuse: impl FnOnce(&Now) -> Refused) -> Result<Busy, Refused> {
        let here = {
            let mut now = lock(&self.now);
            if *now != Now::Nothing {
                return Err(refuse(&now));
            }
            *now = Now::Does(what);
            Here(self.now.clone())
        };
        Ok(Busy {
            _held: self.app.link.turn(what)?,
            _here: here,
        })
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        *lock(&self.0) = Now::Nothing;
    }
}

fn lock(now: &Mutex<Now>) -> MutexGuard<'_, Now> {
    now.lock().unwrap_or_else(PoisonError::into_inner)
}
