//! One window from its start to its end: Xvnc and the plugin's program, both as user ableton. This
//! thread is their parent. They end with it, see `be_small` in window/src/window.rs.

use super::pace::{Pace, SHARES};
use super::pages::{self, Page, Pages, without_addresses};
use super::registry::Both;
use super::screen::{Programs, ready};
use super::web::Door;
use super::wine::{Crowd, Held, SCREEN as WIDE, Wine};
use super::{Phase, SETUP, Windows, devices};
use crate::log;
use crate::plugins::store::Store;
use crate::plugins::windows::is_windows;
use crate::run::User;
use crate::winplugins::{self, DESKTOP_SIZE, Own};
use rustix::param::page_size;
use rustix::process::{
    Pid, Resource, Rlimit, Signal, geteuid, getrlimit, kill_process_group, setrlimit,
};
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, chown};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

/// Step, bytes done, bytes in all. 0: not known.
pub type Report<'a> = dyn Fn(&str, u64, u64) + 'a;

/// Bytes: the window ends above it. And what must be free before it opens.
pub(super) const MEMORY: u64 = 800 << 20;
pub(super) const FREE: u64 = 1000 << 20;
/// From the start to its window. A big plugin reads much.
pub(super) const OPEN: Duration = Duration::from_secs(180);
const SCREEN: Duration = Duration::from_secs(30);
/// Without a sign of life. Long: both get only what Live leaves, and we hold them, see pace.rs.
pub(super) const FROZEN: Duration = Duration::from_secs(60);
/// Without a page.
const ALONE: Duration = Duration::from_secs(30);
/// Without input, in seconds. Xvnc looks itself.
const IDLE: &str = "900";
/// This file in plugin-window/ turns the graphics chip off, for the next window.
const NO_GPU: &str = "no-gpu";
const GPU: &str = "/dev/dri/renderD128";
const DRIVERS: &str = "/usr/lib/dri";
/// Ended so soon after it was open: with the graphics chip, we try it without.
const SOON: Duration = Duration::from_secs(15);
/// For the window's program: the folder of the compositor. See compose.rs in window/.
const COMPOSITOR: &str = "PUSH_HACK_COMPOSITOR";
/// Nice 15, as the kernel counts it for its limit.
const BACK: u64 = 5;
pub(super) const LOOK: Duration = Duration::from_secs(1);
/// An installer goes on without a page: a phone sleeps.
const SETUP_ALONE: Duration = Duration::from_secs(15 * 60);
/// Of its error text, for the log.
const TAIL: usize = 2000;

pub(super) enum News {
    Line(String),
    /// Its output has ended.
    Over,
}

/// Ends its whole group when dropped.
pub(super) struct Program(pub(super) Child);

impl Drop for Program {
    fn drop(&mut self) {
        // nobody has waited for it: the number is still its own
        let _ = kill_process_group(Pid::from_child(&self.0), Signal::KILL);
        let _ = self.0.wait();
    }
}

impl Program {
    /// Resident bytes. Memory of libraries counts twice, that is fine.
    pub(super) fn memory(&self) -> u64 {
        memory_of(self.0.id())
    }
}

/// Resident bytes of one process. 0: it is gone.
pub(super) fn memory_of(process: u32) -> u64 {
    let text = fs::read_to_string(format!("/proc/{process}/statm"));
    let text = text.unwrap_or_default();
    let pages = text.split(' ').nth(1).and_then(|n| n.parse::<u64>().ok());
    pages.unwrap_or(0) * page_size() as u64
}

/// The programs of a window may leave the idle class for nice 15, not for more. See be_small in
/// window/src/window.rs. Ours: children have it from us.
pub(super) fn may_go_back() {
    let has = getrlimit(Resource::Nice);
    if [has.current, has.maximum]
        .iter()
        .all(|n| n.is_some_and(|n| n < BACK))
    {
        let back = Rlimit {
            current: Some(BACK),
            maximum: Some(BACK),
        };
        let _ = setrlimit(Resource::Nice, back);
    }
}

/// What is on the screen.
#[derive(Clone, Copy)]
enum What<'a> {
    /// Its bundle, and the socket of the one in Live.
    Plugin(&'a Path, Option<&'a Path>),
    /// An installer: this job runs it, see setup.rs.
    Setup(&'a str),
}

/// Err: for the user. Empty: it was closed.
pub fn window(all: &Windows, store: &Store, number: u64) -> Result<(), String> {
    if all.with(number, |s| s.push.is_some()) == Some(true) {
        return super::push::window(all, store, number);
    }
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
    if plugin == SETUP {
        let job = all.all().setup.as_ref().map(|s| s.job.clone());
        let Some(job) = job else { return Ok(()) };
        let ended = one(
            all,
            store,
            number,
            &programs,
            What::Setup(&job),
            false,
            &stop,
        )
        .0;
        let why = ended.as_ref().err().map_or("its window was closed", |e| e);
        all.all().setup_lost(why);
        return ended;
    }
    // with a link, ours is in the place of the maker's one
    let bundle = store.real_bundle(&plugin)?;
    // until the window has ended: Wine is not deleted
    let _wine = is_windows(&bundle).then(|| store.use_wine());
    let chosen = all.with(number, |s| s.device).flatten();
    let devices = devices(&plugin, all.live.number());
    let at = devices.iter().position(|(n, _)| Some(*n) == chosen);
    let device = devices.into_iter().nth(at.unwrap_or(0));
    all.with(number, |s| s.linked = device.as_ref().map(|(n, _)| *n));
    let link = device.map(|(_, socket)| socket);
    let gpu = has_gpu(&programs.home) && !all.all().no_gpu.contains(&plugin);
    let what = What::Plugin(&bundle, link.as_deref());
    let (ended, soon) = one(all, store, number, &programs, what, gpu, &stop);
    if !(gpu && soon) || stop.stopped() {
        return ended;
    }
    log::line(&format!(
        "window: {plugin}: again without the graphics chip"
    ));
    all.all().no_gpu.insert(plugin);
    all.with(number, |s| {
        (s.phase, s.manual) = (Phase::Starts, false);
        (s.token, s.socket, s.input, s.alone, s.page) = (None, None, None, None, None);
        if let Some(viewer) = s.viewer.take() {
            let _ = viewer.shutdown(Shutdown::Both);
        }
    });
    report("Opening the window without the graphics chip", 0, 0);
    one(all, store, number, &programs, what, false, &stop).0
}

/// All users can open it: the programs run as one without groups.
fn has_gpu(home: &Path) -> bool {
    let open = fs::metadata(GPU).is_ok_and(|m| m.mode() & 0o6 == 0o6);
    open && Path::new(DRIVERS).is_dir() && !home.join(NO_GPU).exists()
}

/// true: a program ended by itself, before the window was open or soon after.
fn one(
    all: &Windows,
    store: &Store,
    number: u64,
    programs: &Programs,
    what: What,
    gpu: bool,
    stop: &crate::run::Stop,
) -> (Result<(), String>, bool) {
    let mut opened = match Opened::new(all, number, programs, what, gpu) {
        Ok(opened) => opened,
        Err(e) => return (Err(e), true),
    };
    let (alive, soon) = opened.alive(all, number, stop);
    let plugin = match what {
        What::Plugin(bundle, _) => bundle.file_name().unwrap_or_default().to_string_lossy(),
        What::Setup(_) => "installer".into(),
    };
    let said = opened.end(store);
    if alive.is_err() {
        let said = text_of(&said);
        let skip = said.lines().count().saturating_sub(5);
        for line in said.lines().skip(skip) {
            log::line(&format!("window: {plugin}: {line}"));
        }
    }
    (alive, soon)
}

struct Opened {
    // in this order they end
    program: Program,
    screen: Program,
    /// Of a Windows plugin: its window can be a web page.
    web: Option<Door>,
    /// Of a Windows plugin.
    wine: Option<(Held, Both)>,
    news: Receiver<News>,
    said: Said,
    socket: PathBuf,
    pages: Pages,
    gpu: bool,
    /// Live, and the socket of the device in it.
    link: Option<(u32, PathBuf)>,
    begun: Instant,
    /// Of an installer.
    setup: Option<Own>,
}

pub(super) type Said = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

impl Opened {
    fn new(
        all: &Windows,
        number: u64,
        programs: &Programs,
        what: What,
        gpu: bool,
    ) -> Result<Opened, String> {
        let user = User::find("ableton").map_err(|e| e.to_string())?;
        let (bundle, link) = match what {
            What::Plugin(bundle, link) => (Some(bundle), link),
            What::Setup(_) => (None, None),
        };
        let place = programs.home.join("run");
        let crowd = Crowd::of(&place);
        crowd.end(); // of a cut before
        // a large picture only with the chip: without it, each point costs the processor
        let room = all.with(number, |s| {
            s.gpu = gpu;
            s.room.filter(|_| gpu)
        });
        let room = room.flatten();
        let own = |e: io::Error| format!("{}: {e}", place.display());
        let cookie = make_room(&place).map_err(own)?;
        let mut live = None;
        let wine = match bundle.filter(|bundle| is_windows(bundle)) {
            Some(bundle) => {
                let wine = Wine::beside(&programs.home);
                // the plugin plays in Live: where it waits for a sign-in is a socket of Live's Wine
                live = link.is_some().then(|| wine.live_mark());
                let scale = room.map_or(1.0, |room| room.scale);
                Some(wine.ready(&place, bundle, scale, &user)?)
            }
            None => None,
        };
        let pages = Pages::new(&place, &programs.ours, &user, link.is_some()).map_err(own)?;
        give(&place, &cookie, &user).map_err(own)?;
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
        may_go_back();
        let environment = environment(all.live.number(), &user);
        let said = Said::default();

        // Xvnc needs the Push's own driver for the chip, to take the pictures that a plugin draws there
        let ours = programs.xvnc.as_os_str();
        let (node, drivers) = match gpu {
            true => (
                GPU,
                [OsStr::new(DRIVERS), OsStr::new(":"), ours]
                    .into_iter()
                    .collect(),
            ),
            false => ("", ours.to_owned()),
        };

        // some plugins take their size from the screen: Vital takes four fifths
        let first = match room {
            _ if bundle.is_none() => DESKTOP_SIZE,
            _ if wine.is_some() => WIDE,
            Some(r) => (r.width / 4 * 5, r.height / 4 * 5),
            None => (800, 600),
        };

        let mut command = Command::new(&programs.ours);
        command
            .env_clear()
            .envs(environment.iter().map(|(k, v)| (k, v)))
            .env("LD_LIBRARY_PATH", programs.xvnc.join("lib"))
            .env("LIBGL_DRIVERS_PATH", &drivers as &OsString)
            .env("GBM_DRIVERS_PATH", DRIVERS)
            .arg("--run")
            .arg(programs.xvnc.join("Xvnc"))
            .args(["-displayfd", "1", "-Log", "*:stderr:0", "-auth"])
            .arg(&cookie)
            .args([
                "-noreset",
                "-geometry",
                &format!("{}x{}", first.0, first.1),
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
                node,
            ])
            .args(["-MaxIdleTime", IDLE, "-xkbdir", "/usr/share/X11/xkb"])
            // each program gets its turn. Else one that draws all the time can keep the screen for itself:
            // our question for the mouse gets no answer, and the window stands still until FROZEN
            .arg("-dumbSched")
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

        let display = format!(":{}", display.trim());

        let mut command = Command::new(&programs.ours);
        command
            .env_clear()
            .env("DISPLAY", &display)
            .stdin(Stdio::piped());
        let more = wine.iter().flat_map(|wine| &wine.environment);
        let mut environment = environment;
        environment.extend(more.cloned());
        // the last one counts
        let path = environment.iter().rfind(|(name, _)| name == "PATH");
        let path = path.map(|(_, path)| path.clone()).unwrap_or_default();
        command.envs(environment).envs(pages.environment(&path));
        if let Some(compositor) = &programs.compositor {
            command.env(COMPOSITOR, compositor);
        }
        if !gpu {
            // our screen has no chip now: what Vulkan draws would not show there
            command.env(crate::winplugins::Wine::PLAIN_DIRECT3D, "1");
        }
        match (&wine, bundle) {
            (Some(wine), _) => {
                command.arg(&wine.bundle);
                command.args(["--kind", "windows"]);
            }
            (None, Some(bundle)) => _ = command.arg(bundle),
            (None, None) => _ = command.arg("--watch"),
        }
        if let Some(socket) = link {
            command.arg("--link").arg(socket);
        }
        if let Some(room) = room {
            command.arg("--room").arg(room.text());
        }
        let mut program = start(&mut command)?;
        let (send, news) = channel();
        listen(&mut program.0, send, &said)?;
        let input = program.0.stdin.take();
        let touch = all.with(number, |s| s.touch.clone()).unwrap_or_default();
        let copy = |input: &ChildStdin| input.as_fd().try_clone_to_owned().ok().map(File::from);
        let web = wine
            .as_ref()
            .map(|wine| Door::new(&wine.web, touch, input.as_ref().and_then(copy)));
        all.with(number, |s| {
            (s.input, s.mark) = (input, live.unwrap_or_else(|| pages.mark()));
            s.web = web.as_ref().map(Door::web);
        });
        Ok(Opened {
            program,
            screen,
            web,
            wine: wine.map(|wine| (Held(wine.crowd), wine.before)),
            news,
            said,
            socket,
            pages,
            gpu,
            link: all.live.number().zip(link.map(Path::to_path_buf)),
            begun: Instant::now(),
            setup: match what {
                What::Setup(job) => Some(Own {
                    display,
                    key: cookie,
                    job: job.into(),
                }),
                What::Plugin(..) => None,
            },
        })
    }

    /// Ends all. What a Windows plugin has stored in the registry stays.
    fn end(self, store: &Store) -> Said {
        drop((self.web, self.program, self.screen));
        if let Some((held, before)) = self.wine {
            if !held.0.save() {
                log::line("window: Wine's server does not end");
            }
            drop(held);
            if let Err(e) = store.keep_settings(&before) {
                log::line(&format!("window: the plugin's settings: {e}"));
            }
        }
        self.said
    }

    /// Until one of them ends or must end.
    /// true: see `one`.
    fn alive(
        &mut self,
        all: &Windows,
        number: u64,
        stop: &crate::run::Stop,
    ) -> (Result<(), String>, bool) {
        let mut opened = None;
        let mut fell = false;
        let ended = self.watch(all, number, stop, &mut opened, &mut fell);
        let soon = opened.is_none_or(|at: Instant| at.elapsed() < SOON);
        (ended, fell && soon && !self.lost_live())
    }

    fn watch(
        &mut self,
        all: &Windows,
        number: u64,
        stop: &crate::run::Stop,
        opened: &mut Option<Instant>,
        fell: &mut bool,
    ) -> Result<(), String> {
        let both = [&self.screen, &self.program].map(|p| Pid::from_child(&p.0));
        let touch = all.with(number, |s| s.touch.clone()).unwrap_or_default();
        let crowd = self.wine.as_ref().map(|(held, _)| held.0.clone());
        let _pace = Pace::hold(&both, crowd, SHARES[usize::from(!self.gpu)], touch);
        let begun = Instant::now();
        let (mut open, mut last) = (false, Instant::now());
        // the window is the one of the plugin in Live: no program of Wine is ours to watch
        let mut own = false;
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
                            *opened = Some(Instant::now());
                            all.with(number, |s| {
                                (s.phase, s.size) = (Phase::Open, size);
                                s.socket = Some(self.socket.clone());
                                s.alone = Some(Instant::now());
                            });
                            if let Some(own) = &self.setup {
                                all.all().give_screen(number, own.clone());
                            }
                        }
                        Some("class") => {
                            let class = words.next().unwrap_or_default().to_owned();
                            all.with(number, |s| s.class = class);
                        }
                        Some("manual") => _ = all.with(number, |s| s.manual = true),
                        Some("own") => own = true,
                        Some("kept") => {
                            let good = words.next() != Some("no");
                            all.with(number, |s| s.kept = Some(good));
                        }
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Ok(News::Over) | Err(RecvTimeoutError::Disconnected) => {
                    *fell = true;
                    return Err(self.why(open));
                }
            }
            if let Some(address) = self.pages.next() {
                all.with(number, |s| {
                    s.opened += 1;
                    s.page = Some(Page::new(s.opened, address));
                });
            }
            if let Some(web) = self.web.as_mut() {
                web.look();
            }
            if !open && begun.elapsed() > OPEN {
                return Err("The plugin did not open its window in time.".into());
            }
            if open && last.elapsed() > FROZEN {
                return Err("The plugin does not answer any more. Live is not affected.".into());
            }
            let wine = match self.wine.as_ref().map(|(held, _)| held.0.memory(both[1])) {
                Some(None) if open && !own => {
                    return Err("The plugin has stopped. Live is not affected.".into());
                }
                wine => wine.flatten().unwrap_or(0),
            };
            let setup = self.setup.as_ref().map(|own| winplugins::memory(&own.job));
            let wine = wine + setup.unwrap_or(0);
            if self.program.memory() + self.screen.memory() + wine > MEMORY {
                let what = match self.setup {
                    Some(_) => "installer",
                    None => "plugin",
                };
                let why = format!("The {what} needed too much memory, so its window was closed.");
                return Err(format!("{why} Live is not affected."));
            }
            if self.setup.is_some() && winplugins::is_full(&all.owner.paths.dir) {
                return Err(winplugins::FULL.into());
            }
            let most = match self.setup {
                Some(_) => SETUP_ALONE,
                None => ALONE,
            };
            let alone = all.with(number, |s| {
                // a phone drops us while its user is on the page of the maker
                let most = s.page().map_or(most, |_| most.max(pages::COUNTS));
                s.alone.is_some_and(|t| t.elapsed() > most)
            });
            if alone.unwrap_or(true) {
                return Err("The window was closed because no page showed it.".into());
            }
        }
    }

    /// It ends with the device that it is connected with.
    fn lost_live(&self) -> bool {
        self.link
            .as_ref()
            .is_some_and(|(_, socket)| !socket.exists())
            || self.live_ended()
    }

    fn live_ended(&self) -> bool {
        self.link.as_ref().is_some_and(|(live, _)| {
            let state = fs::read_to_string(format!("/proc/{live}/stat"));
            !state.is_ok_and(|s| !is_zombie(&s))
        })
    }

    /// The plugin's program has ended.
    fn why(&self, open: bool) -> String {
        // Xvnc ends first when nobody touches it. A moment, for its own end to be seen
        thread::sleep(Duration::from_millis(200));
        if self.live_ended() {
            return "Live was restarted or has stopped, so this window was closed. Open it again when Live runs.".into();
        }
        if self.lost_live() {
            return "This plugin is not in your Set any more, so its window was closed.".into();
        }
        let state = fs::read_to_string(format!("/proc/{}/stat", self.screen.0.id()));
        if open && state.is_ok_and(|s| is_zombie(&s)) {
            return match self.begun.elapsed() > Duration::from_secs(14 * 60) {
                true => "The window was closed: nobody used it for 15 minutes.",
                false => "The screen program has stopped. Live is not affected.",
            }
            .into();
        }
        if open {
            return "The plugin has stopped. Live is not affected.".into();
        }
        let said = text_of(&self.said);
        let last = said.lines().last().unwrap_or("it stopped");
        format!("The plugin cannot show its window: {last}. Live is not affected.")
    }
}

/// From /proc/.../stat: ended, and its parent has not looked yet.
pub(super) fn is_zombie(stat: &str) -> bool {
    stat.rsplit(')').next().is_some_and(|s| s.starts_with(" Z"))
}

/// Lines of its output, and the end of its error text.
pub(super) fn listen(child: &mut Child, send: Sender<News>, said: &Said) -> Result<(), String> {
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

/// An address that a plugin prints can hold a secret.
pub(super) fn text_of(said: &Said) -> String {
    let said = said.lock().map(|s| s.clone()).unwrap_or_default();
    without_addresses(&String::from_utf8_lossy(&said), said.len() >= TAIL)
}

fn no_screen(said: &Said) -> String {
    let said = text_of(said);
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

/// An empty folder, still for root alone, with the key of the screen in it. Gives the path of the key.
fn make_room(place: &Path) -> io::Result<PathBuf> {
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
    Ok(path)
}

/// From now on it is the user's.
fn give(place: &Path, key: &Path, user: &User) -> io::Result<()> {
    if user.uid != geteuid().as_raw() {
        chown(key, Some(user.uid), Some(user.gid))?;
        chown(place, Some(user.uid), Some(user.gid))?;
    }
    Ok(())
}

/// A licence must land where the plugin in Live looks. So the same home as Live, and its other
/// places for settings.
pub(super) fn environment(live: Option<u32>, user: &User) -> Vec<(OsString, OsString)> {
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
pub(super) fn available() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    Some(line.trim().split(' ').next()?.parse::<u64>().ok()? << 10)
}
