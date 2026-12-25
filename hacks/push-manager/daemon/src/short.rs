//! One short run of a program, as our own user, that has a limit. For helpers of user ableton: `run`.

use crate::run::{ends, how};
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// A program that we have just written can be "busy": a child of another thread still has it open to
/// write, until it runs its own program.
pub fn start(command: &mut Command) -> io::Result<std::process::Child> {
    for _ in 0..40 {
        match command.spawn() {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
    command.spawn()
}

/// What a program says, `both`: also its errors. Err: how it ended, and what it said.
pub fn output(
    mut command: Command,
    both: bool,
    limit: Duration,
) -> Result<String, (String, String)> {
    let silent = |e: io::Error| (e.to_string(), String::new());
    let (mut from, to) = io::pipe().map_err(silent)?;
    let errors = match both {
        true => to.try_clone().map_err(silent)?.into(),
        false => Stdio::null(),
    };
    command.stdin(Stdio::null()).stdout(to).stderr(errors);
    let mut child = start(&mut command).map_err(silent)?;
    drop(command); // our end to write
    let (send, said) = mpsc::channel();
    let read = move || {
        let mut text = Vec::new();
        let _ = (&mut from).take(1 << 20).read_to_end(&mut text);
        let _ = send.send(String::from_utf8_lossy(&text).into_owned());
    };
    let reads = thread::Builder::new().spawn(read);
    let ended = match pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
        Ok(process) => ends(&process, limit).unwrap_or(false),
        Err(_) => false,
    };
    if !ended {
        let _ = child.kill();
    }
    let status = child.wait();
    // what it has started can keep the pipe open
    let wait = Duration::from_secs(if reads.is_ok() { 2 } else { 0 });
    let said = said.recv_timeout(wait).unwrap_or_default();
    match status {
        _ if !ended => Err((format!("no answer in {} s", limit.as_secs()), said)),
        Ok(status) if status.success() => Ok(said),
        Ok(status) => Err((how(status), said)),
        Err(e) => Err((e.to_string(), said)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_has_a_limit_and_says_how_it_ended() {
        let sh = |text: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", text]);
            command
        };
        let limit = Duration::from_secs(5);
        assert_eq!(
            output(sh("echo a; echo b >&2"), false, limit).unwrap(),
            "a\n"
        );
        assert_eq!(
            output(sh("echo a; echo b >&2"), true, limit).unwrap(),
            "a\nb\n"
        );
        let (how, said) = output(sh("echo a; exit 3"), true, limit).unwrap_err();
        assert_eq!((&*how, &*said), ("exit status 3", "a\n"));
        let late = output(sh("exec sleep 9"), true, Duration::from_secs(1)).unwrap_err();
        assert_eq!(late.0, "no answer in 1 s");
        assert!(output(Command::new("/none"), true, limit).is_err());
    }
}
