//! What live, plugins, racks and folders share: one thing at a time here, then the turn of Go.

use crate::link::{Held, Paths, Turn};
use crate::run::Stop;
use crate::web::{App, Refused};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// So long a restart waits for the end of a job that waits for the user.
const WAY: Duration = Duration::from_secs(10);

/// Clones are the same one.
#[allow(dead_code)] // plugins need it
#[derive(Clone)]
pub struct Owner {
    pub app: Arc<App>,
    pub paths: Paths,
    now: Arc<Mutex<Now>>,
    /// Go's part of the turn that somebody has here.
    held: Arc<Mutex<Option<Held>>>,
    /// Ends a job that waits for the user, see `lend`.
    way: Arc<Mutex<Option<Stop>>>,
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
    _held: AtGo,
    _here: Here,
}

struct AtGo(Arc<Mutex<Option<Held>>>);

struct Here(Arc<Mutex<Now>>);

/// A restart here ends the job. See `Owner::lend`.
#[must_use]
pub struct Lent(Owner);

#[allow(dead_code)] // plugins need it
impl Owner {
    /// None: a Go that does not know this slice.
    pub fn new(app: &Arc<App>) -> Option<Owner> {
        Some(Owner {
            app: app.clone(),
            paths: app.hello.plugins.clone()?,
            now: Arc::new(Mutex::new(Now::Starts)),
            held: Arc::default(),
            way: Arc::default(),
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
    /// has its own words. It gets what we did when we looked, and may ask `now` and `Live` too. By
    /// then that can be over: the user hears no although a new try would work. That is fine, never
    /// ask again here. Asks Go, up to 5 s: call it from a thread.
    pub fn begin(&self, what: Turn, refuse: impl FnOnce(&Now) -> Refused) -> Result<Busy, Refused> {
        if what == Turn::Restart {
            self.clear_the_way();
        }
        let here = {
            let mut now = lock(&self.now);
            if *now != Now::Nothing {
                let was = now.clone();
                drop(now); // `refuse` may ask for it
                return Err(refuse(&was));
            }
            *now = Now::Does(what);
            Here(self.now.clone())
        };
        let held = self.app.link.turn(what)?;
        *lock(&self.held) = Some(held);
        // first: a panic below gives both back
        let busy = Busy {
            _held: AtGo(self.held.clone()),
            _here: here,
        };
        if what == Turn::Restart {
            self.app.before_restart();
        }
        Ok(busy)
    }

    /// For a job that waits for the user, for long: nothing may wait for it. Go can prepare an update,
    /// and a restart of Live ends the job through `stop`.
    pub fn lend(&self, stop: &Stop) -> Lent {
        let lent = self.yields(stop);
        drop(lock(&self.held).take());
        lent
    }

    /// For a job that nobody asked for: the same, but Go's part stays with us.
    pub fn yields(&self, stop: &Stop) -> Lent {
        *lock(&self.way) = Some(stop.clone());
        Lent(self.clone())
    }

    /// Does the job end when a restart comes?
    pub fn gives_way(&self) -> bool {
        lock(&self.way).is_some()
    }

    /// Before a restart. Asks nothing of Go.
    pub fn clear_the_way(&self) {
        let Some(stop) = lock(&self.way).clone() else {
            return;
        };
        stop.stop();
        let begun = Instant::now();
        while matches!(*lock(&self.now), Now::Does(Turn::Job)) && begun.elapsed() < WAY {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Lent {
    /// The job goes on. Err: Go does something for too long.
    pub fn back(self, stop: &Stop) -> Result<(), String> {
        *lock(&self.0.way) = None;
        let begun = Instant::now();
        loop {
            match self.0.app.link.turn(Turn::Job) {
                Ok(held) => {
                    *lock(&self.0.held) = Some(held);
                    return Ok(());
                }
                Err(e) if begun.elapsed() > WAY * 6 => return Err(e.text),
                Err(_) if stop.stopped() => return Err("stopped".into()),
                Err(_) => thread::sleep(Duration::from_millis(500)),
            }
        }
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        *lock(&self.0.way) = None;
    }
}

impl Drop for AtGo {
    fn drop(&mut self) {
        let held = lock(&self.0).take();
        drop(held); // can wait for Go: without the lock
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        *lock(&self.0) = Now::Nothing;
    }
}

fn lock<T>(one: &Mutex<T>) -> MutexGuard<'_, T> {
    one.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::part::Part;
    use crate::web::busy;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn a_refusal_may_ask_what_we_do() {
        let part = Part::new();
        let first = part.owner.begin(Turn::Job, |_| busy()).unwrap();
        let (say, hear) = mpsc::channel();
        let owner = part.owner.clone();
        thread::spawn(move || {
            let asks = owner.clone();
            let no = owner.begin(Turn::Change, |was| {
                assert_eq!(asks.now(), *was);
                busy()
            });
            let _ = say.send(no.is_err());
        });
        assert_eq!(hear.recv_timeout(Duration::from_secs(10)), Ok(true));
        drop(first);
        assert_eq!(part.owner.now(), Now::Nothing);
    }

    /// Who sees `Nothing` gets the turn.
    #[test]
    fn the_turn_is_back_before_the_next_one_here() {
        let part = Part::new();
        for _ in 0..200 {
            let first = part.owner.begin(Turn::Job, |_| busy()).unwrap();
            let drops = thread::spawn(move || drop(first));
            while part.owner.now() != Now::Nothing {
                std::hint::spin_loop();
            }
            assert!(part.app.link.turn(Turn::Job).is_ok());
            drops.join().unwrap();
        }
    }

    #[test]
    fn a_job_that_waits_for_the_user_gives_way() {
        let part = Part::new();
        let (owner, stop) = (part.owner.clone(), Stop::default());
        let job = owner.begin(Turn::Job, |_| busy()).unwrap();
        let lent = owner.lend(&stop);
        part.took(&["Job", "Job over"]);
        assert_eq!(owner.now(), Now::Does(Turn::Job));
        lent.back(&stop).unwrap();
        owner.clear_the_way();
        assert!(!stop.stopped(), "it works again");

        let lent = owner.lend(&stop);
        let ends = stop.clone();
        let waits = thread::spawn(move || {
            while !ends.stopped() {
                thread::sleep(Duration::from_millis(10));
            }
            drop((lent, job));
        });
        drop(owner.begin(Turn::Restart, |_| busy()).unwrap());
        waits.join().unwrap();
        assert_eq!(owner.now(), Now::Nothing);
    }

    #[test]
    fn a_panic_before_a_restart_gives_both_back() {
        let part = Part::new();
        part.app.on_restart(|| panic!("a test"));
        let owner = part.owner.clone();
        assert!(
            thread::spawn(move || drop(owner.begin(Turn::Restart, |_| busy())))
                .join()
                .is_err()
        );
        assert_eq!(part.owner.now(), Now::Nothing);
        part.took(&["Restart", "Restart over"]);
    }

    #[test]
    fn a_panic_gives_both_back() {
        let part = Part::new();
        let owner = part.owner.clone();
        let panics = thread::spawn(move || {
            let _turn = owner.begin(Turn::Restart, |_| busy()).unwrap();
            panic!("asked for");
        });
        assert!(panics.join().is_err());
        assert_eq!(part.owner.now(), Now::Nothing);
        part.took(&["Restart", "Restart over"]);
    }
}
