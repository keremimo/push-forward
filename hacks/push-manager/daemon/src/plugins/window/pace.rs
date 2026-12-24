//! A window may not eat the processor beside Live: some plugins draw all the time, without the graphics
//! chip a whole core of it. So both programs together get a share of one core. When they have used it
//! up they are stopped for a moment. No cgroup: that would change a setting of the whole Push.

use rustix::param::clock_ticks_per_second;
use rustix::process::{Pid, Signal, kill_process_group};
use std::fs;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Of one core.
const SHARE: f64 = 0.30;
/// Seconds of the processor that they can save up: a click is answered at once.
const SAVED: f64 = 0.3;
/// The same for the start, when a plugin loads.
const START: f64 = 3.0;
/// They go on when they have this again.
const AGAIN: f64 = 0.02;
const LOOK: Duration = Duration::from_millis(20);
/// While they do little.
const CALM: Duration = Duration::from_millis(100);

/// What they still have, in seconds of the processor.
struct Purse {
    left: f64,
    held: bool,
}

impl Purse {
    fn new() -> Purse {
        Purse {
            left: START,
            held: false,
        }
    }

    /// `past` seconds later, `used` of the processor. true: hold them now.
    fn look(&mut self, past: f64, used: f64) -> bool {
        let most = self.left.max(SAVED); // what is left of START may be used, not grow
        self.left = (self.left + past * SHARE).min(most) - used;
        self.held = match self.held {
            true => self.left < AGAIN,
            false => self.left < 0.0,
        };
        self.held
    }
}

/// Until dropped. Then nothing is sent any more, and nobody is held.
pub struct Pace(Option<(Sender<()>, JoinHandle<()>)>);

impl Pace {
    /// `programs`: each the first of its process group, and children of ours that nobody has waited for.
    pub fn hold(programs: [Pid; 2]) -> Pace {
        let (end, ends) = channel::<()>();
        let send = move |signal| {
            for pid in programs {
                let _ = kill_process_group(pid, signal);
            }
        };
        let run = move || {
            let (mut purse, mut last) = (Purse::new(), Instant::now());
            let mut before = used(&programs);
            let mut wait = LOOK;
            while ends.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
                let (now, was) = (used(&programs), purse.held);
                let part = (now - before).max(0.0);
                purse.look(last.elapsed().as_secs_f64(), part);
                (before, last) = (now, Instant::now());
                if purse.held != was {
                    send(if purse.held {
                        Signal::STOP
                    } else {
                        Signal::CONT
                    });
                }
                let calm = !purse.held && purse.left >= SAVED * 0.9;
                wait = if calm { CALM } else { LOOK };
            }
            if purse.held {
                send(Signal::CONT);
            }
        };
        let begun = thread::Builder::new().name("window pace".into()).spawn(run);
        Pace(begun.ok().map(|thread| (end, thread)))
    }
}

impl Drop for Pace {
    fn drop(&mut self) {
        if let Some((end, thread)) = self.0.take() {
            drop(end);
            let _ = thread.join();
        }
    }
}

/// Seconds of the processor that they have had.
fn used(programs: &[Pid]) -> f64 {
    let ticks = programs.iter().map(|pid| {
        let text = fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()));
        ticks(&text.unwrap_or_default())
    });
    ticks.sum::<u64>() as f64 / clock_ticks_per_second() as f64
}

/// utime and stime. The name before them can have spaces and brackets.
fn ticks(stat: &str) -> u64 {
    let after = stat.rsplit(')').next().unwrap_or_default();
    let two = after.split_whitespace().skip(11).take(2);
    two.filter_map(|n| n.parse::<u64>().ok()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    #[test]
    fn a_plugin_that_always_draws_gets_its_share() {
        let mut purse = Purse::new();
        let (mut had, mut held) = (0.0, false);
        for n in 0..1500 {
            let used = if held { 0.0 } else { 0.02 };
            had += if n >= 500 { used } else { 0.0 };
            held = purse.look(0.02, used);
        }
        assert!((0.27..0.33).contains(&(had / 20.0)), "{had}");
    }

    #[test]
    fn a_calm_one_is_never_held() {
        let mut purse = Purse::new();
        assert!(!(0..5000).any(|_| purse.look(0.02, 0.02 * 0.25)));
        assert!(!(0..10).any(|_| purse.look(0.02, 0.02)), "a click");
    }

    #[test]
    fn reads_the_time_after_a_bad_name() {
        let stat = "7 (a) b (c) S 1 7 7 0 -1 4194304 100 0 0 0 250 50 9 9 39 19";
        assert_eq!(ticks(stat), 300);
    }

    #[test]
    fn a_busy_program_is_held() {
        let mut busy = Command::new("sh");
        busy.args(["-c", "while :; do :; done"]).process_group(0);
        let mut busy = busy.spawn().unwrap();
        let pid = Pid::from_child(&busy);
        let pace = Pace::hold([pid, pid]); // counts twice: it gets 15 %
        thread::sleep(Duration::from_secs(4));
        let before = used(&[pid]);
        thread::sleep(Duration::from_secs(3));
        let share = (used(&[pid]) - before) / 3.0;
        drop(pace);
        let before = used(&[pid]);
        thread::sleep(Duration::from_secs(1));
        let after = used(&[pid]) - before;
        let _ = kill_process_group(pid, Signal::KILL);
        busy.wait().unwrap();
        assert!(share < 0.25, "{share}");
        assert!(after > 0.1, "it is still held: {after}");
    }
}
