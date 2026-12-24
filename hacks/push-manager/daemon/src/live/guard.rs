//! The guard: a second process of this program that starts Live when we die while it is stopped.
//! Rules: 1 to 7 of src/vst3scan/guard.go. Its times: 180 s of silence, not the 120 s of the plan.

use super::stack::{Action, Stack};
use crate::log;
use crate::run;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::retry_on_intr;
use rustix::process::setsid;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

/// Lines of a pipe, with a limit for each.
struct Lines<R> {
    from: R,
    have: Vec<u8>,
}

enum Heard {
    Line(String),
    Closed,
    /// No whole line in this time.
    Nothing,
}

/// Longer is no line of ours.
const MOST: usize = 256;

impl<R: Read + AsFd> Lines<R> {
    fn new(from: R) -> Lines<R> {
        Lines {
            from,
            have: Vec::new(),
        }
    }

    /// None: no limit.
    fn next(&mut self, limit: Option<Duration>) -> Heard {
        let end = limit.map(|limit| Instant::now() + limit);
        loop {
            if let Some(at) = self.have.iter().position(|b| *b == b'\n') {
                let line: Vec<_> = self.have.drain(..=at).collect();
                return Heard::Line(String::from_utf8_lossy(&line[..at]).trim().into());
            }
            if self.have.len() > MOST {
                return Heard::Closed;
            }
            // zero is a look too: we can have been frozen, and the line is there
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            let left = left.map(|left| Timespec::try_from(left).unwrap_or_default());
            let mut on = [PollFd::new(&self.from, PollFlags::IN)];
            match retry_on_intr(|| poll(&mut on, left.as_ref())) {
                Ok(0) => return Heard::Nothing,
                Ok(_) => {}
                Err(_) => return Heard::Closed,
            }
            let mut piece = [0; MOST];
            match self.from.read(&mut piece) {
                Ok(0) => return Heard::Closed,
                Ok(n) => self.have.extend(&piece[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Heard::Closed,
            }
        }
    }
}

// ── our side ───────────────────────────────────────────────────────────────

/// Our side of it. Dropped without `done`: it takes over, as if we were dead.
pub struct Guard {
    to: ChildStdin,
    from: Lines<ChildStdout>,
    pub child: Option<Child>,
}

pub enum Told {
    Ok,
    /// It has taken over.
    Mine,
    /// It does not answer. Why, for the log.
    Nothing(String),
}

impl Guard {
    /// Ok: it is ready. `command` gets no `process_group(0)`: the first of a group cannot `setsid`.
    pub fn start(mut command: Command, limit: Duration) -> Result<Guard, String> {
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("guard: {e}"))?;
        let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("guard: no pipe".into());
        };
        let mut guard = Guard {
            to,
            from: Lines::new(from),
            child: Some(child),
        };
        match guard.hear("ready", limit) {
            Told::Ok => Ok(guard),
            told => {
                if let Some(child) = &mut guard.child {
                    let _ = child.kill();
                }
                Err(match told {
                    Told::Nothing(e) => e,
                    _ => "the guard is at work".into(),
                })
            }
        }
    }

    fn hear(&mut self, word: &str, limit: Duration) -> Told {
        let e = match self.from.next(Some(limit)) {
            Heard::Line(line) if line == word => return Told::Ok,
            Heard::Line(line) if line == "mine" => return Told::Mine,
            Heard::Line(line) => format!("says {line:?}"),
            Heard::Closed => "is gone".into(),
            Heard::Nothing => "does not answer".into(),
        };
        Told::Nothing(format!("the guard for Live {e}"))
    }

    /// Gives it the number of the script that waits at the gate. Not Ok: a stop must not run.
    pub fn tell(&mut self, action: Action, number: u32, limit: Duration) -> Told {
        if let Err(e) = self
            .to
            .write_all(format!("{} {number}\n", action.name()).as_bytes())
        {
            // it can have said "mine" before its end
            return match self.hear("", Duration::ZERO) {
                Told::Mine => Told::Mine,
                _ => Told::Nothing(format!("the guard for Live: {e}")),
            };
        }
        self.hear("ok", limit)
    }

    /// After `Mine`, until it is gone.
    pub fn await_end(&mut self, limit: Duration) {
        let end = Instant::now() + limit;
        while let Heard::Line(_) = self
            .from
            .next(Some(end.saturating_duration_since(Instant::now())))
        {}
    }

    /// All is well.
    pub fn done(mut self) {
        let _ = self.to.write_all(b"done\n");
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // a frozen one must not hold us
        if let Some(mut child) = self.child.take() {
            let _ = thread::Builder::new().spawn(move || child.wait());
        }
    }
}

// ── the guard itself ───────────────────────────────────────────────────────

/// All that the second process does. Gives its exit code.
pub fn guard(stack: &mut Stack, from: impl Read + AsFd, mut to: impl Write) -> i32 {
    log::set_name("guard");
    let _ = rustix::thread::set_name(c"pm-live");
    // first of all: a signal to the group of Push Manager must not end us
    if let Err(e) = setsid() {
        log::line(&format!("no session of its own: {e}"));
        return 1;
    }
    // killall finds us by our file. caught, not ignored: Live would keep that
    run::catch([15].into_iter());
    let _lock = match stack.lock() {
        Ok(lock) => lock,
        Err(e) => {
            log::line(&format!("marker: {e}"));
            return 1;
        }
    };
    stack.old = stack.read_old();
    let mut say = |word: &str| _ = to.write_all(format!("{word}\n").as_bytes()); // nobody there: fine
    say("ready");

    let mut lines = Lines::new(from);
    let mut last: Option<(Action, u32, Instant)> = None;
    loop {
        // silence is counted from the last script, not from any line
        let left = last.map(|(_, _, at)| (at + stack.times.silence) - Instant::now());
        let mut heard = lines.next(left);
        if matches!(heard, Heard::Nothing) {
            heard = lines.next(Some(Duration::ZERO)); // we were frozen, not Push Manager
        }
        let Heard::Line(line) = heard else { break };
        if line == "done" {
            return 0;
        }
        let Some((action, number)) = line.split_once(' ') else {
            continue;
        };
        let action = match action {
            "stop" => Action::Stop,
            "start" => Action::Start,
            _ => continue,
        };
        if let Some(number) = number.parse().ok().filter(|n| *n > 1) {
            last = Some((action, number, Instant::now()));
            say("ok");
        }
    }

    log::line("Push Manager is gone or hangs while it restarts Live");
    say("mine");
    let back = match last {
        None => stack.not_stopped(),
        Some((action, number, _)) => {
            await_script(stack, action, number);
            if action == Action::Stop && stack.await_gone(true) {
                sleep(stack.times.pause);
            }
            stack.start()
        }
    };
    if back {
        log::line("Live runs");
    }
    i32::from(!back)
}

/// Until the last script is gone, or its time is over.
fn await_script(stack: &Stack, action: Action, number: u32) {
    let end = Instant::now() + stack.times.limit;
    while stack.push.script_runs(number) {
        if Instant::now() >= end {
            log::line(&format!("push3 {} hangs", action.name()));
            return stack.push.kill_script(action, number);
        }
        sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
#[path = "tests/guard.rs"]
mod tests;
