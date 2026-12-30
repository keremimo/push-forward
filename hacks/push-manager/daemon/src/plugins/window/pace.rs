//! A window may not eat the processor beside Live: some plugins draw all the time, without the graphics
//! chip a whole core of it. So both programs together get a share of one core. When they have used it
//! up they are stopped for a moment. Not while the user turns a knob: then the picture must follow.
//! No cgroup: that would change a setting of the whole Push.

use super::wine::Crowd;
use rustix::param::clock_ticks_per_second;
use rustix::process::{Pid, Signal, kill_process_group, pidfd_send_signal};
use std::collections::HashMap;
use std::fs;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Of one core: with the graphics chip, and without.
pub const SHARES: [f64; 2] = [0.60, 0.30];
/// After a key, a click or a move of the mouse they are not held for so long.
const FREE: Duration = Duration::from_millis(400);
/// They owe not more than this after it, in seconds of the processor.
const OWED: f64 = 0.05;
/// Seconds of the processor that they can save up: a click is answered at once.
const SAVED: f64 = 0.3;
/// The same for the start, when a plugin loads.
const START: f64 = 3.0;
/// They go on when they have this again.
const AGAIN: f64 = 0.004;
/// Short: a long stop is a jump in the picture.
const LOOK: Duration = Duration::from_millis(5);
/// Wine starts more programs, and few of them are busy.
const COUNT: Duration = Duration::from_secs(1);
/// While they do little.
const CALM: Duration = Duration::from_millis(50);

/// When the page has sent input. The time counts from the first use.
#[derive(Clone, Default)]
pub struct Touch(Arc<AtomicU64>);

static BEGUN: LazyLock<Instant> = LazyLock::new(Instant::now);

impl Touch {
    fn now() -> u64 {
        BEGUN.elapsed().as_millis() as u64 + 1
    }

    pub fn now_touched(&self) {
        self.0.store(Self::now(), Ordering::Relaxed);
    }

    fn is_fresh(&self) -> bool {
        let at = self.0.load(Ordering::Relaxed);
        at != 0 && Self::now().saturating_sub(at) < FREE.as_millis() as u64
    }
}

/// What they still have, in seconds of the processor.
struct Purse {
    share: f64,
    left: f64,
    held: bool,
}

impl Purse {
    fn new(share: f64) -> Purse {
        Purse {
            share,
            left: START,
            held: false,
        }
    }

    /// `past` seconds later, `used` of the processor. true: hold them now.
    fn look(&mut self, past: f64, used: f64, free: bool) -> bool {
        let most = self.left.max(SAVED); // what is left of START may be used, not grow
        self.left = (self.left + past * self.share).min(most) - used;
        self.left = self.left.max(-OWED);
        self.held = match self.held {
            _ if free => false,
            true => self.left < AGAIN,
            false => self.left < 0.0,
        };
        self.held
    }
}

/// Until dropped. Then nothing is sent any more, and nobody is held.
pub struct Pace(Option<(Sender<()>, JoinHandle<()>)>, Free);

/// Lets the programs go for good, when Push Manager ends and nobody drops the pace. A program that
/// nothing ends then (plugins/window/push.rs) would stay stopped, with the plugin's window, until Live
/// restarts. Only the programs' own groups, not the crowd.
#[derive(Clone)]
pub struct Free {
    /// true: no stop goes out any more. Held for each signal, so that none comes after ours.
    over: Arc<Mutex<bool>>,
    programs: Vec<Pid>,
}

impl Free {
    pub fn now(&self) {
        let mut over = self.over.lock().unwrap_or_else(PoisonError::into_inner);
        *over = true;
        for pid in &self.programs {
            let _ = kill_process_group(*pid, Signal::CONT);
        }
    }
}

impl Pace {
    /// `programs`: each the first of its process group, and children of ours that nobody has waited for.
    /// `crowd`: more, in other groups.
    pub fn hold(programs: &[Pid], crowd: Option<Crowd>, share: f64, touch: Touch) -> Pace {
        let (end, ends) = channel::<()>();
        let (programs, all) = (programs.to_vec(), programs.to_vec());
        let free = Free {
            over: Arc::default(),
            programs: programs.clone(),
        };
        let over = free.over.clone();
        let send = move |more: &HashMap<Pid, OwnedFd>, signal| {
            let over = over.lock().unwrap_or_else(PoisonError::into_inner);
            if *over && signal == Signal::STOP {
                return;
            }
            for pid in &all {
                let _ = kill_process_group(*pid, signal);
            }
            for handle in more.values() {
                let _ = pidfd_send_signal(handle, signal);
            }
        };
        let run = move || {
            let (mut purse, mut last) = (Purse::new(share), Instant::now());
            let mut clock = Clock::default();
            clock.spent(&programs);
            let mut wait = LOOK;
            let (mut more, mut busy) = (HashMap::new(), programs.to_vec());
            let mut counted = None::<Instant>;
            while ends.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
                let was = purse.held;
                let mut part = clock.spent(&busy);
                let mut new = false;
                if let Some(crowd) = &crowd
                    && counted.is_none_or(|at| at.elapsed() > COUNT)
                {
                    more = crowd.look();
                    (counted, new) = (Some(Instant::now()), true);
                    busy = programs.to_vec();
                    for pid in more.keys().filter(|pid| !programs.contains(pid)) {
                        let its = clock.spent(&[*pid]);
                        part += its;
                        if its > 0.0 {
                            busy.push(*pid);
                        }
                    }
                }
                purse.look(last.elapsed().as_secs_f64(), part, touch.is_fresh());
                last = Instant::now();
                if purse.held != was || purse.held && new {
                    let signal = if purse.held {
                        Signal::STOP
                    } else {
                        Signal::CONT
                    };
                    send(&more, signal);
                }
                let calm = !purse.held && purse.left >= SAVED * 0.9;
                wait = if calm { CALM } else { LOOK };
            }
            if purse.held {
                send(&more, Signal::CONT);
            }
        };
        let begun = thread::Builder::new().name("window pace".into()).spawn(run);
        Pace(begun.ok().map(|thread| (end, thread)), free)
    }

    pub fn free(&self) -> Free {
        self.1.clone()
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

/// Ticks of each that was looked at.
#[derive(Default)]
struct Clock(HashMap<Pid, u64>);

impl Clock {
    /// Seconds of the processor since the last look. One that is new here counts from now.
    fn spent(&mut self, programs: &[Pid]) -> f64 {
        let mut all = 0;
        for pid in programs {
            let now = ticks_of(*pid);
            let before = self.0.insert(*pid, now).unwrap_or(now);
            all += now.saturating_sub(before);
        }
        all as f64 / clock_ticks_per_second() as f64
    }
}

fn ticks_of(pid: Pid) -> u64 {
    let text = fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()));
    ticks(&text.unwrap_or_default())
}

/// Seconds of the processor that they have had.
#[cfg(test)]
fn used(programs: &[Pid]) -> f64 {
    let ticks = programs.iter().map(|pid| ticks_of(*pid));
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
        let mut purse = Purse::new(0.30);
        let (mut had, mut held) = (0.0, false);
        for n in 0..1500 {
            let used = if held { 0.0 } else { 0.02 };
            had += if n >= 500 { used } else { 0.0 };
            held = purse.look(0.02, used, false);
        }
        assert!((0.27..0.33).contains(&(had / 20.0)), "{had}");
    }

    #[test]
    fn a_calm_one_is_never_held() {
        let mut purse = Purse::new(0.30);
        assert!(!(0..5000).any(|_| purse.look(0.02, 0.02 * 0.25, false)));
        assert!(!(0..10).any(|_| purse.look(0.02, 0.02, false)), "a click");
        assert!(!(0..500).any(|_| purse.look(0.02, 0.02, true)), "a drag");
        assert!(purse.look(0.02, 0.02, false));
        assert!(!(0..10).all(|_| purse.look(0.02, 0.0, false)), "not long");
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
        let pace = Pace::hold(&[pid, pid], None, 0.15, Touch::default());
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

    #[test]
    fn at_our_end_a_held_program_goes_on() {
        let mut busy = Command::new("sh");
        busy.args(["-c", "while :; do :; done"]).process_group(0);
        let mut busy = busy.spawn().unwrap();
        let pid = Pid::from_child(&busy);
        let pace = Pace::hold(&[pid], None, 0.15, Touch::default());
        thread::sleep(Duration::from_secs(4));
        // as at the end of Push Manager: the pace is not dropped, its thread still runs
        pace.free().now();
        let before = used(&[pid]);
        thread::sleep(Duration::from_secs(2));
        let share = (used(&[pid]) - before) / 2.0;
        let _ = kill_process_group(pid, Signal::KILL);
        busy.wait().unwrap();
        drop(pace);
        assert!(share > 0.5, "it is still held: {share}");
    }
}
