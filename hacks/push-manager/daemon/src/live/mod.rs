//! /api/vst3, and the only code that stops or starts Live.
//!
//! The rules are at the top of src/vst3scan/guard.go. Where the plan says something else, they count:
//! the guard takes over after 180 s without a word (not 120), and changes end 60 s after the stop.
//!
//! For who writes this:
//! - All that we open must be close-on-exec. `start-stop-daemon` closes no descriptor for Live, so
//!   Live would keep the link, a lock or a file of ours until its end.
//! - Never start the guard with `process_group(0)`: the first of a group cannot `setsid`. The guard
//!   calls `rustix::process::setsid` itself, first of all.
#![allow(dead_code, unused_variables)] // Task 5

mod guard;
mod look;
mod prefs;
mod stack;

use crate::owner::{Busy, Owner};
use crate::web::Refused;
use axum::Router;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

/// All routes are here. false: Go answers them.
pub const READY: bool = false;

/// The second process of this program, "live-guard". Gives its exit code. All that it needs comes
/// after this argument, in its environment, or over standard input.
pub const GUARD: &str = "live-guard";

pub fn guard() -> i32 {
    1 // Task 5
}

pub fn routes(live: Arc<Live>) -> Router {
    Router::new()
}

pub struct Live {
    owner: Owner,
}

/// What a restart does besides Live, and its turn. The order is in the types: `after` can only run
/// when `stopped`, with all that it holds, is gone. So `stopped` can hold the store (`Steady`), and
/// `after` can wait for the store. Then the turn is given back, in any case.
#[must_use]
pub struct Work {
    // dropped in this order
    stopped: Box<dyn FnOnce(Instant) + Send>,
    rest: Rest,
}

/// What is left of `Work` when Live may start.
#[must_use]
pub struct Rest {
    after: Box<dyn FnOnce() + Send>,
    _turn: Busy,
}

impl Work {
    /// `stopped` runs while Live is off, until this moment at most. Not at all if Live did not end.
    /// `after` runs when Live is back or cannot be started.
    pub fn new(
        turn: Busy,
        stopped: impl FnOnce(Instant) + Send + 'static,
        after: impl FnOnce() + Send + 'static,
    ) -> Work {
        Work {
            stopped: Box::new(stopped),
            rest: Rest {
                after: Box::new(after),
                _turn: turn,
            },
        }
    }

    /// Live is off. A panic is only logged: Live must come back.
    pub fn stopped(self, until: Instant) -> Rest {
        let Work { stopped, rest } = self;
        let _ = catch_unwind(AssertUnwindSafe(|| stopped(until)));
        rest
    }

    /// Live did not end, or nothing may be changed.
    pub fn skipped(self) -> Rest {
        self.rest
    }
}

impl Rest {
    /// Once `Live::busy` is false. A panic is only logged.
    pub fn after(self) {
        let Rest { after, _turn } = self;
        let _ = catch_unwind(AssertUnwindSafe(after));
    }
}

/// The switch for plugins in Live's settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scan {
    On,
    Off,
    /// No settings file, or one that we do not know.
    Unknown,
}

impl Live {
    /// Touches nothing.
    pub fn new(owner: Owner) -> Arc<Live> {
        Arc::new(Live { owner })
    }

    pub fn scan(&self) -> Scan {
        todo!("Task 5")
    }

    /// Live is stopped, or on its way back.
    pub fn busy(&self) -> bool {
        todo!("Task 5")
    }

    /// What the last restart could not do, for the user. "": nothing wrong.
    pub fn trouble(&self) -> String {
        todo!("Task 5")
    }

    /// Checks, then gives Ok before Live stops: half a second for the answer. `scan`: new value of
    /// the switch. Err: nothing of `work` runs, and the turn is given back. Ok: `work` goes to the
    /// thread of the restart, and all of it happens there, see `Work`.
    pub fn restart(self: &Arc<Self>, work: Work, scan: Option<bool>) -> Result<(), Refused> {
        todo!("Task 5")
    }

    /// The marker is there and no boot is under way: `recover` comes before all else. Else empty
    /// places of plugins come first, Live finds them then.
    pub fn is_off(&self) -> bool {
        todo!("Task 5")
    }

    /// For the start of the owner. Marker there: waits for a guard at work, then starts Live if it
    /// does not run. Blocks until it is done.
    ///
    /// Asks `link.turn(Turn::Recover)` itself, not `Owner::begin`: that one refuses until the start is
    /// done. The turn only keeps updates away. So an error (503, or no answer in 5 s) is one line in
    /// the log, and Live is started all the same. Called also when the owner is `Now::Broken`: Live
    /// must come back even if plugins can never work here.
    pub fn recover(&self) {
        todo!("Task 5")
    }

    /// When the Live that runs now began. None: it does not run.
    pub fn started(&self) -> Option<SystemTime> {
        todo!("Task 5")
    }

    /// Its process.
    pub fn number(&self) -> Option<u32> {
        todo!("Task 5")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Turn;
    use crate::owner::Now;
    use crate::tests::part::Part;
    use crate::web::busy;
    use std::sync::Mutex;

    /// A restart whose `stopped` holds the store, and whose `after` needs it. Gives what ran.
    fn restart(part: &Part, go: impl FnOnce(Work), panics: bool) -> Vec<&'static str> {
        let turn = part.owner.begin(Turn::Restart, |_| busy()).unwrap();
        let ran = Arc::new(Mutex::new(Vec::new()));
        let store = Arc::new(()); // one more has it: it is taken
        let (steady, first) = (store.clone(), ran.clone());
        let stopped = move |_| {
            let _steady = steady;
            first.lock().unwrap().push("stopped");
            assert!(!panics, "asked for");
        };
        let (owner, last) = (part.owner.clone(), ran.clone());
        let after = move || {
            assert_eq!(Arc::strong_count(&store), 1, "the store is still taken");
            assert_eq!(owner.now(), Now::Does(Turn::Restart));
            last.lock().unwrap().push("after");
            assert!(!panics, "asked for");
        };
        go(Work::new(turn, stopped, after));
        assert_eq!(part.owner.now(), Now::Nothing);
        std::mem::take(&mut *ran.lock().unwrap())
    }

    #[test]
    fn the_store_is_free_after_live_and_the_turn_comes_back() {
        let part = Part::new();
        part.agree();
        let run = |work: Work| work.stopped(Instant::now()).after();
        assert_eq!(restart(&part, run, false), ["stopped", "after"]);
        assert_eq!(restart(&part, run, true), ["stopped", "after"]);
        // the old Live did not end
        assert_eq!(
            restart(&part, |work| work.skipped().after(), false),
            ["after"]
        );
        // refused, or the thread of the restart ended early
        assert_eq!(restart(&part, drop, false), [""; 0]);
        for n in 1..5 {
            part.said(&format!(r#"{{"turn_over":{{"n":{n}}}}}"#));
        }
    }
}
