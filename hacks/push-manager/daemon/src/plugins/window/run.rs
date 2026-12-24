//! One window from its start to its end: Xvnc and the plugin's program, both as user ableton. This
//! thread is their parent. They end with it, see `be_small` in window/src/window.rs.

use super::screen::{Programs, ready};
use super::{Phase, Windows};
use crate::log;
use crate::plugins::disk::path_in;
use crate::plugins::store::Store;
use crate::run::User;
use rustix::param::page_size;
use rustix::process::{Pid, Signal, geteuid, kill_process_group};
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, chown};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

/// Step, bytes done, bytes in all. 0: not known.
pub type Report<'a> = dyn Fn(&str, u64, u64) + 'a;

/// Bytes: the window ends above it. And what must be free before it opens.
const MEMORY: u64 = 800 << 20;
const FREE: u64 = 1000 << 20;
/// From the start to its window. A big plugin reads much.
const OPEN: Duration = Duration::from_secs(60);
const SCREEN: Duration = Duration::from_secs(10);
/// Without a sign of life.
const FROZEN: Duration = Duration::from_secs(20);
/// Without a page.
const ALONE: Duration = Duration::from_secs(30);
/// Without input, in seconds. Xvnc looks itself.
const IDLE: &str = "900";
const LOOK: Duration = Duration::from_secs(1);
/// Of its error text, for the log.
const TAIL: usize = 2000;

enum News {
    Line(String),
    /// Its output has ended.
    Over,
}

/// Ends its whole group when dropped.
struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        // nobody has waited for it: the number is still its own
        let _ = kill_process_group(Pid::from_child(&self.0), Signal::KILL);
        let _ = self.0.wait();
    }
}

impl Program {
    /// Resident bytes. Memory of libraries counts twice, that is fine.
    fn memory(&self) -> u64 {
        let text = fs::read_to_string(format!("/proc/{}/statm", self.0.id()));
        let text = text.unwrap_or_default();
        let pages = text.split(' ').nth(1).and_then(|n| n.parse::<u64>().ok());
        pages.unwrap_or(0) * page_size() as u64
    }
}

/// Err: for the user. Empty: it was closed.
pub fn window(all: &Windows, store: &Store, number: u64) -> Result<(), String> {
    let Some((stop, plugin)) = all.with(number, |s| (s.stop.clone(), s.plugin.clone())) else {
        return Ok(());
    };
    let app = &all.owner.app;
    let ends = stop.clone();
    let _end = app.at_end(move || ends.stop());
    let report = |step: &str, done, total| {
        all.with(number, |s| {
            if s.step != step {
                s.step = step.into();
            }
            (s.done, s.total) = (done, total);
        });
    };
    let programs = ready(store, &app.link, &stop, &report)?;
    if available().is_some_and(|free| free < FREE) {
        return Err("The Push has not enough free memory for a window now.".into());
    }
    report("Opening the window", 0, 0);
    let bundle = PathBuf::from(path_in(&store.vst3, &plugin));
    let opened = Opened::new(all, number, &programs, &bundle)?;
    let alive = opened.alive(all, number, &stop);
    let Opened { said, .. } = opened; // both have ended now
    if alive.is_err() {
        let said = said
            .lock()
            .map(|s| String::from_utf8_lossy(&s).into_owned());
        for line in said.unwrap_or_default().lines().rev().take(5) {
            log::line(&format!("window: {plugin}: {line}"));
        }
    }
    alive
}

struct Opened {
    // in this order they end
    program: Program,
    screen: Program,
    news: Receiver<News>,
    said: Said,
    socket: PathBuf,
}

type Said = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

impl Opened {
    fn new(
        all: &Windows,
        number: u64,
        programs: &Programs,
        bundle: &Path,
    ) -> Result<Opened, String> {
        let user = User::find("ableton").map_err(|e| e.to_string())?;
        let place = programs.home.join("run");
        let cookie = room(&place, &user).map_err(|e| format!("{}: {e}", place.display()))?;
        let socket = place.join("vnc.sock");
        let start = |command: &mut Command| {
            command.current_dir("/").process_group(0);
            command
                .env("XAUTHORITY", &cookie)
                .env("LP_NUM_THREADS", "1");
            if user.uid != geteuid().as_raw() {
                command.uid(user.uid).gid(user.gid); // drops the other groups too
            }
            let child = command
                .stderr(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn();
            child
                .map(Program)
                .map_err(|e| format!("The window cannot start: {e}"))
        };
        let environment = environment(all.live.number(), &user);
        let said = Said::default();

        let mut command = Command::new(&programs.ours);
        command
            .env_clear()
            .envs(environment.iter().map(|(k, v)| (k, v)))
            .env("LD_LIBRARY_PATH", programs.xvnc.join("lib"))
            .env("LIBGL_DRIVERS_PATH", &programs.xvnc)
            .arg("--run")
            .arg(programs.xvnc.join("Xvnc"))
            .args(["-displayfd", "1", "-auth"])
            .arg(&cookie)
            .args([
                "-geometry",
                "800x600",
                "-depth",
                "24",
                "-rfbport",
                "-1",
                "-rfbunixpath",
            ])
            .arg(&socket)
            .args([
                "-SecurityTypes",
                "None",
                "-nolisten",
                "tcp",
                "-rendernode",
                "",
            ])
            .args(["-MaxIdleTime", IDLE, "-xkbdir", "/usr/share/X11/xkb"])
            .stdin(Stdio::null());
        let mut screen = start(&mut command)?;
        let (send, news) = channel();
        listen(&mut screen.0, send, &said)?;
        let display = match news.recv_timeout(SCREEN) {
            Ok(News::Line(line)) if line.trim().parse::<u32>().is_ok() => line,
            _ => {
                drop(screen);
                thread::sleep(Duration::from_millis(100)); // its last words
                return Err(no_screen(&said));
            }
        };

        // its wrapper for the link has the path of the real one
        let link = Linked::read(bundle, all.live.number());
        let mut command = Command::new(&programs.ours);
        command
            .env_clear()
            .envs(environment.iter().map(|(k, v)| (k, v)))
            .env("DISPLAY", format!(":{}", display.trim()))
            .stdin(Stdio::piped());
        match &link {
            Some(link) => command.arg(&link.real),
            None => command.arg(bundle),
        };
        if let Some(socket) = link.as_ref().and_then(|link| link.socket.as_ref()) {
            command.arg("--link").arg(socket);
        }
        let mut program = start(&mut command)?;
        let (send, news) = channel();
        listen(&mut program.0, send, &said)?;
        let devices = link.map_or(0, |link| link.devices);
        let input = program.0.stdin.take();
        all.with(number, |s| (s.devices, s.input) = (devices, input));
        Ok(Opened {
            program,
            screen,
            news,
            said,
            socket,
        })
    }

    /// Until one of them ends or must end.
    fn alive(&self, all: &Windows, number: u64, stop: &crate::run::Stop) -> Result<(), String> {
        let begun = Instant::now();
        let (mut open, mut last) = (false, Instant::now());
        loop {
            if stop.stopped() {
                return Ok(());
            }
            match self.news.recv_timeout(if open { LOOK } else { LOOK / 5 }) {
                Ok(News::Line(line)) => {
                    last = Instant::now();
                    let mut words = line.split(' ');
                    match words.next() {
                        Some("open") => {
                            let mut size =
                                || words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                            let size = (size(), size());
                            open = true;
                            all.with(number, |s| {
                                (s.phase, s.size) = (Phase::Open, size);
                                s.socket = Some(self.socket.clone());
                                s.alone = Some(Instant::now());
                            });
                        }
                        Some("manual") => _ = all.with(number, |s| s.manual = true),
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Ok(News::Over) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.why(open));
                }
            }
            if !open && begun.elapsed() > OPEN {
                return Err("The plugin did not open its window in time.".into());
            }
            if open && last.elapsed() > FROZEN {
                return Err("The plugin does not answer any more. Live is not affected.".into());
            }
            if self.program.memory() + self.screen.memory() > MEMORY {
                let why = "The plugin needed too much memory, so its window was closed.";
                return Err(format!("{why} Live is not affected."));
            }
            let alone = all.with(number, |s| s.alone.is_some_and(|t| t.elapsed() > ALONE));
            if alone.unwrap_or(true) {
                return Err("The window was closed because no page showed it.".into());
            }
        }
    }

    /// The plugin's program has ended.
    fn why(&self, open: bool) -> String {
        // Xvnc ends first when nobody touches it. A moment, for its own end to be seen
        thread::sleep(Duration::from_millis(200));
        let state = fs::read_to_string(format!("/proc/{}/stat", self.screen.0.id()));
        let gone = state.is_ok_and(|s| s.rsplit(')').next().is_some_and(|s| s.starts_with(" Z")));
        if gone && open {
            return "The window was closed: nobody used it for 15 minutes.".into();
        }
        if open {
            return "The plugin has stopped. Live is not affected.".into();
        }
        let said = self
            .said
            .lock()
            .map(|s| String::from_utf8_lossy(&s).into_owned());
        let said = said.unwrap_or_default();
        let last = said.lines().last().unwrap_or("it stopped");
        format!("The plugin cannot show its window: {last}. Live is not affected.")
    }
}

/// Lines of its output, and the end of its error text.
fn listen(child: &mut Child, send: Sender<News>, said: &Said) -> Result<(), String> {
    let (Some(out), Some(mut errors)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("no pipes".into());
    };
    let said = said.clone();
    let lines = move || {
        for line in BufReader::new(out.take(1 << 30))
            .lines()
            .map_while(Result::ok)
        {
            if send.send(News::Line(line)).is_err() {
                return;
            }
        }
        let _ = send.send(News::Over);
    };
    let tail = move || {
        let mut piece = [0; 4096];
        while let Ok(n @ 1..) = errors.read(&mut piece) {
            let Ok(mut said) = said.lock() else { return };
            said.extend(&piece[..n]);
            let old = said.len().saturating_sub(TAIL);
            said.drain(..old);
        }
    };
    let begun = thread::Builder::new()
        .spawn(lines)
        .and_then(|_| thread::Builder::new().spawn(tail));
    begun.map(|_| ()).map_err(|e| e.to_string())
}

fn no_screen(said: &Said) -> String {
    let said = said
        .lock()
        .map(|s| String::from_utf8_lossy(&s).into_owned());
    let said = said.unwrap_or_default();
    // the loader: "Xvnc: error while loading shared libraries: libpam.so.0: cannot open ..."
    let missing = said
        .lines()
        .find_map(|l| l.split_once("shared libraries: "));
    match missing.and_then(|(_, rest)| rest.split(':').next()) {
        Some(library) => format!("The screen program does not start: this Push has no {library}."),
        None => {
            let last = said.lines().last().unwrap_or("no reason given");
            format!("The screen program does not start: {last}")
        }
    }
}

/// An empty folder for `user` alone, with the key of the screen in it. Gives the path of the key.
fn room(place: &Path, user: &User) -> io::Result<PathBuf> {
    match fs::remove_dir_all(place) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    DirBuilder::new().mode(0o700).create(place)?;
    let path = place.join("key");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    // family "any", no address, any number
    let mut key = vec![0xff, 0xff, 0, 0, 0, 0];
    for part in [&b"MIT-MAGIC-COOKIE-1"[..], &super::random::<16>()] {
        key.extend((part.len() as u16).to_be_bytes());
        key.extend(part);
    }
    file.write_all(&key)?;
    if user.uid != geteuid().as_raw() {
        chown(&path, Some(user.uid), Some(user.gid))?;
        chown(place, Some(user.uid), Some(user.gid))?;
    }
    Ok(path)
}

/// A licence must land where the plugin in Live looks. So the same home as Live, and its other
/// places for settings.
fn environment(live: Option<u32>, user: &User) -> Vec<(OsString, OsString)> {
    let mut all: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into()),
        ("USER".into(), user.name.clone().into()),
        ("LOGNAME".into(), user.name.clone().into()),
    ];
    let of_live = live.and_then(|n| fs::read(format!("/proc/{n}/environ")).ok());
    for pair in of_live.unwrap_or_default().split(|b| *b == 0) {
        let Some(at) = pair.iter().position(|b| *b == b'=') else {
            continue;
        };
        let (name, value) = (&pair[..at], &pair[at + 1..]);
        if name == b"HOME" || name == b"LANG" || name.starts_with(b"XDG_") {
            all.push((
                OsString::from_vec(name.into()),
                OsString::from_vec(value.into()),
            ));
        }
    }
    if !all.iter().any(|(name, _)| name == "HOME") {
        all.push(("HOME".into(), user.home.clone().into()));
    }
    all
}

/// Bytes that programs can still get. None: cannot be read.
fn available() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    Some(line.trim().split(' ').next()?.parse::<u64>().ok()? << 10)
}

/// Our wrapper stands in front of the plugin in Live: link.txt in it names the real one and the
/// folder of the sockets, link-<number of Live>-<device>.sock.
struct Linked {
    real: PathBuf,
    /// Of the first device in the Set. None: it is in no Set now.
    socket: Option<PathBuf>,
    devices: usize,
}

impl Linked {
    fn read(bundle: &Path, live: Option<u32>) -> Option<Linked> {
        let mut text = String::new();
        let file = File::open(bundle.join("Contents/x86_64-linux/link.txt")).ok()?;
        file.take(8192).read_to_string(&mut text).ok()?;
        let mut lines = text.lines().filter(|l| l.starts_with('/'));
        let (real, folder) = (Path::new(lines.next()?), Path::new(lines.next()?));
        // X.vst3/Contents/x86_64-linux/X.so
        let real = real.ancestors().nth(3)?.into();
        let start = live.map(|n| format!("link-{n}-"));
        let device = |name: &str| -> Option<u32> {
            name.strip_prefix(start.as_ref()?)?
                .strip_suffix(".sock")?
                .parse()
                .ok()
        };
        let all = fs::read_dir(folder).into_iter().flatten().flatten();
        let all = all.filter_map(|e| Some((device(e.file_name().to_str()?)?, e.path())));
        let all: Vec<_> = all.collect();
        Some(Linked {
            real,
            devices: all.len(),
            socket: all.into_iter().min().map(|(_, path)| path),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wrapper_names_the_real_one_and_the_first_device() {
        let top = std::env::temp_dir().join(format!("window-link-{}", std::process::id()));
        let bundle = top.join("A.vst3");
        let inner = bundle.join("Contents/x86_64-linux");
        fs::create_dir_all(&inner).unwrap();
        assert!(Linked::read(&bundle, Some(7)).is_none());
        fs::write(
            inner.join("link.txt"),
            format!("/real/A.vst3/Contents/x86_64-linux/A.so\n{}\n", top.display()),
        )
        .unwrap();
        for name in [
            "link-7-10.sock",
            "link-7-2.sock",
            "link-77-0.sock",
            "link-7-x.sock",
        ] {
            fs::write(top.join(name), "").unwrap();
        }
        let link = Linked::read(&bundle, Some(7)).unwrap();
        assert_eq!(link.real, Path::new("/real/A.vst3"));
        assert_eq!(link.devices, 2);
        assert_eq!(link.socket.unwrap(), top.join("link-7-2.sock"));
        assert!(Linked::read(&bundle, None).unwrap().socket.is_none());
        fs::remove_dir_all(&top).unwrap();
    }
}
