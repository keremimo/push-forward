//! /api/pluginracks: a rack in Push's browser and a parameter file for each plugin.

mod configs;
mod list;
mod params;
mod render;
mod sync;
pub mod top;

use crate::folders::{answer, body, may, method};
use crate::log;
use crate::owner::Owner;
use crate::run::{Run, Stop};
use crate::web::{Refused, work};
use axum::Router;
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::response::Response;
use axum::routing::any;
use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sync::{At, Helpers, Look, Outcome, clear, panicked, sync};
use top::{May, There, Top};

/// All routes are here. false: Go answers them.
pub const READY: bool = true;

/// {"enabled":true}, in our own folder.
const SETTINGS: &str = "settings.json";
/// Of one helper.
const LIMIT: Duration = Duration::from_secs(20);
/// Short: a user loads a new plugin seconds after Live starts, and its parameter file must be there
/// first. One look asks for three times.
const TICK: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 3000 });
/// Of the Push. The time after a cold start belongs to others.
const UPTIME: Duration = Duration::from_secs(30);
/// Live's list could not be read, or a rack is empty just now: once more after this, then after twice as long.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 10_000 });
const AGAIN_MOST: Duration = Duration::from_secs(640);
/// Of a request.
const BODY: usize = 4096;

pub struct Racks {
    owner: Owner,
    may: May,
    look: Box<dyn Look>,
    stop: Stop,
    state: Mutex<State>,
    /// `wanted` or `on` is new
    news: Condvar,
}

#[derive(Default)]
struct State {
    /// None: not read yet. Err: it cannot be read, so racks stay as they are.
    on: Option<Result<bool, String>>,
    /// From the moment that somebody asked for it.
    running: bool,
    /// The next run: true makes racks, false removes them.
    wanted: Option<bool>,
    last: Outcome,
    last_run: Option<SystemTime>,
    /// Times of what we watch, right before the last run.
    seen: Option<Times>,
    /// The last run could not do all: when to try again, and how long that was.
    again: Option<(Instant, Duration)>,
}

/// Live's database is in WAL mode: a new scan is in -wal, the other file changes much later. And the
/// user's folders.
type Times = [Option<SystemTime>; 3];

impl State {
    fn is_on(&self) -> bool {
        matches!(self.on, Some(Ok(true)))
    }
}

impl Racks {
    /// Reads nothing yet: the files can still belong to another one.
    pub fn new(owner: Owner) -> Arc<Racks> {
        let run = Run::helper(LIMIT);
        let stop = run.stop.clone();
        let paths = owner.paths.clone();
        Racks::with(owner, Box::new(Helpers { paths, run }), stop)
    }

    fn with(owner: Owner, look: Box<dyn Look>, stop: Stop) -> Arc<Racks> {
        let link = owner.app.link.clone();
        Arc::new(Racks {
            owner,
            may: Arc::new(move || link.open()),
            look,
            stop,
            state: Mutex::default(),
            news: Condvar::new(),
        })
    }

    /// The files are ours now: the timer begins. Called once, by the start of the owner.
    #[allow(dead_code)] // plugins need it
    pub fn begin(self: &Arc<Self>) {
        let racks = self.clone();
        let begun = thread::Builder::new().name("racks".into());
        if let Err(e) = begun.spawn(move || racks.runs()) {
            log::line(&format!("racks: {e}"));
        }
    }

    /// For a job, as POST does it: saves the switch and starts the run for it. Does not wait for the
    /// run. Asks for no turn: a job has it.
    pub fn switch(self: &Arc<Self>, on: bool) -> Result<(), Refused> {
        let mut state = self.state();
        if state.running {
            return Err(runs());
        }
        let text = json!({ "enabled": on }).to_string();
        self.ours()
            .and_then(|ours| ours.put(SETTINGS, text.as_bytes()))
            .map_err(|e| Refused::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        state.on = Some(Ok(on));
        self.want(state, on);
        Ok(())
    }

    #[allow(dead_code)] // plugins need it
    pub fn is_on(&self) -> bool {
        self.state().is_on()
    }

    fn rebuild(&self) -> Result<(), Refused> {
        let state = self.state();
        if !state.is_on() {
            return Err(Refused::new(StatusCode::CONFLICT, "plugin racks are off"));
        }
        if state.running {
            return Err(runs());
        }
        self.want(state, true);
        Ok(())
    }

    fn want(&self, mut state: MutexGuard<'_, State>, on: bool) {
        state.running = true;
        state.wanted = Some(on);
        self.news.notify_all();
    }

    fn json(&self) -> Value {
        let state = self.state();
        let run = state.last_run.map_or(String::new(), |time| {
            let time = time.duration_since(UNIX_EPOCH).unwrap_or_default();
            let time = log::stamp(time.as_secs());
            time.replace('/', "-").replace(' ', "T") // RFC 3339
        });
        json!({
            "enabled": state.is_on(),
            "last": state.last.json(),
            "last_run": run,
            "running": state.running,
        })
    }

    fn ours(&self) -> Result<Top, String> {
        Top::ours(&self.owner.app, &self.may, &self.owner.paths.racks)
    }

    /// Reads the switch when somebody asks for the first time.
    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.on.is_none() {
            let on = self.read_switch();
            if let Err(e) = &on {
                let why = format!("{SETTINGS}: {e}. Turn the racks on or off once.");
                log::line(&format!("racks: {why}"));
                state.last = Outcome::nothing(why);
                state.last_run = Some(SystemTime::now());
            }
            state.on = Some(on);
        }
        state
    }

    fn read_switch(&self) -> Result<bool, String> {
        // never on: do not make the folder only to look
        if let Err(e) = fs::symlink_metadata(&self.owner.paths.racks)
            && e.kind() == ErrorKind::NotFound
        {
            return Ok(false);
        }
        match self.ours()?.read(SETTINGS, top::MOST)? {
            There::Nothing => Ok(false),
            There::Else => Err("this is not a plain file".into()),
            There::File(text) => {
                let all: Value = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
                let on = all.as_object().map(|all| all.get("enabled"));
                match on.ok_or("not a JSON object")? {
                    None => Ok(false),
                    Some(on) => on.as_bool().ok_or("enabled is not true or false".into()),
                }
            }
        }
    }

    /// The thread of all runs, so there is one at a time. Racks are off: it sleeps until somebody
    /// asks, without a wake-up. It holds no place of `web::work`.
    fn runs(&self) {
        let stop = self.stop.clone();
        let _end = self.owner.app.at_end(move || stop.stop());
        let up = fs::read_to_string("/proc/uptime").unwrap_or_default();
        let up = up.split(' ').next().and_then(|up| up.parse().ok());
        let up = up.map_or(UPTIME, Duration::from_secs_f64);
        let calm = Instant::now() + UPTIME.saturating_sub(up);
        let mut first = true;
        // off was saved, then a cut: once, all that is still there goes
        let mut left = matches!(self.state().on, Some(Ok(false))) && self.has_left();
        // on: the first look is at once, as in Go
        let mut tick = if left { TICK } else { Duration::ZERO };
        while (self.may)() {
            let mut state = self.state();
            if let Some(on) = state.wanted.take() {
                drop(state);
                self.run(on);
                (first, left) = (false, false);
                continue;
            }
            if !state.is_on() && !left {
                drop(self.news.wait(state));
                continue;
            }
            let wait = tick.max(calm.saturating_duration_since(Instant::now()));
            tick = TICK;
            let state = self.news.wait_timeout(state, wait);
            let state = state.unwrap_or_else(PoisonError::into_inner).0;
            if state.running || Instant::now() < calm || self.owner.app.quiet() {
                continue;
            }
            if !state.is_on() {
                if left {
                    self.want(state, false);
                }
                continue;
            }
            let again = state.again.is_some_and(|(at, _)| at <= Instant::now());
            if first || again || state.seen != Some(self.times()) {
                self.want(state, true);
            }
        }
    }

    fn run(&self, on: bool) {
        let times = self.times();
        let work = || match At::new(&self.owner, &self.may) {
            Ok(at) if on => sync(&at, &*self.look),
            Ok(at) => clear(&at),
            Err(e) => Outcome::nothing(e),
        };
        let done = catch_unwind(AssertUnwindSafe(work));
        let done = done.unwrap_or_else(|panic| panicked(&*panic));
        if (self.may)() {
            let error = Some(&done.error).filter(|e| !e.is_empty());
            for e in error.into_iter().chain(&done.errors) {
                log::line(&format!("racks: {e}"));
            }
        }
        let mut state = self.state();
        state.again = done.again.then(|| {
            let wait = state
                .again
                .map_or(AGAIN, |(_, wait)| AGAIN_MOST.min(wait * 2));
            (Instant::now() + wait, wait)
        });
        state.seen = Some(times);
        state.last = done;
        state.last_run = Some(SystemTime::now());
        state.running = false;
    }

    fn has_left(&self) -> bool {
        let paths = &self.owner.paths;
        paths.racks.join(configs::STATE).exists()
            || sync::ROOTS
                .iter()
                .any(|root| paths.library.join(root).join(list::NAME).exists())
    }

    fn times(&self) -> Times {
        let paths = &self.owner.paths;
        let mut wal = paths.database.clone().into_os_string();
        wal.push("-wal");
        [&paths.database, &PathBuf::from(wal), &paths.folders]
            .map(|path| fs::metadata(path).and_then(|m| m.modified()).ok())
    }
}

fn runs() -> Refused {
    Refused::new(StatusCode::CONFLICT, "a run is going")
}

/// They do not ask Go for the turn, as today: racks touch nothing that a job or an update changes.
pub fn routes(racks: Arc<Racks>) -> Router {
    macro_rules! route {
        ($f:path) => {{
            let racks = racks.clone();
            any(async move |request: Request| $f(racks, request).await)
        }};
    }
    Router::new()
        .route("/api/pluginracks", route!(state))
        .route("/api/pluginracks/rebuild", route!(rebuild))
}

async fn state(racks: Arc<Racks>, request: Request) -> Response {
    let done = match *request.method() {
        Method::GET => match may(&racks.owner, false) {
            Ok(()) => work(move || Ok(racks.json())).await,
            Err(e) => Err(e),
        },
        Method::POST => switch(racks, request).await,
        _ => return method("GET or POST required"),
    };
    answer(done)
}

async fn switch(racks: Arc<Racks>, request: Request) -> Result<Value, Refused> {
    may(&racks.owner, true)?;
    let asked = body(request, BODY, &["enabled"]).await?;
    let on = asked["enabled"].as_bool().ok_or_else(|| {
        let text = "bad JSON: enabled must be true or false";
        Refused::new(StatusCode::BAD_REQUEST, text)
    })?;
    work(move || racks.switch(on)).await?;
    Ok(json!({ "enabled": on, "ok": true }))
}

async fn rebuild(racks: Arc<Racks>, request: Request) -> Response {
    if request.method() != Method::POST {
        return method("POST required");
    }
    let done = async {
        may(&racks.owner, true)?;
        work(move || racks.rebuild()).await?;
        Ok(json!({ "ok": true }))
    };
    answer(done.await)
}

#[cfg(test)]
mod tests;
