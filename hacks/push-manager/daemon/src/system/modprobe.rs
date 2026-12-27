//! modprobe, with a time limit. Loading a module can hang in the kernel.

use super::refused;
use crate::log;
use crate::web::{App, Refused};
use axum::http::StatusCode;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open};
use std::io::{self, ErrorKind, PipeReader, Read};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });
/// Of what it says. More is thrown away.
const MOST: usize = 64 << 10;

/// Says how it went, with all that modprobe said if it failed. Comes back when it has ended, also
/// when that was said long before: SIGKILL waits for the kernel too.
pub fn run(app: &App, program: &Path, args: &[&str], say: impl FnOnce(Result<(), Refused>)) {
    let (mut child, mut from) = match start(program, args) {
        Ok(begun) => begun,
        Err(e) => return say(Err(refused("modprobe".as_ref(), &e))),
    };
    let group = Arc::new(Mutex::new(Some(Pid::from_child(&child))));
    let _ends_with_us = app.at_end({
        let group = group.clone();
        move || kill(&group)
    });
    let mut said = Vec::new();
    let ended = listen(&child, &mut from, &mut said);
    if ended.is_err() {
        kill(&group); // with all that it started
    }
    // the number is free for others as soon as somebody waits for it
    let forget = || *group.lock().unwrap() = None;
    let why = match ended {
        Ok(()) => {
            forget();
            match child.wait() {
                Ok(status) if status.success() => None,
                Ok(status) => Some(status.to_string()),
                Err(e) => Some(e.to_string()),
            }
        }
        Err(e) if e.kind() == ErrorKind::TimedOut => {
            Some(format!("stopped after {} s", LIMIT.as_secs()))
        }
        Err(e) => Some(e.to_string()),
    };
    say(why.map_or(Ok(()), |why| {
        log::line(&format!("modprobe {}: {why}", args.join(" ")));
        let text = format!("{}modprobe: {why}", String::from_utf8_lossy(&said));
        Err(Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text))
    }));
    forget();
    let _ = child.wait();
}

fn kill(group: &Mutex<Option<Pid>>) {
    if let Some(pid) = *group.lock().unwrap() {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

/// In a group of its own, output and errors in one pipe. Our environment is only PATH.
fn start(program: &Path, args: &[&str]) -> io::Result<(Child, PipeReader)> {
    let (from, to) = io::pipe()?;
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(to.try_clone()?)
        .stderr(to)
        .process_group(0)
        .spawn()?;
    Ok((child, from))
}

/// Until modprobe itself has ended: what it leaves running can keep the pipe open. Nobody has waited
/// for it then.
fn listen(child: &Child, from: &mut PipeReader, said: &mut Vec<u8>) -> io::Result<()> {
    let end = Instant::now() + LIMIT;
    let process = pidfd_open(Pid::from_child(child), PidfdFlags::empty())?;
    let mut piece = [0; 4096];
    let (mut open, mut ended) = (true, false);
    while open || !ended {
        // when it has ended, only what is there already
        let left = match end.saturating_duration_since(Instant::now()) {
            _ if ended => Duration::ZERO,
            Duration::ZERO => return Err(ErrorKind::TimedOut.into()),
            left => left,
        };
        let left = Timespec::try_from(left).map_err(io::Error::other)?;
        let mut on = [
            PollFd::new(&process, PollFlags::IN),
            PollFd::new(&*from, PollFlags::IN),
        ];
        let on = &mut on[..if open { 2 } else { 1 }];
        match poll(on, Some(&left)) {
            Err(Errno::INTR) => continue, // with the time that is left, not all of it again
            done => done?,
        };
        let text = on.get(1).is_some_and(|pipe| !pipe.revents().is_empty());
        if ended && (!text || said.len() == MOST) {
            break;
        }
        ended = !on[0].revents().is_empty();
        if text {
            let n = from.read(&mut piece)?;
            open = n > 0;
            said.extend(&piece[..n.min(MOST - said.len())]);
        }
    }
    Ok(())
}
