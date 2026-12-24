//! Live may use realtime priority: its limit is 0, and yabridge's sound threads have the same one.
//! Must be there before a Set with a Windows plugin loads.

use crate::log;
use crate::run::limits;
use rustix::process::{Pid, Resource, Rlimit, prlimit};
use std::fs;
use std::thread;
use std::time::Duration;

const LIMITS: [(Resource, u64); 2] = [(Resource::Rtprio, 60), (Resource::Memlock, 256 << 20)];
/// Between two looks: without Live, and with it.
const SOON: Duration = Duration::from_millis(250);
const LATER: Duration = Duration::from_secs(1);

/// Until we end, on a thread of its own. `find`: the process of Live. `on`: Windows plugins are on.
pub fn watch(
    find: impl Fn() -> Option<u32> + Send + 'static,
    on: impl Fn() -> bool + Send + 'static,
) {
    let mut watch = Watch::default();
    let go = move || {
        loop {
            let live = find();
            watch.look(live, &on, raise);
            thread::sleep(if live.is_some() { LATER } else { SOON });
        }
    };
    let begun = thread::Builder::new().name("windows".into()).spawn(go);
    if let Err(e) = begun {
        log::line(&format!("wine: no realtime priority for Live: {e}"));
    }
}

#[derive(Default)]
pub struct Watch {
    /// It has its limits.
    done: Option<u32>,
}

impl Watch {
    pub fn look(&mut self, live: Option<u32>, on: impl Fn() -> bool, raise: impl Fn(u32)) {
        if live == self.done {
            return;
        }
        self.done = None;
        if let Some(number) = live.filter(|_| on()) {
            raise(number);
            self.done = live;
        }
    }
}

/// `least` or more. None: no limit.
pub fn higher(now: Rlimit, least: u64) -> Rlimit {
    Rlimit {
        current: now.current.map(|n| n.max(least)),
        maximum: now.maximum.map(|n| n.max(least)),
    }
}

fn raise(number: u32) {
    let Some(live) = i32::try_from(number).ok().and_then(Pid::from_raw) else {
        return;
    };
    let text = fs::read_to_string(format!("/proc/{number}/limits")).unwrap_or_default();
    for (what, now) in limits(&text) {
        let Some((_, least)) = LIMITS.iter().find(|(name, _)| *name == what) else {
            continue;
        };
        if let Err(e) = prlimit(Some(live), what, higher(now, *least)) {
            log::line(&format!("wine: realtime priority for Live: {e}"));
        }
    }
}
