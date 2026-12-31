//! /api/vst3, and the only code that stops or starts Live.
//!
//! The rules are at the top of guard.rs. Where the plan says something else, they count:
//! the guard takes over after 180 s without a word (not 120), and changes end 60 s after the stop.
//!
//! - All that we open must be close-on-exec. `start-stop-daemon` closes no descriptor for Live, so
//!   Live would keep the link, a lock or a file of ours until its end.
//! - `look.rs`: who is Live? `stack.rs`: one restart. `guard.rs`: the second process. `prefs.rs`: the
//!   scan switch.

mod guard;
pub mod look;
mod prefs;
mod stack;
mod windows;

use crate::link::Turn;
use crate::log;
use crate::owner::{Busy, Now, Owner};
use crate::plugins;
use crate::system::json_answer;
use crate::web::{Refused, work};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, StatusCode};
use axum::response::Response;
use axum::routing::any;
use prefs::{No, Prefs};
use rustix::io::Errno;
use serde_json::{Map, Value, json};
use stack::{MakeGuard, NEVER_SAVED, Push, Real, Stack, Times, sentence};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime};

/// The second process of this program: "live-guard", marker, folder of Push Display. Its environment is
/// that of Push Manager, for push3.
pub const GUARD: &str = "live-guard";

const SCRIPT: &str = "/etc/init.d/push3";
/// Of a JSON body.
const MOST: usize = 4096;
const STARTS: &str = "Push Manager is still starting. Try again in a moment.";

/// Gives its exit code.
pub fn guard() -> i32 {
    let mut args = std::env::args_os().skip(2).map(PathBuf::from);
    let (Some(marker), Some(hacks)) = (args.next(), args.next()) else {
        log::line("only Push Manager starts this");
        return 1;
    };
    let text = |(name, value): (OsString, OsString)| {
        Some(format!("{}={}", name.to_str()?, value.to_str()?))
    };
    let environment = std::env::vars_os().filter_map(text).collect();
    let push = Arc::new(real(
        environment,
        &hacks.join(PUSH_DISPLAY),
        Box::new(|| false),
    ));
    let mut stack = Stack::new(push, Times::REAL, marker);
    guard::guard(&mut stack, io::stdin(), io::stdout())
}

/// Somebody starts Live: it was stopped less than `young` ago, or its guard is at work.
pub fn guarded(marker: &Path, young: Duration) -> bool {
    let Ok(at) = fs::metadata(marker).and_then(|m| m.modified()) else {
        return false;
    };
    // Err: the clock was changed
    at.elapsed().is_ok_and(|age| age < young)
        || stack::lock(marker).is_err_and(|e| e == Errno::WOULDBLOCK)
}

fn real(
    environment: Vec<String>,
    push_display: &Path,
    save: Box<dyn Fn() -> bool + Send + Sync>,
) -> Real {
    Real {
        proc: look::Proc::default(),
        script: SCRIPT.into(),
        environment,
        push_display: push_display.into(),
        save,
    }
}

/// Its folder.
const PUSH_DISPLAY: &str = "push-display";

/// Not in a group of its own, see `Guard::start`. From /proc/<we>/exe: right also when an update has
/// replaced the file, and we run from memory. Not `self`: Rosetta, in tests on a Mac, says "no such file"
/// for a program in memory.
fn guard_command(marker: &Path, push_display: &Path, environment: &[String]) -> Command {
    let hacks = push_display.parent().unwrap_or(push_display);
    let mut command = Command::new(format!("/proc/{}/exe", std::process::id()));
    command
        // never "push-manager" or "push-display", also not below: scripts look for that
        .arg0("pm-live")
        .arg(GUARD)
        .args([marker, hacks])
        .env_clear()
        .envs(environment.iter().filter_map(|pair| pair.split_once('=')))
        .current_dir("/");
    command
}

pub fn routes(live: Arc<Live>) -> Router {
    let vst3 = async move |method: Method, body: Body| vst3(live, method, body).await;
    Router::new().route("/api/vst3", any(vst3))
}

/// GET: the state. POST {"enabled": bool}: changes the switch and restarts Live.
async fn vst3(live: Arc<Live>, method: Method, body: Body) -> Result<Response, Refused> {
    match method {
        Method::GET => work(move || Ok(json_answer(&live.state()))).await,
        Method::POST => {
            if live.owner.app.hello.read_only {
                return Err(Refused::new(StatusCode::FORBIDDEN, "read-only mode"));
            }
            let body = to_bytes(body, MOST).await.ok();
            let Some(on) = body.and_then(|body| enabled(&body)) else {
                let text = "bad JSON: need {\"enabled\": bool}";
                return Err(Refused::new(StatusCode::BAD_REQUEST, text));
            };
            let restarting = work(move || live.switch(on)).await?;
            Ok(json_answer(&json!({ "restarting": restarting })))
        }
        _ => {
            let text = "GET or POST only";
            Err(Refused::new(StatusCode::METHOD_NOT_ALLOWED, text))
        }
    }
}

fn enabled(body: &[u8]) -> Option<bool> {
    let all: Map<String, Value> = serde_json::from_slice(body).ok()?;
    all.get("enabled")?.as_bool()
}

fn conflict(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::CONFLICT, text)
}

impl From<No> for Refused {
    fn from(no: No) -> Refused {
        let status = match no {
            No::Layout | No::File => StatusCode::UNPROCESSABLE_ENTITY,
            No::Else(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Refused::new(status, no.to_string())
    }
}

pub struct Live {
    owner: Owner,
    prefs: Prefs,
    push: Arc<dyn Push>,
    times: Times,
    /// Starts the guard. None: only in tests.
    guard: Option<Arc<MakeGuard>>,
    state: Mutex<State>,
    /// Live asks on the Push if it should save.
    asks: Arc<AtomicBool>,
}

/// What the last restart left.
#[derive(Default)]
struct State {
    busy: bool,
    /// what it could not do, until the next one
    step: String,
    /// why Live is not back
    trouble: String,
    old: Vec<look::Process>,
}

/// What a restart does besides Live, and its turn. The order is in the types: `after` can only run
/// when `stopped`, with all that it holds, is gone. So `stopped` can hold the store (`Steady`), and
/// `after` can wait for the store. Then the turn is given back, in any case.
#[must_use]
pub struct Work {
    // dropped in this order
    stopped: Box<dyn FnOnce(Instant) + Send>,
    rest: Rest,
}

/// What is left of `Work` when Live may start.
#[must_use]
pub struct Rest {
    after: Box<dyn FnOnce() + Send>,
    _turn: Busy,
}

impl Work {
    /// `stopped` runs while Live is off, until this moment at most. Not at all if Live did not end.
    /// `after` runs when Live is back or cannot be started.
    pub fn new(
        turn: Busy,
        stopped: impl FnOnce(Instant) + Send + 'static,
        after: impl FnOnce() + Send + 'static,
    ) -> Work {
        Work {
            stopped: Box::new(stopped),
            rest: Rest {
                after: Box::new(after),
                _turn: turn,
            },
        }
    }

    /// Live is off. A panic is only logged: Live must come back.
    pub fn stopped(self, until: Instant) -> Rest {
        let Work { stopped, rest } = self;
        let _ = catch_unwind(AssertUnwindSafe(|| stopped(until)));
        rest
    }

    /// Live did not end, or nothing may be changed.
    pub fn skipped(self) -> Rest {
        self.rest
    }
}

impl Rest {
    /// Once `Live::busy` is false. A panic is only logged.
    pub fn after(self) {
        let Rest { after, _turn } = self;
        let _ = catch_unwind(AssertUnwindSafe(after));
    }
}

/// The switch for plugins in Live's settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scan {
    On,
    Off,
    /// No settings file, or one that we do not know.
    Unknown,
}

impl Live {
    /// Touches nothing.
    pub fn new(owner: Owner) -> Arc<Live> {
        let environment = owner.app.hello.environment.clone();
        let push_display = owner.paths.push_display.clone();
        let app = owner.app.clone();
        let save = Box::new(move || app.save());
        let push = real(environment.clone(), &push_display, save);
        let guard = move |s: &Stack| guard_command(&s.marker, &push_display, &environment);
        Live::with(owner, Arc::new(push), Times::REAL, Some(Arc::new(guard)))
    }

    fn with(
        owner: Owner,
        push: Arc<dyn Push>,
        times: Times,
        guard: Option<Arc<MakeGuard>>,
    ) -> Arc<Live> {
        Arc::new(Live {
            prefs: Prefs::new(&owner.paths.configs, &owner.paths.backup),
            owner,
            push,
            times,
            guard,
            state: Mutex::default(),
            asks: Arc::default(),
        })
    }

    fn stack(&self) -> Stack {
        let marker = self.owner.paths.marker.clone();
        let mut stack = Stack::new(self.push.clone(), self.times, marker);
        stack.guard = self.guard.clone();
        stack.asks = self.asks.clone();
        stack
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn scan(&self) -> Scan {
        let on = self.prefs.find().and_then(|found| self.prefs.read(&found));
        on.map_or(Scan::Unknown, |on| if on { Scan::On } else { Scan::Off })
    }

    /// Live is stopped, or on its way back.
    pub fn busy(&self) -> bool {
        self.lock().busy
    }

    /// A restart waits for an answer on the Push.
    pub fn asks(&self) -> bool {
        self.asks.load(Relaxed)
    }

    /// What the last restart could not do, for the user. "": nothing wrong.
    pub fn trouble(&self) -> String {
        let mut state = self.lock();
        if !state.trouble.is_empty() && !state.busy {
            let mut stack = self.stack();
            stack.old = state.old.clone();
            if stack.came_late() {
                log::line("Live came after all");
                state.trouble.clear();
                stack.unmark();
            }
        }
        format!("{} {}", state.step, state.trouble).trim().into()
    }

    /// For the page.
    fn state(&self) -> Value {
        let mut all = json!({ "state": "unknown" });
        let mut say = |name: &str, value: Value| all[name] = value;
        let plugins = prefs::plugins(&self.owner.paths.vst3);
        let busy = self.busy();
        let error = match self.prefs.find() {
            Ok(found) => {
                say("file", found.path.to_string_lossy().into());
                match self.prefs.read(&found) {
                    Ok(on) => {
                        say("state", if on { "on" } else { "off" }.into());
                        self.trouble()
                    }
                    Err(no) => no.to_string(),
                }
            }
            Err(no) => no.to_string(),
        };
        say("plugins", plugins.into());
        say("busy", busy.into());
        say("asks", self.asks().into());
        if !error.is_empty() {
            say("error", error.into());
        }
        all
    }

    /// The switch of the page. false: it is so already.
    fn switch(self: &Arc<Self>, on: bool) -> Result<bool, Refused> {
        // our own state and all checks first: with the turn, our screen gives way
        match self.owner.now() {
            Now::Nothing => {}
            _ if self.owner.gives_way() => {} // `begin` ends it, after the checks
            now => return Err(self.refuse(&now)),
        }
        if !self.prefs.prepare(on)? {
            return Ok(false);
        }
        let turn = self.owner.begin(Turn::Restart, |now| self.refuse(now))?;
        self.restart(Work::new(turn, |_| {}, || {}), Some(on))?;
        Ok(true)
    }

    fn refuse(&self, now: &Now) -> Refused {
        conflict(match now {
            Now::Starts => STARTS,
            Now::Broken(why) => why,
            Now::Does(Turn::Job) => "A plugin job is running. Try again when it is done.",
            Now::Does(Turn::Restart | Turn::Recover) if self.busy() => {
                "a restart is already running"
            }
            _ => "Something else is being changed. Try again in a moment.",
        })
    }

    /// Checks, then gives Ok before Live stops: half a second for the answer. `scan`: new value of
    /// the switch. Err: nothing of `work` runs, and the turn is given back. Ok: `work` goes to the
    /// thread of the restart, and all of it happens there, see `Work`.
    pub fn restart(self: &Arc<Self>, work: Work, scan: Option<bool>) -> Result<(), Refused> {
        let scan = match scan {
            Some(on) if self.prefs.prepare(on)? => Some(on),
            _ => None,
        };
        if std::mem::replace(&mut self.lock().busy, true) {
            return Err(conflict("a restart is already running"));
        }
        let live = self.clone();
        let thread = thread::Builder::new().name("restart".into());
        // not spawned: `work` is dropped, and with it the turn
        let begun = thread.spawn(move || live.restart_now(work, scan));
        begun.map(drop).map_err(|e| {
            self.lock().busy = false;
            Refused::new(StatusCode::INTERNAL_SERVER_ERROR, format!("restart: {e}"))
        })
    }

    /// Each way out ends in `Rest::after`, once `busy` is false.
    fn restart_now(&self, work: Work, scan: Option<bool>) {
        let (mut work, mut rest) = (Some(work), None);
        let mut stack = self.stack();
        {
            let mut state = self.lock();
            state.step.clear();
            stack.trouble = state.trouble.clone(); // stays until the next start
        }
        let done = catch_unwind(AssertUnwindSafe(|| {
            sleep(self.times.answer);
            if !self.owner.app.link.open() {
                return; // we end. Live runs
            }
            // before the stop: Push app reads it at its start. Off: stays, plugins page may need it
            let category = match scan {
                Some(true) => self.show_category(),
                _ => String::new(),
            };
            stack.restart(|stack, until| {
                if let Some(on) = scan {
                    let step = self.set_flag(on, until);
                    stack.step = format!("{step} {category}").trim().into();
                }
                rest = work.take().map(|work| work.stopped(until));
            });
        }));
        if done.is_err() {
            // our own bug, and Live can be off. Without us the guard takes over: as after our death
            stack = self.stack();
            let _ = catch_unwind(AssertUnwindSafe(|| stack.recover(self.uptime())));
        }
        if stack.step == NEVER_SAVED {
            let lines = ["Live was not restarted.", "Save your Set, then try again."];
            self.owner.app.say(&lines, Duration::from_secs(6));
        }
        self.keep(stack);
        if let Some(rest) = rest.or_else(|| work.map(Work::skipped)) {
            rest.after();
        }
    }

    /// Without its Plugins category, Push does not show what Live scanned. Gives what the page must say.
    fn show_category(&self) -> String {
        let done = plugins::show_category(&self.owner.paths.push_display);
        let Err(e) = done else {
            return String::new();
        };
        log::line(&e);
        sentence(&e)
    }

    /// Gives what the page must say.
    fn set_flag(&self, on: bool, until: Instant) -> String {
        let change = || self.prefs.change(on, until).map_err(|no| no.to_string());
        let done = catch_unwind(AssertUnwindSafe(change));
        let Err(e) = done.unwrap_or_else(|_| Err("Push Manager has a bug here".into())) else {
            return String::new();
        };
        log::line(&format!("scan switch: {e}"));
        let to = if on { "on" } else { "off" };
        format!(
            "Plugin scanning could not be switched {to}: {}",
            sentence(&e)
        )
    }

    fn keep(&self, stack: Stack) {
        *self.lock() = State {
            busy: false,
            step: stack.step.clone(),
            trouble: stack.trouble.clone(),
            old: stack.old.clone(),
        };
    }

    /// Not known: long.
    fn uptime(&self) -> Duration {
        let uptime = look::Proc::default().uptime();
        uptime.unwrap_or(Duration::from_secs(86400))
    }

    /// The marker is there and no boot is under way: `recover` comes before all else. Else empty
    /// places of plugins come first, Live finds them then.
    pub fn is_off(&self) -> bool {
        self.stack().left_off(self.uptime())
    }

    /// For the start of the owner. Marker there: waits for a guard at work, then starts Live if it
    /// does not run. Blocks until it is done.
    ///
    /// Asks `link.turn(Turn::Recover)` itself, not `Owner::begin`: that one refuses until the start is
    /// done. The turn only keeps updates away. So an error (503, or no answer in 5 s) is one line in
    /// the log, and Live is started all the same. Called also when the owner is `Now::Broken`: Live
    /// must come back even if plugins can never work here.
    pub fn recover(&self) {
        self.recover_after(self.uptime());
    }

    fn recover_after(&self, up: Duration) {
        self.prefs.tidy(); // nobody changes the switch before our start is done
        let mut stack = self.stack();
        if !stack.marked() || std::mem::replace(&mut self.lock().busy, true) {
            return;
        }
        let turn = self.owner.app.link.turn(Turn::Recover);
        if let Err(e) = &turn {
            log::line(&format!("Live comes back without the turn: {}", e.text));
        }
        let _ = catch_unwind(AssertUnwindSafe(|| stack.recover(up)));
        self.keep(stack);
    }

    /// When the Live that runs now began. None: it does not run.
    pub fn started(&self) -> Option<SystemTime> {
        SystemTime::now().checked_sub(self.push.age(&self.now()?))
    }

    /// Its process.
    pub fn number(&self) -> Option<u32> {
        Some(self.now()?.number)
    }

    fn now(&self) -> Option<look::Process> {
        let list = self.push.stack().ok()?;
        list.into_iter().find(|p| p.part == look::Part::Live)
    }
}

#[cfg(test)]
mod tests;
