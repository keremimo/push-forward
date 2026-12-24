//! /api/vst3, and the only code that stops or starts Live.
#![allow(dead_code, unused_variables)] // Task 5

mod guard;
mod look;
mod prefs;
mod stack;

use crate::owner::{Busy, Owner};
use crate::web::Refused;
use axum::Router;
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
    /// the switch. `stopped` runs while Live is off, with the end of its time; not at all if Live
    /// did not end. `after` runs when Live is back, or cannot be started, and `busy` is false. Then
    /// the turn is given back. Both run on the thread of the restart, a panic in them is only logged.
    pub fn restart(
        self: &Arc<Self>,
        turn: Busy,
        scan: Option<bool>,
        stopped: impl FnOnce(Instant) + Send + 'static,
        after: impl FnOnce() + Send + 'static,
    ) -> Result<(), Refused> {
        todo!("Task 5")
    }

    /// The marker is there and no boot is under way: `recover` comes before all else. Else empty
    /// places of plugins come first, Live finds them then.
    pub fn is_off(&self) -> bool {
        todo!("Task 5")
    }

    /// For the start of the owner. Marker there: waits for a guard at work, then starts Live if it
    /// does not run. Asks Go for the turn `Recover` itself. Blocks until it is done.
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
