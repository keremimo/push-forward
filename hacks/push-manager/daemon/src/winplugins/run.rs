//! Starts programs of Wine as user ableton. Live's plugins use the same Wine server: it is never ended,
//! and nothing that it needs.

use crate::log;
use crate::run::{Run, RunError, Stop, User};
use rustix::process::{Pid, Signal, kill_process, setpriority_process};
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

/// Of the user. Wine keeps nothing there.
const HOME: &str = "/data";
/// Push's own X server.
const DISPLAY: &str = ":0";
/// Marks all that one run has started.
const JOB: &str = "PUSH_HACK_JOB";
/// Between two looks for programs that others need too.
const LOOK: Duration = Duration::from_secs(1);
const TWICE: Duration = Duration::from_millis(500);

/// One Wine, with one Windows drive.
#[derive(Clone, Debug, PartialEq)]
pub struct Wine {
    pub runtime: PathBuf,
    pub prefix: PathBuf,
}

impl Wine {
    pub fn program(&self) -> PathBuf {
        self.runtime.join("bin/wine")
    }

    /// The one place for these.
    fn environment(&self) -> Vec<(&'static str, OsString)> {
        let bin = self.runtime.join("bin");
        let mut path = bin.clone().into_os_string();
        path.push(":/usr/local/bin:/usr/bin:/bin");
        vec![
            ("HOME", HOME.into()),
            ("PATH", path),
            ("WINEPREFIX", self.prefix.clone().into()),
            ("WINELOADER", self.program().into()),
            ("WINESERVER", bin.join("wineserver").into()),
            ("WINEDLLPATH", self.runtime.join("yabridge").into()),
            ("LD_LIBRARY_PATH", self.runtime.join("lib64").into()),
            ("WINEARCH", "win64".into()),
            ("WINEDEBUG", "-all".into()),
            (
                "WINEDLLOVERRIDES",
                "mscoree,mshtml=;winemenubuilder.exe=d".into(),
            ),
        ]
    }

    /// yabridge-host.exe: yabridge starts it from Live, for each plugin. It has all in itself, no other
    /// file can be missing, and it writes no log.
    pub fn host_script(&self) -> String {
        self.script(Some(DISPLAY))
    }

    /// `display` None: it has the one of the program that starts it.
    pub fn script(&self, display: Option<&str>) -> String {
        let mut text = String::from("#!/bin/sh\n# Made by Push Manager\n");
        text.push_str("unset LD_PRELOAD PYTHONHOME PYTHONPATH\n");
        let quoted = |value: &OsStr| value.to_string_lossy().replace('\'', r"'\''");
        for (name, value) in self.environment() {
            let _ = writeln!(text, "export {name}='{}'", quoted(&value));
        }
        let program = self.runtime.join("yabridge/yabridge-host.exe.so");
        if let Some(display) = display {
            let _ = writeln!(text, "export DISPLAY={display}");
        }
        let _ = writeln!(
            text,
            "exec '{}' '{}' \"$@\"",
            quoted(self.program().as_os_str()),
            quoted(program.as_os_str())
        );
        text
    }
}

/// For tests to play.
pub trait Runner: Send + Sync {
    /// `wine` with these arguments. `display`: it may open windows. Gives its output.
    fn run(
        &self,
        wine: &Wine,
        limit: Duration,
        display: bool,
        args: &[&OsStr],
        stop: &Stop,
    ) -> Result<Vec<u8>, RunError>;

    /// Until all programs of this drive have ended by themselves, and the server with them.
    fn rest(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Result<(), RunError>;
}

/// The real ones.
pub struct Programs {
    /// None: ableton
    pub user: Option<User>,
    /// Times all limits. 1, but more where a test is slow.
    pub slow: u32,
}

impl Programs {
    fn with(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Run {
        let mut run = Run::helper(limit * self.slow);
        run.user = self.user.clone();
        run.stop = stop.clone();
        run.alone = true;
        let all = wine.environment().into_iter();
        run.environment = all.map(|(name, value)| (name.into(), value)).collect();
        run
    }
}

impl Runner for Programs {
    fn run(
        &self,
        wine: &Wine,
        limit: Duration,
        display: bool,
        args: &[&OsStr],
        stop: &Stop,
    ) -> Result<Vec<u8>, RunError> {
        let mut run = self.with(wine, limit, stop);
        if display {
            run.environment.push(("DISPLAY".into(), DISPLAY.into()));
        }
        let program = wine.program();
        run_beside(run, display, &[&[program.as_os_str()], args].concat())
    }

    fn rest(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Result<(), RunError> {
        // -w only waits
        let server = wine.runtime.join("bin/wineserver");
        let run = self.with(wine, limit, stop);
        run.go(&[server.as_ref(), "-w".as_ref()]).map(drop)
    }
}

/// A program that starts Wine, or that loads a plugin through yabridge. It can be the first to start the
/// server that plugins in Live use after that. `shared`: they can use it while this still runs.
pub fn run_beside(mut run: Run, shared: bool, args: &[&OsStr]) -> Result<Vec<u8>, RunError> {
    let job = crate::plugins::disk::new_name("job-");
    run.environment.push((JOB.into(), job.clone().into()));
    run.alone = true;
    let done = thread::scope(|all| {
        let (over, ends) = channel::<()>();
        if shared {
            all.spawn(|| {
                let ends = ends;
                while ends.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                    lift(&job);
                }
            });
        }
        let done = run.go(args);
        drop(over);
        done
    });
    // also when all went well: what an installer left behind could still write
    if end(&job) {
        thread::sleep(TWICE);
        end(&job);
    }
    lift(&job);
    done
}

/// Command line and environment of a process: a program that this job has brought. Not one of Wine's
/// own: Live's plugins can use those by now.
pub fn ours(cmdline: &[u8], environ: &[u8], job: &str) -> bool {
    if !of_job(environ, job) {
        return false;
    }
    // Wine puts the Windows command line there. Before that it is the one of `wine`
    let path = cmdline
        .split(|b| *b == 0)
        .find(|arg| matches!(arg, [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic()));
    let Some(path) = path else { return false };
    let path = String::from_utf8_lossy(path).to_ascii_lowercase();
    let path = path.replace('/', "\\");
    let Some(own) = path.strip_prefix("c:\\windows\\") else {
        return true;
    };
    // installers unpack there too
    let program = own.split(".exe").next().unwrap_or_default();
    own.starts_with("temp\\") || program.ends_with("\\msiexec")
}

fn of_job(environ: &[u8], job: &str) -> bool {
    let mark = format!("{JOB}={job}");
    environ
        .split(|b| *b == 0)
        .any(|pair| pair == mark.as_bytes())
}

/// Processes of this job: number, and if it is `ours`.
fn all(job: &str) -> Vec<(Pid, bool)> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let number = entry.file_name();
        let number = number.to_str().and_then(|n| n.parse().ok());
        let Some(number) = number.and_then(Pid::from_raw) else {
            continue;
        };
        let read = |name: &str| fs::read(entry.path().join(name)).unwrap_or_default();
        let environ = read("environ");
        if of_job(&environ, job) {
            found.push((number, ours(&read("cmdline"), &environ, job)));
        }
    }
    found
}

/// Kills `ours`. true: there was one.
fn end(job: &str) -> bool {
    let mut any = false;
    for (number, _) in all(job).into_iter().filter(|(_, ours)| *ours) {
        any = true;
        if let Err(e) = kill_process(number, Signal::KILL) {
            log::line(&format!("wine: {}: {e}", number.as_raw_nonzero()));
        }
    }
    any
}

/// Wine's own programs, the server above all, serve the plugins in Live too: so not at our nice 19.
/// Each thread has its own.
fn lift(job: &str) {
    for (number, _) in all(job).into_iter().filter(|(_, ours)| !*ours) {
        let threads = Path::new("/proc").join(number.to_string()).join("task");
        for thread in fs::read_dir(threads).into_iter().flatten().flatten() {
            let thread = thread.file_name();
            let thread = thread.to_str().and_then(|n| n.parse().ok());
            if let Some(thread) = thread.and_then(Pid::from_raw) {
                let _ = setpriority_process(Some(thread), 0);
            }
        }
    }
}
