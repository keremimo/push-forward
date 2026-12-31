//! One thing at a time: a job, a change of plugins, a restart of Live, an update of Push Hack, hacks
//! off or on for a system update. Each asks here first, and has its turn until `Held` is dropped. While
//! AbletonOS itself is updated, nobody gets one.

use crate::link::Turn;
use crate::live;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

const JOB: &str = "Another job is running.";
const OUR_JOB: &str = "A plugin job is running. Try again when it is done.";
const LIVE: &str = "Live is restarting.";
const OUR_LIVE: &str = "Live is restarting. Try again when it is done.";
pub const UPDATE: &str = concat!(
    env!("PRODUCT"),
    " is being updated. Try again when it is done."
);
const CHANGE: &str = "Something else is being changed. Try again in a moment.";
const SYSTEM: &str = "An AbletonOS update runs. Let it finish, then try again.";
const HACKS: &str = "Add-ons are being turned off or on. Try again when it is done.";

/// So long after a stop of Live we believe that somebody starts it.
const GUARD: Duration = Duration::from_secs(180);

/// Clones are the same.
#[derive(Clone)]
pub struct Turns(Arc<All>);

struct All {
    /// "live-stopped". None: there is no Live here.
    marker: Option<PathBuf>,
    now: Mutex<Now>,
    /// An AbletonOS update runs.
    system: AtomicBool,
    /// "Job", "Job over": what began and ended.
    #[cfg(test)]
    log: Mutex<Vec<String>>,
}

struct Now {
    does: Option<Turn>,
    /// `Recover` runs. Beside all others.
    recovers: bool,
    /// Who was here before us can have died in a restart. Then its guard starts Live.
    left: bool,
}

/// A turn. Dropped, also in a panic, it is over.
#[must_use]
pub struct Held {
    turns: Turns,
    what: Turn,
}

impl Turns {
    pub fn new(marker: Option<PathBuf>) -> Turns {
        let now = Mutex::new(Now {
            does: None,
            recovers: false,
            left: true,
        });
        Turns(Arc::new(All {
            marker,
            now,
            system: AtomicBool::new(false),
            #[cfg(test)]
            log: Mutex::default(),
        }))
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.0.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Err: a text for the user. `Recover` is never refused: Live is off, and nothing on the screen
    /// changes. It only keeps updates and changes of hacks away.
    pub fn take(&self, what: Turn) -> Result<Held, &'static str> {
        let mut now = self.now();
        if what == Turn::Recover {
            (now.recovers, now.left) = (true, false);
        } else if self.in_system_update() {
            return Err(SYSTEM);
        } else {
            // updates and Prepare have words of their own
            let long = matches!(what, Turn::Update | Turn::Prepare);
            let words = |short, ours| if long { ours } else { short };
            match now.does {
                Some(Turn::Job) => return Err(words(JOB, OUR_JOB)),
                Some(Turn::Update) => return Err(UPDATE),
                Some(Turn::Restart) => return Err(words(LIVE, OUR_LIVE)),
                Some(Turn::Change) => return Err(CHANGE),
                Some(Turn::Prepare) => return Err(HACKS),
                Some(Turn::Recover) | None => {}
            }
            if now.recovers || now.left && self.guarded() {
                return Err(words(LIVE, OUR_LIVE));
            }
            (now.does, now.left) = (Some(what), false);
        }
        #[cfg(test)]
        self.log().push(format!("{what:?}"));
        Ok(Held {
            turns: self.clone(),
            what,
        })
    }

    #[cfg(test)]
    pub fn log(&self) -> MutexGuard<'_, Vec<String>> {
        self.0.log.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ableton's updater runs, or not any more. While it does nothing begins, but `Recover`. What has its
    /// turn already goes on.
    pub fn system_update(&self, runs: bool) {
        self.0.system.store(runs, Ordering::SeqCst);
    }

    pub fn in_system_update(&self) -> bool {
        self.0.system.load(Ordering::SeqCst)
    }

    fn guarded(&self) -> bool {
        let marker = self.0.marker.as_ref();
        marker.is_some_and(|marker| live::guarded(marker, GUARD))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut now = self.turns.now();
        match self.what {
            Turn::Recover => now.recovers = false,
            _ => now.does = None,
        }
        #[cfg(test)]
        self.turns.log().push(format!("{:?} over", self.what));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;
    use Turn::{Change, Job, Prepare, Recover, Restart, Update};
    use std::fs::{self, File};
    use std::panic::catch_unwind;
    use std::sync::Barrier;
    use std::thread;

    /// Each pair, in each order.
    #[test]
    fn one_thing_at_a_time() {
        let all = [Job, Change, Restart, Update, Prepare];
        for first in all {
            for second in all {
                let turns = Turns::new(None);
                let long = matches!(second, Update | Prepare);
                let want = match first {
                    Job if long => OUR_JOB,
                    Job => JOB,
                    Restart if long => OUR_LIVE,
                    Restart => LIVE,
                    Update => UPDATE,
                    Change => CHANGE,
                    _ => HACKS,
                };
                let held = turns.take(first);
                assert_eq!(
                    turns.take(second).err(),
                    Some(want),
                    "{second:?} in {first:?}"
                );
                drop(held);
                assert!(turns.take(second).is_ok(), "{second:?} after {first:?}");
            }
        }
    }

    #[test]
    fn recover_is_never_refused_and_keeps_all_others_away() {
        let turns = Turns::new(None);
        for beside in [Job, Change, Restart, Update, Prepare] {
            let held = turns.take(beside).unwrap();
            let recover = turns.take(Recover).unwrap();
            drop(held);
            assert_eq!(turns.take(Update).err(), Some(OUR_LIVE));
            assert_eq!(turns.take(Job).err(), Some(LIVE));
            drop(recover);
            assert!(turns.take(Job).is_ok());
        }
    }

    /// All but the start of a Live that is off.
    #[test]
    fn nothing_begins_while_the_system_is_updated() {
        let turns = Turns::new(None);
        let before = turns.take(Job).unwrap();
        turns.system_update(true);
        for what in [Job, Change, Restart, Update, Prepare] {
            assert_eq!(turns.take(what).err(), Some(SYSTEM), "{what:?}");
        }
        assert!(turns.take(Recover).is_ok());
        drop(before); // what ran goes on to its end
        assert_eq!(turns.take(Job).err(), Some(SYSTEM));
        turns.system_update(false);
        assert!(turns.take(Restart).is_ok());
    }

    #[test]
    fn many_at_the_same_moment_one_gets_it() {
        let (turns, start) = (Turns::new(None), Barrier::new(8));
        for _ in 0..200 {
            let got = thread::scope(|scope| {
                let ask = |n: usize| {
                    let (turns, start) = (&turns, &start);
                    scope.spawn(move || {
                        start.wait();
                        let held = turns.take([Job, Restart][n % 2]);
                        start.wait(); // all have asked
                        held.is_ok()
                    })
                };
                let all: Vec<_> = (0..8).map(ask).collect();
                all.into_iter()
                    .map(|t| t.join().unwrap())
                    .filter(|got| *got)
                    .count()
            });
            assert_eq!(got, 1);
        }
    }

    #[test]
    fn a_panic_gives_the_turn_back() {
        let turns = Turns::new(None);
        for what in [Job, Restart, Update, Recover] {
            let mine = turns.clone();
            let done = catch_unwind(move || {
                let _held = mine.take(what);
                panic!("asked for");
            });
            assert!(done.is_err());
            assert!(turns.take(Update).is_ok(), "{what:?}");
        }
    }

    /// Who was here before us died while Live was stopped.
    #[test]
    fn the_guard_of_the_one_before_is_waited_for() {
        let folder = Folder::new();
        let marker = folder.0.join("live-stopped");
        let file = File::create(&marker).unwrap();
        let turns = Turns::new(Some(marker.clone()));
        assert_eq!(turns.take(Job).err(), Some(LIVE)); // young
        let old = std::time::SystemTime::now() - Duration::from_secs(200);
        file.set_modified(old).unwrap();
        file.lock().unwrap();
        assert_eq!(turns.take(Prepare).err(), Some(OUR_LIVE)); // its guard works
        file.unlock().unwrap();
        drop(turns.take(Job).unwrap());
        // the marker counts only until our first turn: after it, it is our own
        file.set_modified(std::time::SystemTime::now()).unwrap();
        assert!(turns.take(Job).is_ok());
        fs::remove_file(&marker).unwrap();
        assert!(Turns::new(Some(marker)).take(Job).is_ok());
    }
}
