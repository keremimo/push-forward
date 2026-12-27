//! The guard: another process of this program that starts Live when the worker dies while Live is
//! stopped. /etc may not change for this. "rule N" in this folder is the N below. Push Manager = the worker.

//  1. No marker or no guard: Live is not stopped.
//  2. Guard is this program again, from /proc/self/exe: right also when an update
//     has replaced the file. Name pm-live, session of its own. It holds a lock
//     (flock) on the marker as long as it lives.
//  3. Lines on its input:  "stop N", "start N"  script with number N comes next.
//                          "done"               all is well, end.
//     Lines on its output: "ready" once, "ok" after each script line, "mine"
//     when it takes over.
//  4. A script runs only after "ok". It waits at a gate for that (stack.rs).
//     No "ok" for a stop in 2 s: no stop. For a start: "mine" = wait until the
//     guard is gone, then look for Live again. So never two starts at once.
//     No answer in 30 s = it is frozen, go on without it. Gone or frozen: a start
//     script of it can still run. Wait for its end (30 s), then look for Live.
//  5. Input closed, or no line for 180 s after the first script: guard takes
//     over. From then on it says no "ok".
//     No script yet: nobody stopped Live. The old stack runs (16 a.): marker goes,
//     end. None of the ones we wrote down lives: start (9). Else: leave all as it is,
//     with the marker.
//     A script was told: wait until the last one is gone (30 s, then kill it), do 8
//     and the pause after a stop, then start (9).
//  6. Changes begin after 8 and end 60 s later. So the guard never starts Live in
//     the middle of a change.
//  7. Next Push Manager with a marker waits until the lock is free, then looks.
//
// Stop and start (stack.rs), the same for Push Manager and guard:
//
//  8. What the stop script says does not count. Before the stop we write down all
//     processes of the old stack (Live, Push3, launcher), and their children (12).
//     After it we look 5 times a second until none of the stack is there, 30 s at
//     most. Then we kill (13) the ones we wrote down that still live, once: 5 s for
//     them to end, and 5 s more until none of the stack is there, so 10 s at most.
//     Still something: no change at all, the marker stays, and we look for 5 min more
//     before the start. Pause: 5 s between the end of the last old one and
//     the start, whoever does it and however long the end took. We gave up waiting:
//     always make the pause right before the start, also when nobody is left by then.
//  9. Start only when the old ones are gone. Three tries. Done = a new Live (not
//     the launcher, not an old one) is there, and the same one 3 s later. Launcher
//     there but no Live: wait, 60 s at most, then give up: push3 starts no second
//     one. No launcher and no Live for 5 s: next try, and before it a Push3 that is
//     left alone is killed, with its children.
// 10. Live gets what a boot gives (../run.rs): nice 0, no ignored signal, limits of
//     init, umask 022, folder /, a session of its own, environment of the boot.
// 11. System goes down (init is "init [0]" or "init [6]"): no start. The marker
//     stays, the next boot starts Live.
//
// Who is an old one, and who may be killed (look.rs). Never a kill on a guess:
//
// 12. Marker, written before the stop:
//         boot 0f1e...-...                          /proc/sys/kernel/random/boot_id
//         812 2345 Live                             number, start time (field 22 of
//         830 2391 child /opt/push3/Ableton Index   stat), what it is
//     What it is: Live, Push3, launcher, or "child " and the first word of its
//     command line. A child has one of the old ones above it (parent of parent...)
//     while that one lives, and is a program in /opt/push3/. All others below them are
//     not written down and never killed by us: wineserver, helpers of plugins. Never
//     one that only has the same name.
//     We look for children twice: before the stop, and right before a kill (13). A new
//     Live or Push3 below an old one that lives is an old one from the second look on,
//     as "Live" or "Push3": the old launcher made it.
//     Boot id cannot be read: no marker, so no stop (1). The marker has no boot id,
//     or the one of another boot: it still says "Live was stopped", but its other
//     lines do not count. Nobody is an old one then, nobody is killed for it.
// 13. An old one lives = the number is there, with the same start time, and its
//     command line, if it still has one, is what we wrote down. Look at that right
//     before each kill -9 too. Order: look for children once more, launcher first (it
//     would start Live again), then the others, then the children.
// 14. Children do not count for "Live is gone" and nobody waits for them. When the
//     old stack is gone, by itself or by us, those we wrote down that still live get
//     the kill -9: a good push3 stop ends them too.
// 15. We gave up (9), and Live comes later: each time somebody asks for the state, and
//     no restart runs, look again. A new Live that runs for 3 s or more: message and
//     marker go.
// 16. Next Push Manager with a marker (7).
//     Marker of this boot, or the system runs for 90 s: wait 10 s (an old version has
//     no guard, its stop may still run). Then look until those we WROTE DOWN are gone
//     (Live, Push3, launcher), 30 s at most. Not "none of the stack" as in 8: a new
//     one may run already, and must stay.
//     Then, gone or not: a stop script may still hang since Push Manager died, and
//     would end Live later. Kill each process whose arguments are exactly a shell
//     (sh, bash, dash, ash), its options, /etc/init.d/push3, stop. With its group, if
//     it leads one. No other program, no "start", no "restart".
//     Gone: pause, then start (9), and that starts nothing if a new Live or launcher is
//     there. Not gone: look 5 s more, the last kill of the script may still work. Then:
//       a. The launcher we wrote down lives, and any Live runs, the old one or a new
//          one (Live crashed, the launcher made another): never stopped. Marker goes,
//          nothing else. No launcher written down: the old Live must live.
//       b. Launcher gone, old Live there: a stop began. Launcher there, no Live at all:
//          there is nothing to lose. Both, and all else: kill (13), pause, start.
//     Not solved: launcher and Live got a kill from the script, the script is gone, and
//     both need more than 45 s to end. That looks like a.
//     Marker of another boot and less than 90 s: the system starts Live itself. Wait
//     for the first of its processes, 90 s of uptime at most, then 9.
// 17. Before the stop script, with marker and guard ready: SIGTERM to Live alone, as the
//     power button does. The script itself is a kill -9, and the next Live would ask to
//     recover the Set. Nothing to save: it ends in a second. The launcher starts a new one
//     a second later, so the script comes at once.
//     Set changed: Live asks on the Push if it should save. We see that as a new window
//     (windows.rs), and wait 2 min. Still there: we close it. Window gone, and Live still
//     there 10 s later: it was Cancel. Both: no restart.
//     Set never saved, and Save pressed: Live opens a window for a file name that nobody
//     sees. We close it, press the button Save of the Push (that one finds a name), wait
//     for the new title and ask Live once more.
//     No question and no end in 30 s: Live hangs, the script ends it.
//     The 180 s of 5 do not run yet: no script was told.

use super::stack::{Action, Stack};
use crate::log;
use crate::run;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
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
            match poll(&mut on, left.as_ref()) {
                Err(Errno::INTR) => continue, // with the time that is left, not all of it again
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
        None => {
            stack.cancel();
            stack.not_stopped()
        }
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
