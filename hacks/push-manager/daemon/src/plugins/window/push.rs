//! A plugin's own window for the screen of the Push. No page, no PIN, no screen program: the window is
//! the one of the plugin that plays in Live (Edit live), and our program writes a part of it,
//! 960 x 160, into one file (crates/push-draw/src/strip.rs). Only the screen worker asks, for the app that
//! shows the window (screen/window/host.rs), through routes that the network cannot reach (front.rs):
//!
//!     POST /inside/window/open {"plugin","device"}   bundle and device in Live, as
//!                                      /inside/presets/find gave them. Gives {"window","over"}. The
//!                                      same one again, at rest: it wakes. over: a menu was open
//!     POST /inside/window/tell {"window","lines"}   lines for the program: at, down, up, wheel, strip,
//!                                      see window/src/mirror/push.rs. Gives {"phase","step","error",
//!                                      "width","height","over","rests","look"}. Also says: somebody
//!                                      looks. look: [x, y], once: a question of the plugin came up
//!                                      there, away from its window
//!     POST /inside/window/rest {"window"}   nobody looks any more
//!
//! The picture itself: `App::strip`.
//!
//! A window at rest closes after `REST`, or when its device must be asked (hand.rs). Its end:
//! the program is asked to go (`close`), and goes when nothing lies over the plugin's window. A menu
//! or a question there holds it: the plugin's own code can wait for it, and a Windows plugin whose
//! window is closed under it can lose its process, with all its copies in Live. So the program is
//! never ended by us, but when Live or the device is gone (nothing can wait any more), or when the
//! program itself is lost: no window in time, no sign of life, too much memory.
//!
//! Another window comes only when this one has ended (`push_away`). A session whose program still runs
//! is never replaced: nobody could wake that program any more, and with a menu open it would keep
//! every later window out. While somebody looks at a window on the Push, a page gets none (`ON_PUSH`),
//! as the Push gets none while a page shows one.

use super::pace::{Pace, SHARES};
use super::run::{
    FROZEN, LOOK, News, Said, available, environment, is_zombie, listen, may_go_back, memory_of,
    text_of,
};
use super::screen::ours;
use super::{Phase, Session, Windows, devices, secret};
use crate::log;
use crate::plugins::bundles::bundle_name;
use crate::plugins::store::Store;
use crate::plugins::windows::is_windows;
use crate::plugins::{conflict, no};
use crate::run::{Stop, User};
use crate::strip;
use crate::web::Refused;
use axum::http::StatusCode;
use rustix::fs::{OFlags, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, geteuid, kill_process_group};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, fchown};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

/// Bytes: the program ends above it. It loads no plugin and has no screen: it needs little.
const MEMORY: u64 = 96 << 20;
/// What must be free before it starts.
const FREE: u64 = 128 << 20;
/// From the start to its window: the plugin in Live opens it.
const OPEN: Duration = Duration::from_secs(40);
/// At rest for so long: the window closes.
const REST: Duration = Duration::from_secs(30);
/// The screen did not ask for so long: it is gone, and the window rests.
const SILENT: Duration = Duration::from_secs(10);
/// A window at rest that must give its device or its place: so long we wait for its end. The program
/// says after a second and a half that a menu stays (window/src/mirror/push.rs).
const GIVES: Duration = Duration::from_secs(3);
/// Lines of one request, in bytes. A pipe takes so many at once or none.
const LINES: usize = 2048;
/// Of a request with lines.
pub(super) const MOST: usize = 2 * LINES;
/// In memory: 25 pictures in a second are nothing for a disk. The first one that takes it.
const ROOMS: [&str; 2] = ["/dev/shm", "/run"];

const WEB: &str = "This plugin's window cannot be shown here: it is a web page. Open it in Push Manager on a computer.";
const OLD: &str =
    "This plugin's window cannot be shown here yet: restart Live once (tool SYSTEM, Restart Live).";
const LOST: &str = "This plugin's window cannot be shown here: Edit live does not reach the plugin. Select it again.";
const IN_PAGE: &str = "This plugin's window cannot be shown here: a web page shows a plugin's window. Close it there first.";
const NO_LIVE: &str = "Live was restarted or has stopped, so the plugin's window was closed.";
const NOT_IN_SET: &str = "This plugin is not in your Set any more, so its window was closed.";
const ON_PUSH: &str = "The Push shows a plugin's window now. Press Device View on the Push first.";

/// Of a session whose window is on the screen of the Push.
pub(super) struct OnPush {
    /// Something lies over the window that Escape did not close. The program says so, only at rest.
    pub(super) over: bool,
    /// Something of the plugin came up away from its window, there. For the screen, once.
    look: Option<(i32, i32)>,
    /// Nobody looks since.
    pub(super) rests: Option<Instant>,
    /// What the program heard last: that it rests. Not the same as `rests` while its pipe takes no line.
    told: bool,
    /// It was told to close.
    closes: bool,
    /// It was told to close once: its end is no fault, also when a `wake` came too late for it.
    wanted: bool,
    /// Somebody needs its device or its place: it closes without the wait.
    goes: bool,
    /// The screen asked last.
    asked: Instant,
}

impl OnPush {
    pub(super) fn new() -> OnPush {
        OnPush {
            over: false,
            look: None,
            rests: None,
            told: false,
            closes: false,
            wanted: false,
            goes: false,
            asked: Instant::now(),
        }
    }
}

/// The plugin whose window keeps another one out, for the screen.
fn held_by(plugin: &str) -> String {
    format!(
        "{} still has a menu or a question open in its window. Open that window and close it first.",
        bundle_name(plugin)
    )
}

/// The plugin whose window did not go in time, for whoever asked for another one.
pub(super) fn closing(plugin: &str) -> String {
    format!(
        "{} is still closing its window. Try again in a moment.",
        bundle_name(plugin)
    )
}

/// The process or the file is not there. Not: we could not look.
fn gone(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || Errno::from_io_error(e) == Some(Errno::SRCH)
}

/// A line that the screen may send: the mouse and the part to show, numbers only. Never one that names
/// a file.
fn is_line(line: &str) -> bool {
    let mut words = line.split(' ');
    let numbers = match words.next() {
        Some("at") => 2,
        Some("down" | "up" | "wheel") => 1,
        Some("strip") => 3,
        _ => return false,
    };
    let all: Vec<&str> = words.collect();
    all.len() == numbers && all.iter().all(|n| n.parse::<i32>().is_ok())
}

fn phase(phase: Phase) -> &'static str {
    match phase {
        Phase::Starts => "starts",
        Phase::Open => "open",
        Phase::Ended => "ended",
    }
}

impl Session {
    /// For the program, whole or not at all: its pipe never makes us wait. false: not sent.
    fn line(&mut self, line: &str) -> bool {
        let Some(input) = self.input.as_mut() else {
            return false;
        };
        input.write(line.as_bytes()).is_ok_and(|n| n == line.len())
    }

    /// The program hears whether somebody looks, if it does not know yet. Its pipe can be full, and
    /// before its start the pipe is not ours: then the line goes later (`until_end`).
    fn tell_rest(&mut self) {
        let Some(push) = self.push.as_ref() else {
            return;
        };
        let rests = push.rests.is_some();
        if rests != push.told
            && self.line(if rests { "rest\n" } else { "wake\n" })
            && let Some(push) = self.push.as_mut()
        {
            push.told = rests;
        }
    }

    /// Nobody looks: the program lets go of the mouse, closes the plugin's menus and says if one stays.
    pub(super) fn rest(&mut self) {
        if let Some(push) = self.push.as_mut() {
            push.rests.get_or_insert_with(Instant::now);
        }
        self.tell_rest();
    }

    /// Somebody looks again. Also takes a `close` back, if the program is still there. true: something
    /// lay over the window.
    fn wake(&mut self) -> bool {
        let Some(push) = self.push.as_mut() else {
            return false;
        };
        let over = push.over;
        push.rests = None;
        (push.over, push.closes, push.goes) = (false, false, false);
        push.asked = Instant::now();
        self.tell_rest();
        over
    }

    /// The program is told to go, once. It goes when nothing lies over the window.
    fn close(&mut self) {
        if self.push.as_ref().is_none_or(|push| push.closes) {
            return;
        }
        // without its input it does the same by itself
        let told = self.line("close\n") || self.input.is_none();
        if let Some(push) = self.push.as_mut().filter(|_| told) {
            (push.closes, push.wanted, push.told) = (true, true, true);
            push.rests.get_or_insert_with(Instant::now);
        }
    }
}

impl Windows {
    pub(super) fn push_open(
        self: &Arc<Self>,
        store: &Arc<Store>,
        [plugin, device]: [String; 2],
    ) -> Result<Value, Refused> {
        let bad = |_| no(StatusCode::BAD_REQUEST, "bad number");
        let device: u32 = device.parse().map_err(bad)?;
        store.can_open(&plugin)?;
        {
            let mut all = self.all();
            let live = |s: &&mut Session| s.phase != Phase::Ended && !s.stop.stopped();
            if let Some(s) = all.session.as_mut().filter(live) {
                if s.push.is_none() {
                    return Err(conflict(IN_PAGE)); // a page shows a window: it stays
                }
                if s.plugin == plugin && s.device == Some(device) {
                    let over = s.wake();
                    return Ok(json!({ "window": s.secret, "over": over }));
                }
                // another one: it goes first, see `push_away`
            }
        }
        let mut session = Session::new(plugin, Some(device));
        (session.push, session.linked) = (Some(OnPush::new()), Some(device));
        let started = self.start(store, session)?;
        Ok(json!({ "window": started["session"], "over": false }))
    }

    pub(super) fn push_tell(
        self: &Arc<Self>,
        _: &Arc<Store>,
        [window, mut lines]: [String; 2],
    ) -> Result<Value, Refused> {
        if lines.len() >= LINES || !lines.split_terminator('\n').all(is_line) {
            return Err(no(StatusCode::BAD_REQUEST, "bad lines"));
        }
        self.mine(&window, |s| {
            let Some(push) = s.push.as_mut() else {
                return Err(no(StatusCode::NOT_FOUND, "no such window"));
            };
            push.asked = Instant::now();
            let (over, rests) = (push.over, push.rests.is_some());
            let look = push.look.take().filter(|_| !rests);
            if !lines.is_empty() && !rests && s.phase == Phase::Open {
                if !lines.ends_with('\n') {
                    lines.push('\n');
                }
                s.touch.now_touched(); // the picture must follow: it is not held just now
                s.line(&lines);
            }
            Ok(json!({
                "phase": phase(s.phase),
                "step": s.step,
                "error": s.error,
                "width": s.size.0,
                "height": s.size.1,
                "over": over,
                "rests": rests,
                "look": look.map(|(x, y)| json!([x, y])),
            }))
        })?
    }

    pub(super) fn push_rest(
        self: &Arc<Self>,
        _: &Arc<Store>,
        [window]: [String; 1],
    ) -> Result<Value, Refused> {
        self.mine(&window, |s| s.rest())?;
        Ok(json!({ "ok": true }))
    }

    /// Before another window comes: one on the screen of the Push goes first, and we wait for its end.
    /// It is never put away while its program runs: see the top. `page`: a page asks. Err: the window
    /// stays, and why, for whoever asked.
    pub(super) fn push_away(&self, page: bool) -> Result<(), Refused> {
        let end = Instant::now() + GIVES;
        loop {
            {
                let mut all = self.all();
                let open = |s: &&mut Session| s.phase != Phase::Ended && s.push.is_some();
                let Some(s) = all.session.as_mut().filter(open) else {
                    return Ok(());
                };
                let awake = s.push.as_ref().is_some_and(|push| push.rests.is_none());
                if page && awake {
                    return Err(conflict(ON_PUSH)); // somebody looks at it there: it stays
                }
                s.rest();
                let Some(push) = s.push.as_mut() else {
                    return Ok(());
                };
                if push.over {
                    return Err(conflict(held_by(&s.plugin)));
                }
                push.goes = true;
                if Instant::now() > end {
                    return Err(conflict(closing(&s.plugin)));
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// A window on the screen of the Push has the link of this device, and is at rest: it closes now, so
    /// that the device can be asked. true: nothing has the link any more.
    pub(super) fn push_gives_back(&self, bundle: &str, device: u32) -> bool {
        let end = Instant::now() + GIVES;
        loop {
            {
                let mut all = self.all();
                let has = |s: &&mut Session| {
                    s.plugin == bundle && s.linked == Some(device) && s.phase != Phase::Ended
                };
                let Some(s) = all.session.as_mut().filter(has) else {
                    return true;
                };
                // a page has it, somebody looks at it, or a menu holds it
                let Some(push) = s
                    .push
                    .as_mut()
                    .filter(|push| push.rests.is_some() && !push.over)
                else {
                    return false;
                };
                push.goes = true;
            }
            if Instant::now() > end {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Where the program runs, and for what.
struct What<'a> {
    program: &'a Path,
    bundle: &'a Path,
    windows: bool,
    /// Of the device in Live.
    socket: &'a Path,
    live: Option<u32>,
    user: &'a User,
    rooms: &'a [&'a Path],
}

/// Err: for the screen. Empty: it was closed.
pub fn window(all: &Windows, store: &Store, number: u64) -> Result<(), String> {
    let of = |s: &mut Session| (s.stop.clone(), s.plugin.clone(), s.device);
    let Some((stop, plugin, device)) = all.with(number, of) else {
        return Ok(());
    };
    let ends = stop.clone();
    let _end = all.owner.app.at_end(move || ends.stop());
    let program = ours(store)?;
    if available().is_some_and(|free| free < FREE) {
        return Err("The Push has not enough free memory for a window now.".into());
    }
    let bundle = store.real_bundle(&plugin)?;
    let live = all.live.number();
    // never a guess: only the device that the screen named, in the Live that runs now
    let mut linked = devices(&plugin, live).into_iter();
    let Some((_, socket)) = linked.find(|(n, _)| Some(*n) == device) else {
        return Err(LOST.into());
    };
    let user = User::find("ableton").map_err(|e| e.to_string())?;
    if stop.stopped() {
        return Ok(());
    }
    let rooms = ROOMS.map(Path::new);
    let what = What {
        program: &program,
        bundle: &bundle,
        windows: is_windows(&bundle),
        socket: &socket,
        live,
        user: &user,
        rooms: &rooms,
    };
    Shown::begin(&what)?.watch(all, number, &stop)
}

/// The file for the pictures: new, empty, and from now on for `user` to write.
fn room(folders: &[&Path], user: &User) -> io::Result<(File, PathBuf)> {
    let mut why = io::Error::from(io::ErrorKind::NotFound);
    for folder in folders {
        let path = folder.join(format!("push-hack-window-{}", secret()));
        // new: never a file or a link that somebody else put there
        let made = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        let ready = made.and_then(|file| {
            let given = match user.uid == geteuid().as_raw() {
                true => Ok(()),
                false => fchown(&file, Some(user.uid), Some(user.gid)),
            };
            let done = given.and_then(|()| file.set_len(strip::SIZE));
            done.map(|()| file).inspect_err(|_| {
                let _ = fs::remove_file(&path);
            })
        });
        match ready {
            Ok(file) => return Ok((file, path)),
            Err(e) => why = e,
        }
    }
    Err(why)
}

/// How the watch ended.
enum End {
    /// The lines of the program have ended: it goes, or is gone.
    Gone,
    /// It must go now. Why, for the screen.
    Lost(String),
}

/// The program, from its start to its end.
struct Shown {
    /// None: it has ended, and we have looked.
    child: Option<Child>,
    /// Until the session has it.
    input: Option<ChildStdin>,
    news: Receiver<News>,
    said: Said,
    strip: Arc<File>,
    /// Of the strip, until the program has it open.
    path: Option<PathBuf>,
    live: Option<u32>,
    socket: PathBuf,
}

impl Shown {
    fn begin(what: &What) -> Result<Shown, String> {
        let (strip, path) = room(what.rooms, what.user)
            .map_err(|e| format!("The window's picture has no place: {e}"))?;
        may_go_back();
        let mut command = Command::new(what.program);
        command
            .env_clear()
            .envs(environment(what.live, what.user))
            .current_dir("/")
            .process_group(0)
            .arg(what.bundle);
        if what.windows {
            command.args(["--kind", "windows"]);
        }
        command.arg("--link").arg(what.socket);
        command.arg("--push").arg(&path);
        if what.user.uid != geteuid().as_raw() {
            command.uid(what.user.uid).gid(what.user.gid); // drops the other groups too
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // just written, after an update: see `short::start`
        let mut child = crate::short::start(&mut command).map_err(|e| {
            let _ = fs::remove_file(&path);
            format!("The window cannot start: {e}")
        })?;
        let (send, news) = channel();
        let said = Said::default();
        let listened = listen(&mut child, send, &said);
        let input = child.stdin.take();
        if let Some(input) = &input {
            // a program that does not read must not hold who writes: that is who reads the buttons
            let _ = fcntl_setfl(input, OFlags::NONBLOCK);
        }
        let shown = Shown {
            child: Some(child),
            input,
            news,
            said,
            strip: Arc::new(strip),
            path: Some(path),
            live: what.live,
            socket: what.socket.into(),
        };
        listened.map(|()| shown)
    }

    /// The program has the file open, or has ended: the name goes.
    fn forget_path(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }

    /// Only when the look says so. A look that failed for another reason (no room for one more open
    /// file) is no end: we would end the program on a guess, under a menu perhaps.
    fn live_ended(&self) -> bool {
        self.live.is_some_and(
            |live| match fs::read_to_string(format!("/proc/{live}/stat")) {
                Ok(state) => is_zombie(&state),
                Err(e) => gone(&e),
            },
        )
    }

    /// Nothing in Live can wait for the window any more.
    fn lost_live(&self) -> Option<&'static str> {
        match (self.live_ended(), self.socket.try_exists()) {
            (true, _) => Some(NO_LIVE),
            (false, Ok(false)) => Some(NOT_IN_SET),
            (false, _) => None,
        }
    }

    /// Until the program has ended. Err: for the screen.
    fn watch(mut self, all: &Windows, number: u64, stop: &Stop) -> Result<(), String> {
        let input = self.input.take();
        // not this session any more: the program gets no input, and goes by itself
        all.with(number, |s| s.input = input);
        let Some(pid) = self.child.as_ref().map(Pid::from_child) else {
            return Ok(());
        };
        let touch = all.with(number, |s| s.touch.clone()).unwrap_or_default();
        let pace = Pace::hold(&[pid], None, SHARES[0], touch);
        // at our own end nobody drops the pace, and nothing ends the program: it must not stay held
        let free = pace.free();
        let at_end = all.owner.app.at_end(move || free.now());
        let (mut open, mut cannot) = (false, None);
        let ended = self.until_end(all, number, stop, &mut open, &mut cannot);
        drop(pace); // before anybody waits for the program: until then its number is its own
        drop(at_end);
        all.owner.app.strip.set(None);
        self.forget_path();
        let why = match ended {
            End::Gone => {
                let asked = |s: &mut Session| s.push.as_ref().is_none_or(|push| push.wanted);
                let wanted = stop.stopped() || all.with(number, asked).unwrap_or(true);
                self.why(open, cannot.as_deref(), wanted)
            }
            End::Lost(why) => {
                let _ = kill_process_group(pid, Signal::KILL);
                Err(why)
            }
        };
        self.reap(pid);
        why
    }

    fn until_end(
        &mut self,
        all: &Windows,
        number: u64,
        stop: &Stop,
        open: &mut bool,
        cannot: &mut Option<String>,
    ) -> End {
        let lost = |why: &str| End::Lost(why.into());
        let process = self.child.as_ref().map_or(0, Child::id);
        let (begun, mut last) = (Instant::now(), Instant::now());
        loop {
            match self.news.recv_timeout(LOOK / 5) {
                Ok(News::Line(line)) => {
                    last = Instant::now();
                    self.forget_path();
                    let mut words = line.split(' ');
                    match words.next() {
                        Some("open") => {
                            let mut size =
                                || words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                            let size = (size(), size());
                            if !*open {
                                all.owner.app.strip.set(Some(self.strip.clone()));
                            }
                            *open = true;
                            all.with(number, |s| (s.phase, s.size) = (Phase::Open, size));
                        }
                        Some("class") => {
                            let class = words.next().unwrap_or_default().to_owned();
                            all.with(number, |s| s.class = class);
                        }
                        Some("kept") => {
                            let good = words.next() != Some("no");
                            all.with(number, |s| s.kept = Some(good));
                        }
                        Some(word @ ("over" | "free")) => {
                            let over = word == "over";
                            all.with(number, |s| {
                                // `over` is for a window at rest. One that was on its way when the
                                // window woke is old: the program says it again at the next rest
                                let now = |push: &&mut OnPush| !over || push.rests.is_some();
                                if let Some(push) = s.push.as_mut().filter(now) {
                                    push.over = over;
                                }
                            });
                        }
                        Some("look") => {
                            let mut n = || words.next().and_then(|n| n.parse::<i32>().ok());
                            let to = n().zip(n());
                            all.with(number, |s| {
                                if let Some(push) = s.push.as_mut() {
                                    push.look = to;
                                }
                            });
                        }
                        Some("cannot") => *cannot = words.next().map(String::from),
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Ok(News::Over) | Err(RecvTimeoutError::Disconnected) => return End::Gone,
            }
            if let Some(why) = self.lost_live() {
                return lost(why);
            }
            if !*open && begun.elapsed() > OPEN {
                return lost("The plugin did not open its window in time.");
            }
            if last.elapsed() > FROZEN {
                return lost("The plugin's window does not answer any more. Live is not affected.");
            }
            if memory_of(process) > MEMORY {
                return lost(
                    "The window needed too much memory, so it was closed. Live is not affected.",
                );
            }
            // what the session wants of the program now: to rest, or to go
            let goes = stop.stopped();
            all.with(number, |s| {
                let Some(push) = s.push.as_ref() else { return };
                let rested = push.rests.is_some_and(|at| at.elapsed() > REST);
                if goes || push.goes || rested && !push.over {
                    s.close();
                } else if push.rests.is_none() && push.asked.elapsed() > SILENT {
                    s.rest();
                } else {
                    s.tell_rest(); // a line that its pipe did not take before
                }
            });
        }
    }

    /// The program has ended by itself.
    fn why(&self, open: bool, cannot: Option<&str>, wanted: bool) -> Result<(), String> {
        match cannot {
            Some("web") => return Err(WEB.into()),
            Some("old") => return Err(OLD.into()),
            _ => {}
        }
        if wanted {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200)); // the end of Live shows a moment later
        if let Some(why) = self.lost_live() {
            return Err(why.into());
        }
        if open {
            return Err("The plugin's window has stopped. Live is not affected.".into());
        }
        let said = text_of(&self.said);
        let last = said.lines().last().unwrap_or("it stopped");
        Err(format!("The plugin cannot show its window: {last}"))
    }

    /// It has ended, or ends now: no dead program stays in the list.
    fn reap(&mut self, pid: Pid) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let end = Instant::now() + Duration::from_secs(2);
        while matches!(child.try_wait(), Ok(None)) {
            if Instant::now() > end {
                // its lines have ended, so the plugin's window is closed: nothing can wait for it
                let _ = kill_process_group(pid, Signal::KILL);
                let _ = child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Not ended here, also not after a panic: without our lines the program goes by itself, when nothing
/// lies over the plugin's window.
impl Drop for Shown {
    fn drop(&mut self) {
        self.forget_path();
        let Some(mut child) = self.child.take() else {
            return;
        };
        let waits = thread::Builder::new().name("window end".into());
        let waits = waits.spawn(move || {
            let _ = child.wait();
        });
        if let Err(e) = waits {
            log::line(&format!("window: {e}"));
        }
    }
}

#[cfg(test)]
mod tests;
