//! Push Manager is two processes of one program. The service script starts this one, the watcher: it opens
//! port 7701, starts the worker, and sleeps until the worker ends or somebody stops us. The worker does
//! all the work (web.rs). If it ends, Live has its buttons and its screen back at once, and a new one
//! starts. While Live is stopped, a third process looks after it: live/guard.rs. That one does not need us.
//!
//! One thread, no timer while all is well. The kernel tells the worker when we die, so it never stays
//! alone.

use crate::flags::{self, WORKER};
use crate::front::Front;
use crate::link::Hello;
use crate::log;
use crate::web::HELD;
use axum::Router;
use rustix::fs::OFlags;
use rustix::io::fcntl_dupfd_cloexec;
use rustix::process::{Pid, Signal, getppid, kill_process, set_parent_process_death_signal};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::future::poll_fn;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::signal::unix::{Signal as Comes, SignalKind, signal};
use tokio::time::timeout;

/// So many ends in this time: it makes no sense any more.
const ENDS: usize = 5;
const WITHIN: Duration = Duration::from_secs(600);
/// Before the next start.
const PAUSE: Duration = Duration::from_secs(1);
/// The same when the worker before still has our files, because a drive hangs. The last one: from then on.
const HELD_PAUSE: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];
/// Lines about it, after the first ones.
const TOLD: Duration = Duration::from_secs(3600);
/// For the worker to end when it was asked to. It needs 1 s. The updater waits 8 s for us.
const END_WAIT: Duration = Duration::from_secs(3);

/// What the tests change.
struct Watch {
    /// Makes the worker, without its input and output.
    command: Box<dyn Fn() -> Command>,
    settings: Value,
    display: PathBuf,
    pause: Duration,
    held: [Duration; 3],
}

/// Push Manager. Gives its exit code.
pub fn main(config: &Path, port: u16) -> i32 {
    log::set_name("");
    let settings = match flags::settings(config, port) {
        Ok(settings) => settings,
        Err(e) => {
            log::line(&e);
            return 1;
        }
    };
    let port = settings["front"]["port"].as_u64().unwrap_or_default() as u16;
    let door = match open(port) {
        Ok(door) => door,
        Err(e) => {
            log::line(&format!("server error: port {port}: {e}"));
            return 1;
        }
    };
    let display = settings["hello"]["plugins"]["push_display"].as_str();
    let watch = Watch {
        display: display.unwrap_or_default().into(),
        command: Box::new(|| {
            // right also when an update has replaced the file
            let mut command = Command::new("/proc/self/exe");
            command.arg0("pm-parts").arg(WORKER).current_dir("/");
            command.env_clear().env("PATH", flags::path());
            command
        }),
        settings,
        pause: PAUSE,
        held: HELD_PAUSE,
    };
    let done = watch.run(&door);
    close(&door);
    done.unwrap_or_else(|e| {
        log::line(&format!("ends: {e}"));
        1
    })
}

/// For IPv6 too: a Mac finds push.local so.
fn open(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).or_else(|e| match e.kind() {
        ErrorKind::AddrInUse | ErrorKind::PermissionDenied => Err(e),
        _ => TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)), // no IPv6 here
    })
}

/// For the next Push Manager, now. A worker that hangs in the kernel keeps its copy of it for long.
fn close(door: &TcpListener) {
    let _ = rustix::net::shutdown(door, rustix::net::Shutdown::Both);
}

impl Watch {
    fn run(&self, door: &TcpListener) -> io::Result<i32> {
        door.set_nonblocking(true)?;
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = runtime.enable_all().build()?;
        let _in = runtime.enter();
        let mut term = signal(SignalKind::terminate())?;
        let mut child = signal(SignalKind::child())?;
        let (mut again, mut freed) = (false, false);
        let mut ends = VecDeque::new();
        let (mut held, mut told) = (0, None::<Instant>);
        loop {
            let end = match self.start(door, again, freed) {
                Ok(worker) => self.watch(worker, door, &runtime, &mut term, &mut child)?,
                Err(e) => End::Of(format!("cannot start: {e}"), None),
            };
            let (why, code) = match end {
                End::Stopped => {
                    free_screen(&self.display);
                    return Ok(0);
                }
                End::Of(why, code) => (why, code),
            };
            let pause = if code == Some(HELD) {
                let pause = self.held[held.min(self.held.len() - 1)];
                held += 1;
                if held <= self.held.len() || told.is_none_or(|t| t.elapsed() >= TOLD) {
                    told = Some(Instant::now());
                    log::line(&format!(
                        "the Push Manager before this one still runs, a drive may hang. Next try in {pause:?}"
                    ));
                }
                pause
            } else {
                // first of all, before any line
                freed = free_screen(&self.display);
                (again, held) = (true, 0);
                let now = Instant::now();
                ends.push_back(now);
                ends.retain(|t| now.duration_since(*t) <= WITHIN);
                if ends.len() >= ENDS {
                    log::line(&format!(
                        "{why}. End {ENDS} in 10 minutes: Push Manager stops. Restart the Push."
                    ));
                    return Ok(1);
                }
                log::line(&format!("{why}. Next start in {:?}", self.pause));
                self.pause
            };
            if runtime.block_on(timeout(pause, term.recv())).is_ok() {
                return Ok(0);
            }
        }
    }

    fn start(&self, door: &TcpListener, again: bool, freed: bool) -> io::Result<Child> {
        let mut settings = self.settings.clone();
        settings["watcher"] = json!(std::process::id());
        settings["hello"]["again"] = json!(again);
        settings["hello"]["freed"] = json!(freed);
        let mut command = (self.command)();
        command.stdin(Stdio::piped());
        command.stdout(door.as_fd().try_clone_to_owned()?); // see `worker`
        let mut worker = command.spawn()?;
        if let Some(mut to) = worker.stdin.take() {
            let _ = to.write_all(settings.to_string().as_bytes()); // Err: it has ended, `watch` sees it
        }
        Ok(worker)
    }

    /// Until it ends, or we have to.
    fn watch(
        &self,
        mut worker: Child,
        door: &TcpListener,
        runtime: &Runtime,
        term: &mut Comes,
        child: &mut Comes,
    ) -> io::Result<End> {
        let ended = loop {
            if let Some(how) = worker.try_wait()? {
                break Some(how);
            }
            let stop = runtime.block_on(poll_fn(|cx| {
                if term.poll_recv(cx).is_ready() {
                    return Poll::Ready(true);
                }
                child.poll_recv(cx).map(|_| false)
            }));
            if stop {
                break None;
            }
        };
        if let Some(how) = ended {
            return Ok(End::Of(format!("the worker has ended ({how})"), how.code()));
        }
        close(door); // first: `restart` of the service script starts the next one after 1 s
        if let Some(number) = Pid::from_raw(worker.id() as i32) {
            let _ = kill_process(number, Signal::TERM);
        }
        let end = Instant::now() + END_WAIT;
        while worker.try_wait()?.is_none() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                log::line("the worker does not end, so it is killed");
                worker.kill()?;
                // not `wait`: a drive that hangs can hold it in the kernel
                let _ = runtime.block_on(timeout(PAUSE, child.recv()));
                break;
            }
            let _ = runtime.block_on(timeout(left, child.recv()));
        }
        Ok(End::Stopped)
    }
}

enum End {
    /// Why, and its exit code.
    Of(String, Option<i32>),
    /// Somebody stopped us.
    Stopped,
}

/// The worker: settings from standard input, port 7701 at standard output.
pub fn worker(routes: impl FnOnce(std::sync::Arc<crate::web::App>) -> Router) -> io::Error {
    log::set_name("");
    match settled() {
        Ok((hello, front, door)) => crate::web::alone(hello, front, door, routes),
        Err(e) => e,
    }
}

fn settled() -> io::Result<(Hello, Front, TcpListener)> {
    let bad = |what: &str| io::Error::other(format!("only Push Manager starts this: {what}"));
    // the kernel says it when the watcher dies, and before: we see it here
    set_parent_process_death_signal(Some(Signal::TERM))?;
    let mut text = Vec::new();
    io::stdin().read_to_end(&mut text)?;
    let all: Value = serde_json::from_slice(&text)?;
    let parent = getppid().map(|p| i64::from(p.as_raw_nonzero().get()));
    if parent.is_none() || all["watcher"].as_i64() != parent {
        return Err(bad("the watcher is gone"));
    }
    let hello = Hello::read(&all["hello"]).map_err(bad)?;
    let front = Front {
        version: all["front"]["version"].as_str().unwrap_or_default().into(),
        port: all["front"]["port"].as_u64().unwrap_or_default() as u16,
    };
    let door: OwnedFd = fcntl_dupfd_cloexec(io::stdout(), 3)?;
    let nothing = File::options().read(true).write(true).open("/dev/null")?;
    rustix::stdio::dup2_stdin(&nothing)?; // programs that we start must not get them
    rustix::stdio::dup2_stdout(&nothing)?;
    Ok((hello, front, door.into()))
}

/// Buttons and screen to Live, only bytes in files that are there: "off" and no pass list in midiflt, the
/// mode in framebuf. When a worker has ended, and before a quiet start: nothing is mapped or made. true:
/// Live did not have the buttons.
pub fn free_screen(display: &Path) -> bool {
    // the numbers are those of core/display/shm.go and push-shm
    let had = clear(&display.join("midiflt"), 0x4d46_4c54, 4, 12);
    clear(&display.join("framebuf"), 0x5055_5348, 8, 4);
    had
}

/// Was the first byte set?
fn clear(path: &Path, magic: u32, at: u64, n: usize) -> bool {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
    let Ok(file) = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(flags)
        .open(path)
    else {
        return false; // never used
    };
    let mut head = [0; 4];
    if file.read_exact_at(&mut head, 0).is_err() || u32::from_le_bytes(head) != magic {
        return false;
    }
    let mut first = [0];
    let _ = file.read_exact_at(&mut first, at);
    if let Err(e) = file.write_all_at(&vec![0; n], at) {
        log::line(&format!("{}: {e}", path.display()));
    }
    first[0] != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::{Folder, until};
    use std::fs;
    use std::thread;

    /// A shell is the worker. `DIR/n`: how often it has begun.
    fn watch(script: &str, folder: &Folder) -> (Watch, TcpListener) {
        let dir = folder.0.clone();
        let script = format!("cat >$DIR/settings; echo >>$DIR/n; {script}");
        let command = Box::new(move || {
            let mut command = Command::new("sh");
            command.arg("-c").arg(&script).env("DIR", &dir);
            command
        });
        let short = Duration::from_millis(20);
        let watch = Watch {
            command,
            settings: json!({"hello": {}}),
            display: folder.0.clone(),
            pause: short,
            held: [short; 3],
        };
        (watch, TcpListener::bind("127.0.0.1:0").unwrap())
    }

    fn begun(folder: &Folder) -> usize {
        fs::read(folder.0.join("n")).map_or(0, |n| n.len())
    }

    fn settings(folder: &Folder) -> Value {
        serde_json::from_slice(&fs::read(folder.0.join("settings")).unwrap()).unwrap()
    }

    #[test]
    fn five_ends_are_enough_and_the_screen_is_free_after_each() {
        let folder = Folder::new();
        let filter = folder.0.join("midiflt");
        let on = [&0x4d46_4c54u32.to_le_bytes()[..], &[1; 12]].concat();
        fs::write(&filter, &on).unwrap();
        let frame = [&0x5055_5348u32.to_le_bytes()[..], &[7; 12]].concat();
        fs::write(folder.0.join("framebuf"), &frame).unwrap();
        let (watch, door) = watch("exit 1", &folder);
        assert_eq!(watch.run(&door).unwrap(), 1);
        assert_eq!(begun(&folder), ENDS);
        let last = settings(&folder);
        assert_eq!(last["hello"], json!({"again": true, "freed": false})); // only once
        assert_eq!(last["watcher"], std::process::id());
        let now = fs::read(&filter).unwrap();
        assert_eq!((&now[..4], &now[4..]), (&on[..4], &[0; 12][..]));
        let now = fs::read(folder.0.join("framebuf")).unwrap();
        assert_eq!(&now[4..], &[7, 7, 7, 7, 0, 0, 0, 0, 7, 7, 7, 7][..]);
        // somebody else's file, a link, nothing there: not touched
        fs::write(&filter, [9; 16]).unwrap();
        assert!(!free_screen(&folder.0));
        assert_eq!(fs::read(&filter).unwrap(), [9; 16]);
        fs::write(&filter, &on).unwrap();
        assert!(free_screen(&folder.0));
    }

    #[test]
    fn a_worker_that_waits_for_the_one_before_does_not_count() {
        let folder = Folder::new();
        let (watch, door) = watch("[ $(wc -l <$DIR/n) -gt 8 ] || exit 3; exit 1", &folder);
        assert_eq!(watch.run(&door).unwrap(), 1);
        assert_eq!(begun(&folder), 8 + ENDS);
    }

    /// In a process of its own: a signal is for all of it.
    #[test]
    fn the_end_and_the_death_of_the_watcher() {
        let deaf = "deaf to it";
        for (signal, how) in [
            (Signal::TERM, "well"),
            (Signal::KILL, "killed"),
            (Signal::TERM, deaf),
        ] {
            let folder = Folder::new();
            let name = "watch::tests::a_watcher_of_its_own";
            let mut watcher = Command::new("/proc/self/exe")
                .args(["--exact", name, "--ignored", "--nocapture"])
                .env("DIR", &folder.0)
                .env("DEAF", if how == deaf { "1" } else { "" })
                .stderr(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            until("it works", || begun(&folder) == 1);
            thread::sleep(Duration::from_millis(100));
            let number = Pid::from_raw(watcher.id() as i32).unwrap();
            kill_process(number, signal).unwrap();
            if signal == Signal::TERM {
                let port = fs::read_to_string(folder.0.join("port")).unwrap();
                let port = port.parse().unwrap();
                let begin = Instant::now();
                until("the port is free", || {
                    TcpListener::bind(("127.0.0.1", port)).is_ok()
                });
                assert!(begin.elapsed() < Duration::from_secs(1), "{how}");
            }
            assert_eq!(watcher.wait().unwrap().success(), signal == Signal::TERM);
            if how != deaf {
                until(how, || folder.0.join("ended").exists());
            }
            assert_eq!(begun(&folder), 1); // no new one
        }
    }

    #[test]
    #[ignore = "another one starts it"]
    fn a_watcher_of_its_own() {
        // python: a shell cannot ask for the signal
        let folder = Folder(std::env::var_os("DIR").unwrap().into());
        let script = r#"exec python3 -c '
import ctypes, os, signal, time
def end(*_):
    if os.environ["DEAF"]: return
    open(os.environ["DIR"] + "/ended", "w"); os._exit(0)
signal.signal(signal.SIGTERM, end)
ctypes.CDLL(None).prctl(1, 15)
while True: time.sleep(1)'"#;
        let (watch, door) = watch(script, &folder);
        let port = door.local_addr().unwrap().port();
        fs::write(folder.0.join("port"), port.to_string()).unwrap();
        assert_eq!(watch.run(&door).unwrap(), 0);
        std::mem::forget(folder);
    }

    #[test]
    fn a_port_that_somebody_has() {
        let door = open(0).unwrap();
        let port = door.local_addr().unwrap().port();
        assert_eq!(open(port).unwrap_err().kind(), ErrorKind::AddrInUse);
    }
}
