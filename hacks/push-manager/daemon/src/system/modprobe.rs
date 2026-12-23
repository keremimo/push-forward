//! modprobe, with a time limit. Loading a module can hang in the kernel.

use super::refused;
use crate::log;
use crate::web::Refused;
use axum::http::StatusCode;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{Pid, Signal, kill_process_group};
use std::io::{self, PipeReader, Read};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tokio::sync::oneshot::Sender;

const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });
/// Of what it says. More is thrown away.
const MOST: usize = 64 << 10;

/// Answers with all that it said if it fails. Comes back when the program has ended, also when it
/// was answered for long before: SIGKILL waits for the kernel too.
pub fn run(program: &Path, args: &[&str], say: Sender<Result<(), Refused>>) {
    let (mut child, mut from) = match start(program, args) {
        Ok(begun) => begun,
        Err(e) => {
            let _ = say.send(Err(refused("modprobe".as_ref(), &e)));
            return;
        }
    };
    let end = Instant::now() + LIMIT;
    let mut said = Vec::new();
    let why = match listen(&mut from, &mut said, end).and_then(|()| wait(&mut child, end)) {
        Ok(status) if status.success() => None,
        Ok(status) => Some(status.to_string()),
        Err(e) => {
            // with all that it started. its number is still taken: nobody has waited for it
            let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
            Some(match e.kind() {
                io::ErrorKind::TimedOut => format!("stopped after {} s", LIMIT.as_secs()),
                _ => e.to_string(),
            })
        }
    };
    let answer = why.map_or(Ok(()), |why| {
        log::line(&format!("modprobe {}: {why}", args.join(" ")));
        let text = format!("{}modprobe: {why}", String::from_utf8_lossy(&said));
        Err(Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text))
    });
    let _ = say.send(answer);
    let _ = child.wait();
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

/// Until nobody can write any more.
fn listen(from: &mut PipeReader, said: &mut Vec<u8>, end: Instant) -> io::Result<()> {
    let mut piece = [0; 4096];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into()); // also when it never stops talking
        }
        let left = Timespec::try_from(left).map_err(io::Error::other)?;
        match poll(&mut [PollFd::new(&*from, PollFlags::IN)], Some(&left)) {
            Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
        let n = from.read(&mut piece)?;
        if n == 0 {
            return Ok(());
        }
        said.extend(&piece[..n.min(MOST - said.len())]);
    }
}

fn wait(child: &mut Child, end: Instant) -> io::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        sleep(Duration::from_millis(2)); // it has closed its output: about to end
    }
}
