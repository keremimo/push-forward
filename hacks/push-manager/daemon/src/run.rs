//! Other programs. `Run`: a helper, as user ableton. `Script`: /etc/init.d/push3, as a boot runs it.
//! A signal that we ignore, our priority and our limits must never reach Live: it keeps them.

use crate::log;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{MemfdFlags, memfd_create};
use rustix::io::Errno;
use rustix::process::{
    Pid, PidfdFlags, Resource, Rlimit, Signal, geteuid, kill_process, kill_process_group,
    pidfd_open, prlimit, setpriority_process,
};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt::{self, Display, Formatter};
use std::fs::{self, File};
use std::io::{self, PipeReader, Read, Write};
use std::os::unix::fs::FileExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tokio::signal::unix::{SignalKind, signal};

/// Standard output of a helper.
const MOST: usize = 16 << 20;
/// Of its error text: what we keep, and what we show.
const ERRORS: usize = 4096;
const SHOWN: usize = 300;
/// Of what a script said.
const TAIL: usize = 2000;
/// After SIGKILL. It can be stuck in the kernel: then a thread of its own waits.
const KILL_WAIT: Duration = Duration::from_millis(300);

/// Ends all that it is given to, from another thread. Clones are the same one.
#[derive(Clone, Default)]
pub struct Stop(Arc<Mutex<Stopping>>);

#[derive(Default)]
struct Stopping {
    stopped: bool,
    last: u64,
    all: HashMap<u64, Box<dyn FnOnce() + Send>>,
}

/// Takes the function of `Stop::on` back when dropped. It does not run after that.
#[must_use]
pub struct On {
    stop: Stop,
    number: u64,
}

impl Stop {
    pub fn stop(&self) {
        let mut all = self.lock();
        all.stopped = true;
        // under the lock: a process must not be reaped before we have killed it
        all.all.drain().for_each(|(_, f)| f());
    }

    pub fn stopped(&self) -> bool {
        self.lock().stopped
    }

    /// Runs `f` at the stop, or now if that was before. `f` is short and must not use this `Stop`.
    pub fn on(&self, f: impl FnOnce() + Send + 'static) -> On {
        let mut all = self.lock();
        all.last += 1;
        let number = all.last;
        if all.stopped {
            f();
        } else {
            all.all.insert(number, Box::new(f));
        }
        On {
            stop: self.clone(),
            number,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Stopping> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for On {
    fn drop(&mut self) {
        let f = self.stop.lock().all.remove(&self.number);
        drop(f); // lock is free again
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

impl User {
    pub fn find(name: &str) -> io::Result<User> {
        User::read(&fs::read_to_string("/etc/passwd")?, name)
            .ok_or_else(|| io::Error::other(format!("user: unknown user {name}")))
    }

    fn read(passwd: &str, name: &str) -> Option<User> {
        // name:x:uid:gid:text:home:shell
        let mut lines = passwd.lines().map(|l| l.split(':').collect::<Vec<_>>());
        let line = lines.find(|l| l.len() >= 6 && l[0] == name)?;
        Some(User {
            name: name.into(),
            uid: line[2].parse().ok()?,
            gid: line[3].parse().ok()?,
            home: line[5].into(),
        })
    }
}

/// One run of a helper, in a group of its own. At its end nothing of the group stays.
#[derive(Clone)]
pub struct Run {
    /// None: ableton
    pub user: Option<User>,
    pub nice: i32,
    /// More than HOME, USER, LOGNAME, PATH and PUSH_HACK_LIMIT.
    pub environment: Vec<(OsString, OsString)>,
    pub limit: Duration,
    /// of its output
    pub most: usize,
    pub stop: Stop,
    /// Only the program itself is killed, what it has started lives on. For Wine: others use its server.
    pub alone: bool,
}

#[derive(Debug)]
pub enum RunError {
    /// It never ran.
    Start(io::Error),
    Stopped,
    Late(Duration),
    /// More output than we take.
    TooMuch,
    /// It failed. `said`: its output, a helper can say there why.
    Failed {
        said: Vec<u8>,
        why: String,
    },
}

impl Display for RunError {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            RunError::Start(e) => write!(f, "{e}"),
            RunError::Stopped => f.write_str("stopped"),
            RunError::Late(limit) => match limit.as_secs() {
                s if s < 60 => write!(f, "timeout after {s}s"), // as Go
                s => write!(f, "timeout after {}m{}s", s / 60, s % 60),
            },
            RunError::TooMuch => f.write_str("too much output"),
            RunError::Failed { why, .. } => f.write_str(why),
        }
    }
}

impl From<io::Error> for RunError {
    fn from(e: io::Error) -> RunError {
        RunError::Start(e)
    }
}

impl Run {
    /// As user ableton with nothing else of ours, nice 19, 16 MB of output at most.
    pub fn helper(limit: Duration) -> Run {
        Run {
            user: None,
            nice: 19,
            environment: Vec::new(),
            limit,
            most: MOST,
            stop: Stop::default(),
            alone: false,
        }
    }

    /// Program and arguments. Gives its output. Blocks: not from the thread of the server.
    pub fn go(&self, args: &[&OsStr]) -> Result<Vec<u8>, RunError> {
        let user = match &self.user {
            Some(user) => user.clone(),
            None => User::find("ableton")?,
        };
        let (out, to) = io::pipe()?;
        let (errors, errors_to) = io::pipe()?;
        // a helper ends itself after this (signal.alarm), if we are killed first
        let own_limit = self.limit.as_secs_f64().ceil() as u64 + 10;
        let mut command = Command::new(args[0]);
        command
            .args(&args[1..])
            .env_clear()
            .env("HOME", &user.home)
            .env("USER", &user.name)
            .env("LOGNAME", &user.name)
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("PUSH_HACK_LIMIT", own_limit.to_string())
            .envs(self.environment.iter().map(|(k, v)| (k, v)))
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(to)
            .stderr(errors_to)
            .process_group(0);
        if user.uid != geteuid().as_raw() {
            command.uid(user.uid).gid(user.gid); // drops the other groups too
        }
        if self.stop.stopped() {
            return Err(RunError::Stopped);
        }
        let child = start(command, self.nice)?;
        let group = Pid::from_child(&child);
        let kill = match self.alone {
            true => kill_process,
            false => kill_process_group,
        };
        let on = self.stop.on(move || _ = kill(group, Signal::KILL));
        let mut said = Said::default();
        let ended = self.listen(group, out, errors, &mut said);
        // also when it ended well: what it left behind could still write. nobody has waited for it
        // yet, so the number is still its own
        let _ = kill(group, Signal::KILL);
        drop(on);
        let status = reap(child);
        if self.stop.stopped() {
            return Err(RunError::Stopped);
        }
        ended?;
        match status {
            Some(status) if status.success() => Ok(said.out),
            status => {
                let status = status.map_or("no end after SIGKILL".into(), how);
                let text = String::from_utf8_lossy(&said.errors);
                let text = text.trim();
                let text = &text[..text.floor_char_boundary(SHOWN)];
                Err(RunError::Failed {
                    said: said.out,
                    why: format!("{status}: {text}"),
                })
            }
        }
    }

    /// Until the program itself has ended. What it left running can keep the pipes open.
    fn listen(
        &self,
        process: Pid,
        mut out: PipeReader,
        mut errors: PipeReader,
        said: &mut Said,
    ) -> Result<(), RunError> {
        let end = Instant::now() + self.limit;
        let process = pidfd_open(process, PidfdFlags::empty()).map_err(io::Error::from)?;
        let mut piece = vec![0; 64 << 10];
        let (mut out_open, mut errors_open, mut ended) = (true, true, false);
        while out_open || errors_open || !ended {
            // when it has ended, only what is there already
            let left = match end.saturating_duration_since(Instant::now()) {
                Duration::ZERO => return Err(RunError::Late(self.limit)),
                _ if ended => Duration::ZERO,
                left => left,
            };
            let want = |open| {
                if open {
                    PollFlags::IN
                } else {
                    PollFlags::empty()
                }
            };
            // closed: it would say so each time
            let mut on = vec![PollFd::new(&process, want(!ended))];
            on.extend(out_open.then(|| PollFd::new(&out, PollFlags::IN)));
            on.extend(errors_open.then(|| PollFd::new(&errors, PollFlags::IN)));
            wait(&mut on, left)?;
            let mut news = on.iter().map(|fd| !fd.revents().is_empty());
            let over = news.next().unwrap();
            let has_out = out_open && news.next().unwrap();
            let has_errors = errors_open && news.next().unwrap();
            if ended && !has_out && !has_errors {
                break;
            }
            ended |= over;
            if has_out {
                let n = out.read(&mut piece)?;
                out_open = n > 0;
                if said.out.len() + n > self.most {
                    return Err(RunError::TooMuch);
                }
                said.out.extend(&piece[..n]);
            }
            if has_errors {
                let n = errors.read(&mut piece)?;
                errors_open = n > 0;
                let room = ERRORS - said.errors.len();
                said.errors.extend(&piece[..n.min(room)]);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Said {
    out: Vec<u8>,
    errors: Vec<u8>, // only the start
}

/// One run of a script that stops or starts Live. It gets what a boot gives: nice 0, no ignored
/// signal, limits of init, umask 022, folder /. In a group of its own, but not in a session of its own
/// as rule 10 of live/guard.rs says: that needs `unsafe` here. The group is enough for the
/// script, a signal to ours does not reach it. Live gets its session from `start-stop-daemon -b`.
/// That one closes no descriptor for Live: all that we open must be close-on-exec. std and
/// `files::place` do that, rustix only when asked.
pub struct Script {
    /// "A=b", all of it
    pub environment: Vec<String>,
    pub limit: Duration,
}

/// Who is killed after the limit.
#[derive(Clone, Copy, PartialEq)]
pub enum Late {
    /// A stop: a late kill of its children would hit the new Live.
    Group,
    /// A start: Live can be in its group already.
    Only,
}

/// It begins when we write a line. We die before: end of input, it never runs. `exec` keeps the number.
pub const GATE: &str = r#"umask 022; read -r go && exec "$0" "$@""#;

impl Script {
    /// `begin` gets its number before its first line runs, to tell the guard. false: it never runs,
    /// and this gives Ok(false).
    pub fn go(
        &self,
        args: &[&OsStr],
        late: Late,
        begin: impl FnOnce(Pid) -> bool,
    ) -> Result<bool, RunError> {
        catch_ignored();
        // a file without a name, not a pipe: Live can keep it, and nobody waits for it. No file: no
        // text, Live is more important
        let said = memfd_create("push3", MemfdFlags::CLOEXEC).map(File::from);
        let output = || match &said {
            Ok(file) => file.try_clone().map_or_else(|_| Stdio::null(), Stdio::from),
            Err(_) => Stdio::null(),
        };
        let pairs = self
            .environment
            .iter()
            .filter_map(|pair| pair.split_once('='));
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", GATE])
            .args(args)
            .env_clear()
            .envs(pairs)
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(output())
            .stderr(output())
            .process_group(0);
        let mut child = start(command, 0)?;
        let number = Pid::from_child(&child);
        as_boot(number);
        let mut gate = child.stdin.take();
        if !begin(number) {
            drop(gate.take());
            reap(child);
            return Ok(false);
        }
        let opened = gate.as_mut().map_or(Ok(()), |gate| gate.write_all(b"\n"));
        drop(gate);
        if let Err(e) = opened {
            // it is gone, so it never ran. Else it could still begin
            let _ = kill_process(number, Signal::KILL);
            reap(child);
            return Err(e.into());
        }
        let why = match pidfd_open(number, PidfdFlags::empty()) {
            Ok(process) => ends(&process, self.limit),
            Err(e) => Err(e.into()),
        };
        let why = match why {
            Ok(true) => match reap(child) {
                Some(status) if status.success() => return Ok(true),
                status => status.map_or("no end".into(), how),
            },
            failed => {
                if late == Late::Group {
                    let _ = kill_process_group(number, Signal::KILL);
                }
                let _ = kill_process(number, Signal::KILL);
                reap(child);
                match failed {
                    Err(e) => return Err(RunError::Start(e)),
                    _ => format!("no end after {} s", self.limit.as_secs()),
                }
            }
        };
        let said = said.map_or(Vec::new(), |file| tail(&file));
        let text = String::from_utf8_lossy(&said).trim().to_owned();
        Err(RunError::Failed {
            why: format!("{why}: {text}"),
            said,
        })
    }
}

/// Starts it with this priority from its first moment on: a child has that of its thread.
fn start(mut command: Command, nice: i32) -> io::Result<Child> {
    let start = move || {
        if let Err(e) = setpriority_process(None, nice) {
            log::line(&format!("nice {nice}: {e}"));
        }
        command.spawn()
    };
    let started = thread::Builder::new().name("start".into()).spawn(start)?;
    started
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("cannot be started")))
}

/// `poll` with the time that is left, until it says something else than "a signal came".
/// A signal must not start the time again: with one after the other a limit would never end.
pub(crate) fn limited<T>(
    limit: Duration,
    mut poll: impl FnMut(Duration) -> Result<T, Errno>,
) -> Result<T, Errno> {
    let end = Instant::now().checked_add(limit);
    loop {
        // no end that the clock can say: all of it, as before
        let left = end.map_or(limit, |end| end.saturating_duration_since(Instant::now()));
        match poll(left) {
            Err(Errno::INTR) => {}
            done => return done,
        }
    }
}

/// Ready to read, or an end, for `left` at most.
fn wait(on: &mut [PollFd], left: Duration) -> io::Result<bool> {
    let ready = limited(left, |left| {
        let left = Timespec::try_from(left).map_err(|_| Errno::INVAL)?;
        poll(on, Some(&left))
    })?;
    Ok(ready > 0)
}

pub fn ends(process: &impl std::os::fd::AsFd, limit: Duration) -> io::Result<bool> {
    readable(process, limit)
}

/// Something to read there, or its end, within `limit`.
pub fn readable(from: &impl std::os::fd::AsFd, limit: Duration) -> io::Result<bool> {
    wait(&mut [PollFd::new(from, PollFlags::IN)], limit)
}

/// Waits for one that has ended or got SIGKILL. None: it is stuck in the kernel.
fn reap(mut child: Child) -> Option<ExitStatus> {
    let process = pidfd_open(Pid::from_child(&child), PidfdFlags::empty());
    if process.is_ok_and(|p| matches!(ends(&p, KILL_WAIT), Ok(true))) {
        return child.wait().ok();
    }
    let _ = thread::Builder::new().spawn(move || child.wait());
    None
}

/// As Go says it.
pub fn how(status: ExitStatus) -> String {
    let Some(signal) = status.signal() else {
        return format!("exit status {}", status.code().unwrap_or(-1));
    };
    let name = match signal {
        6 => "aborted",
        9 => "killed",
        11 => "segmentation fault",
        14 => "alarm clock",
        15 => "terminated",
        _ => &format!("signal {signal}"),
    };
    let core = if status.core_dumped() {
        " (core dumped)"
    } else {
        ""
    };
    format!("signal: {name}{core}")
}

fn tail(file: &File) -> Vec<u8> {
    let size = file.metadata().map_or(0, |m| m.len());
    let mut text = vec![0; TAIL];
    let n = file.read_at(&mut text, size.saturating_sub(TAIL as u64));
    text.truncate(n.unwrap_or(0));
    text
}

/// A signal that is ignored stays ignored in all programs that we start. One that is caught is a
/// normal one there. So catch them, and do nothing. Our service script starts Push Manager with
/// "&": SIGINT is ignored then.
pub fn catch_ignored() {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let ignored = status.lines().find_map(|l| l.strip_prefix("SigIgn:"));
    let ignored = ignored.and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok());
    let ignored = ignored.unwrap_or(0);
    // 13 is PIPE: Rust ignores it and gives it back to each child
    // 32 to 34 belong to our C library
    catch((1..65).filter(|n| ![13, 32, 33, 34].contains(n) && ignored >> (n - 1) & 1 == 1));
}

/// Until the end of the program these signals do nothing here.
pub fn catch(signals: impl Iterator<Item = i32>) {
    let mut signals = signals.peekable();
    if signals.peek().is_none() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build();
    let Ok(runtime) = runtime else { return };
    let _in = runtime.enter();
    for n in signals {
        // stays caught when dropped, tokio says
        if let Err(e) = signal(SignalKind::from_raw(n)) {
            log::line(&format!("signal {n}: {e}"));
        }
    }
}

/// Out-of-memory value and limits of init. Trouble: Live is more important.
fn as_boot(number: Pid) {
    let _ = fs::write(format!("/proc/{number}/oom_score_adj"), "0");
    for (what, limit) in limits(&fs::read_to_string("/proc/1/limits").unwrap_or_default()) {
        let _ = prlimit(Some(number), what, limit);
    }
}

/// /proc/<n>/limits: name, soft, hard, unit. Two spaces or more between.
pub fn limits(text: &str) -> Vec<(Resource, Rlimit)> {
    let names = [
        ("Max cpu time", Resource::Cpu),
        ("Max file size", Resource::Fsize),
        ("Max data size", Resource::Data),
        ("Max stack size", Resource::Stack),
        ("Max core file size", Resource::Core),
        ("Max resident set", Resource::Rss),
        ("Max processes", Resource::Nproc),
        ("Max open files", Resource::Nofile),
        ("Max locked memory", Resource::Memlock),
        ("Max address space", Resource::As),
        ("Max file locks", Resource::Locks),
        ("Max pending signals", Resource::Sigpending),
        ("Max msgqueue size", Resource::Msgqueue),
        ("Max nice priority", Resource::Nice),
        ("Max realtime priority", Resource::Rtprio),
        ("Max realtime timeout", Resource::Rttime),
    ];
    // None: no limit
    let number = |text: &str| match text {
        "unlimited" => Some(None),
        text => text.parse().ok().map(Some),
    };
    let one = |(name, what): (&str, Resource)| {
        let line = text.lines().find_map(|l| l.strip_prefix(name))?;
        let mut words = line.split_whitespace();
        let limit = Rlimit {
            current: number(words.next()?)?,
            maximum: number(words.next()?)?,
        };
        Some((what, limit))
    };
    names.into_iter().filter_map(one).collect()
}

#[cfg(test)]
mod tests;
