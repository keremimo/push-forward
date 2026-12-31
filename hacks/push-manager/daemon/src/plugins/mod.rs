//! /api/plugins: installs plugins with their presets. One job at a time, on a thread of its own.
//!
//!     GET  /api/plugins                               rows, job, scan, restart_needed
//!     POST /api/plugins/install      {"id"}           job: plugin and presets of a recipe
//!     POST /api/plugins/add          a form           job: files of the user (upload.rs)
//!     POST /api/plugins/cancel                        stops the job
//!     POST /api/plugins/remove       {"id"}           goes away at the next restart
//!     POST /api/plugins/pack/remove  {"plugin","pack"}
//!     POST /api/plugins/link         {"plugin","on"}  "on" or "": its window edits the one in Live
//!     POST /api/plugins/sleep        {"plugin","on"}  "on" or "": a silent Windows plugin may sleep
//!     POST /api/plugins/leftovers    {"delete"}  what an installer that did not finish left: a job, or keep it
//!     POST /api/plugins/windows      {"on","delete"}  Windows plugins, see windows.rs. On: a job
//!     POST /api/plugins/restart                       restarts Live
//!     /api/plugins/window...                          a plugin's own window, see window.rs

mod add;
mod apply;
pub mod bundles;
pub(crate) mod disk;
pub(crate) mod fetch;
pub(crate) mod helper;
mod install;
mod job;
mod links;
mod originals;
mod packs;
mod recipe;
mod rows;
mod state;
mod store;
mod upload;
pub(crate) mod window;
pub(crate) mod windows;

use crate::folders::{answer, body, go_text, method};
use crate::helpers;
use crate::link::Turn;
use crate::live::{Live, Scan, Work as Restart};
use crate::log;
use crate::owner::{Busy, Now, Owner};
use crate::racks::Racks;
use crate::run::{Run, Stop};
use crate::web::{AtEnd, Refused, bug, route, work};
use crate::winplugins::{self, Windows};
use axum::Router;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use helper::Tools;
use job::{Did, Order, panicked};
use recipe::Recipe;
use rows::{Missing, Row, RowPack};
use rustix::process::setpriority_process;
use serde_json::{Map, Value, json};
use state::{RESTART, State};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use store::{Applied, Store};
use window::NOT_GIVEN;

/// Of a request.
const BODY: usize = 4096;
/// A restart waits so long for another change of ours.
const HOLD: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// Live's list could not be read: not before this again.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 10_000 });
/// Between two tries to end a cut set.
const FINISH: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 60_000 });
/// The Push is on for so long, and we too, before old sets get their originals.
const SETTLED: Duration = Duration::from_secs(if cfg!(test) { 1 << 30 } else { 300 });
const SETTLED_US: Duration = Duration::from_secs(60);
/// Between two looks if somebody needs the Push.
const QUIET: Duration = Duration::from_millis(500);
/// `room` in the answer goes in such steps, down.
const ROOM: u64 = 64 << 20;
/// Of the helper that reads Live's list.
const LIST: Duration = Duration::from_secs(20);

const STARTS: &str = "Push Manager is still starting. Try again in a moment.";
const LIVE: &str = "Live is restarting.";
const HELD: &str = "Something else is being changed. Try again in a moment.";
/// On the Push, after a job that brought plugins.
const NEW: [&str; 2] = [
    "New plugins are ready",
    "Restart Live: Push Manager, SYSTEM, Restart Live",
];
/// In the folder of Push Display. There: Push shows its Plugins category.
pub const FLAG: &str = "show-plugins";

/// Push shows its Plugins category from the next start of the Push app. false: flag is there already,
/// or no Push Display to read it. Err: text for the user.
pub fn show_category(push_display: &Path) -> Result<bool, String> {
    let flag = push_display.join(FLAG);
    if !push_display.is_dir() || fs::metadata(&flag).is_ok() {
        return Ok(false);
    }
    let done = fs::write(&flag, "").map(|()| true);
    done.map_err(|e| format!("Push's own Plugins category could not be turned on: {e}"))
}

/// Live and the racks, for tests to play.
trait Others: Send + Sync {
    fn scan(&self) -> Scan;
    fn busy(&self) -> bool;
    /// The restart waits for an answer on the Push.
    fn asks(&self) -> bool;
    fn trouble(&self) -> String;
    fn restart(&self, work: Restart, scan: Option<bool>) -> Result<(), Refused>;
    fn is_off(&self) -> bool;
    fn recover(&self);
    fn started(&self) -> Option<SystemTime>;
    fn racks_begin(&self);
    fn racks_are_on(&self) -> bool;
    fn racks_on(&self) -> Result<(), Refused>;
}

struct Real(Arc<Live>, Arc<Racks>);

impl Others for Real {
    fn scan(&self) -> Scan {
        self.0.scan()
    }

    fn busy(&self) -> bool {
        self.0.busy()
    }

    fn asks(&self) -> bool {
        self.0.asks()
    }

    fn trouble(&self) -> String {
        self.0.trouble()
    }

    fn restart(&self, work: Restart, scan: Option<bool>) -> Result<(), Refused> {
        self.0.restart(work, scan)
    }

    fn is_off(&self) -> bool {
        self.0.is_off()
    }

    fn recover(&self) {
        self.0.recover();
    }

    fn started(&self) -> Option<SystemTime> {
        self.0.started()
    }

    fn racks_begin(&self) {
        self.1.begin();
    }

    fn racks_are_on(&self) -> bool {
        self.1.is_on()
    }

    fn racks_on(&self) -> Result<(), Refused> {
        self.1.switch(true)
    }
}

/// The job that runs, or the last one. Notes and error stay until the next one; a restart adds to
/// them.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    running: bool,
    stopping: bool,
    /// install, add
    what: &'static str,
    /// of the recipe
    id: String,
    step: String,
    done: u64,
    /// 0: not known
    total: u64,
    notes: Vec<String>,
    error: String,
    /// The installer that needs the user. "": none.
    setup: String,
}

/// All that the page shows.
#[derive(PartialEq)]
struct Shows {
    rows: Vec<Row>,
    job: Shown,
    scan: Scan,
    restart_needed: bool,
    /// Bytes that an upload may have now. None: not known.
    room: Option<u64>,
    restarting: bool,
    asks: bool,
    windows: windows::Shown,
    error: String,
}

/// Times of Live's database and of its -wal file, and when Live started.
type Seen = ([Option<SystemTime>; 2], Option<SystemTime>);

#[derive(Default)]
struct Page {
    job: Shown,
    /// Of the job.
    number: u64,
    stop: Stop,
    /// At the last look into Live's list.
    seen: Option<Seen>,
    looks: bool,
    /// It failed: not before this.
    again: Option<Instant>,
    finishes: bool,
    /// The last try to end a cut set, and what went wrong.
    finished: Option<Instant>,
    finish_error: String,
}

type NewTools = Box<dyn Fn(&Stop) -> Tools + Send + Sync>;
/// Paths in Live's list.
type ReadList = Box<dyn Fn() -> Result<Vec<String>, String> + Send + Sync>;

struct Plugins {
    owner: Owner,
    others: Box<dyn Others>,
    recipes: Result<Vec<Recipe>, String>,
    tools: NewTools,
    list: ReadList,
    limits: upload::Limits,
    /// None: this build has no Wine for the Push.
    wine: Option<Arc<dyn Windows>>,
    /// Its own window for an installer.
    shows: OnceLock<Arc<dyn windows::Shows>>,
    /// Not there: its lock is not ours yet, or it can never be.
    store: OnceLock<Arc<Store>>,
    page: Mutex<Page>,
    /// `old_packs` has the turn: it gives it to all who ask.
    aside: AtomicBool,
    /// The last answer to GET. All in it is looked up each time, only the same text is not made again.
    answered: Mutex<Option<(Shows, Bytes)>>,
}

/// Also begins the start of the owner on a thread of its own, if `hello.owns` says so.
pub fn routes(
    owner: Owner,
    live: Arc<Live>,
    racks: Arc<Racks>,
    wine: Option<Arc<dyn Windows>>,
) -> Router {
    let (link, paths) = (owner.app.link.clone(), owner.paths.clone());
    let tools = move |stop: &Stop| Tools::new(&paths, &link, stop);
    let list = Box::new(read_list(&owner));
    let begins = owner.app.hello.owns("plugins");
    let windows = window::Windows::new(&owner, live.clone());
    let others = Box::new(Real(live.clone(), racks));
    let all = Plugins::new(owner, others, Box::new(tools), list, wine);
    let _ = all.shows.set(windows.clone());
    if all.wine.is_some() {
        let (ours, other) = (all.clone(), all.clone());
        // off: nobody looks for Live
        let find = move || other.windows_are_on().then(|| live.number()).flatten();
        winplugins::watch(find, move || ours.windows_are_on());
    }
    if begins {
        let all = all.clone();
        let begun = thread::Builder::new().name("start".into());
        if let Err(e) = begun.spawn(move || {
            all.start();
            all.old_packs();
        }) {
            log::line(&format!("plugins: {e}"));
        }
    }
    let store = all.clone();
    all.router()
        .merge(windows.router(move || store.store.get().cloned()))
}

fn read_list(owner: &Owner) -> impl Fn() -> Result<Vec<String>, String> + use<> {
    let owner = owner.clone();
    move || {
        let run = Run::helper(LIST);
        let stop = run.stop.clone();
        let _end = owner.app.at_end(move || stop.stop());
        let paths = &owner.paths;
        let all = helpers::listed(&paths.racks, &run, &paths.database)?;
        Ok(all.into_iter().map(|p| p.path).collect())
    }
}

fn no(status: StatusCode, text: impl Into<String>) -> Refused {
    Refused::new(status, text)
}

fn conflict(text: impl Into<String>) -> Refused {
    no(StatusCode::CONFLICT, text)
}

fn failed(text: String) -> Refused {
    no(StatusCode::INTERNAL_SERVER_ERROR, text)
}

fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|panic| panicked(&*panic))
}

/// The job has its turn, and is on the page. Dropped, it ends there: also after a panic, or when its
/// thread never began.
struct Claimed {
    all: Arc<Plugins>,
    turn: Option<Busy>,
    number: u64,
    stop: Stop,
    did: Result<Did, String>,
    _end: AtEnd,
}

impl Drop for Claimed {
    fn drop(&mut self) {
        let did = std::mem::replace(&mut self.did, Err(String::new()));
        self.all.ended(did);
        drop(self.turn.take()); // without the lock of the page
        let mut page = self.all.page();
        if page.number == self.number {
            // now the next one can begin
            page.job.running = false;
            page.job.stopping = false;
        }
    }
}

impl Plugins {
    fn new(
        owner: Owner,
        others: Box<dyn Others>,
        tools: NewTools,
        list: ReadList,
        wine: Option<Arc<dyn Windows>>,
    ) -> Arc<Plugins> {
        Arc::new(Plugins {
            recipes: Recipe::all(&owner.app.hello.recipes),
            owner,
            others,
            tools,
            list,
            limits: upload::LIMITS,
            wine,
            shows: OnceLock::new(),
            store: OnceLock::new(),
            page: Mutex::default(),
            aside: AtomicBool::default(),
            answered: Mutex::default(),
        })
    }

    fn page(&self) -> MutexGuard<'_, Page> {
        self.page.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends what a stop cut short. Live comes back before the slow part. Jobs begin after all of it.
    fn start(&self) {
        let recover = || {
            if let Err(e) = caught(|| self.others.recover()) {
                log::line(&format!("plugins: Live: {e}"));
            }
        };
        let app = &self.owner.app;
        // also with bad recipes: the lock keeps another Push Manager away
        let recipes = self.recipes.clone().unwrap_or_default();
        let store = Store::open(&self.owner.paths, recipes, &app.link, app.steps());
        let store = store.map_err(|e| e.to_string());
        let store = store.and_then(|store| match &self.recipes {
            Ok(_) => Ok(store),
            Err(e) => {
                std::mem::forget(store); // held until we end
                Err(e.clone())
            }
        });
        let store = match store {
            Ok(store) => store,
            Err(e) => {
                let e = format!("Plugins cannot be installed on this system: {e}");
                log::line(&format!("plugins: {e}"));
                recover();
                return self.owner.started(Err(e));
            }
        };
        if let Some(wine) = &self.wine {
            store.set_wine(wine.clone());
        }
        if let Some(shows) = self.shows.get() {
            store.set_shows(shows.clone());
        }
        let _ = self.store.set(store.clone());
        let fill = || self.begins("empty places", || store.fill_empty());
        // Live finds a plugin only if it is in place before. But it never waits for that when it is off
        if caught(|| self.others.is_off()).unwrap_or(false) {
            recover();
            fill();
        } else {
            fill();
            recover();
        }
        helper::end_left_over(&self.owner.paths); // else it writes into what we empty now
        winplugins::end_dead();
        if let Some(wine) = self.wine.clone() {
            // up to 2.6 GB of a cut: slowly, and nobody waits
            let begun = thread::Builder::new().name("wine".into()).spawn(move || {
                let _ = setpriority_process(None, 19); // this thread
                wine.clean_up();
            });
            if let Err(e) = begun {
                log::line(&format!("wine: {e}"));
            }
        }
        self.begins("clean up", || store.clean_up());
        self.others.racks_begin();
        self.owner.started(Ok(()));
    }

    /// Nobody waits for Live or for a job.
    fn idle(&self) -> bool {
        self.owner.now() == Now::Nothing && !self.others.busy() && !self.page().job.running
    }

    /// Gives sets of before their originals, see originals.rs. Late, slowly, one set at a time, and
    /// each one begins again when somebody needs the turn. Trouble is only for the log.
    fn old_packs(&self) {
        let app = &self.owner.app;
        let Some(store) = self.store.get().filter(|_| !app.hello.read_only) else {
            return;
        };
        let _ = setpriority_process(None, 19); // this thread
        let up = || {
            let up = fs::read_to_string("/proc/uptime").unwrap_or_default();
            let up = up.split('.').next().and_then(|up| up.parse().ok());
            Duration::from_secs(up.unwrap_or(0))
        };
        let begun = Instant::now();
        // false: we end
        let quiet = || {
            while begun.elapsed() < SETTLED_US || up() < SETTLED || !self.idle() {
                if !app.link.open() {
                    return false;
                }
                thread::sleep(QUIET);
            }
            app.link.open()
        };
        if !quiet() {
            return;
        }
        store.tidy_originals();
        for p in store.without_originals() {
            while quiet() {
                let Ok(turn) = self.begin(Turn::Job) else {
                    thread::sleep(QUIET);
                    continue;
                };
                let stop = Stop::default();
                let ends = stop.clone();
                let _end = app.at_end(move || ends.stop());
                let order = Order {
                    store,
                    tools: (self.tools)(&stop),
                    stop: stop.clone(),
                    report: Box::new(|_, _, _| {}),
                    limits: job::LIMITS,
                };
                let way = self.owner.yields(&stop);
                self.aside.store(true, Relaxed);
                let done = caught(|| originals::old_pack(order, &p)).and_then(|done| done);
                self.aside.store(false, Relaxed);
                drop((way, turn));
                if done.is_err() && stop.stopped() {
                    continue;
                }
                if let Err(e) = done {
                    log::line(&format!("plugins: originals of {}: {e}", p.name));
                }
                break;
            }
        }
    }

    /// Trouble at the start is only for the log.
    fn begins(&self, what: &str, f: impl FnOnce() -> Applied) {
        let done = caught(f).unwrap_or_else(|error| Applied {
            error,
            ..Applied::default()
        });
        self.add_notes(&done.notes);
        if !done.error.is_empty() {
            log::line(&format!("plugins: {what}: {}", done.error));
        }
    }

    fn add_notes(&self, notes: &[String]) {
        for note in notes {
            log::line(&format!("plugins: {note}"));
        }
        self.page().job.notes.extend_from_slice(notes);
    }

    /// Those that begin so.
    fn forget_error(&self, start: &str) {
        let error = &mut self.page().job.error;
        let all = error.split("; ").filter(|e| !e.starts_with(start));
        *error = all.collect::<Vec<_>>().join("; ");
    }

    fn add_error(&self, e: &str) {
        if e.is_empty() {
            return;
        }
        log::line(&format!("plugins: {e}"));
        let error = &mut self.page().job.error;
        if !error.is_empty() {
            error.push_str("; ");
        }
        error.push_str(e);
    }

    fn router(self: Arc<Self>) -> Router {
        macro_rules! post {
            ($f:expr) => {{
                let all = self.clone();
                route(async move |request: Request| all.post(request, $f).await)
            }};
        }
        let all = self.clone();
        let get = async move |request: Request| {
            if *request.method() != Method::GET {
                return method("GET required");
            }
            match work(move || Ok(all.text(all.look()))).await {
                Ok(text) => ([(CONTENT_TYPE, "application/json")], text).into_response(),
                Err(e) => answer(Err(e)),
            }
        };
        Router::new()
            .route("/api/plugins", route(get))
            .route("/api/plugins/install", post!(Plugins::install))
            .route("/api/plugins/add", post!(Plugins::add))
            .route("/api/plugins/cancel", post!(Plugins::cancel))
            .route("/api/plugins/remove", post!(Plugins::remove))
            .route("/api/plugins/link", post!(Plugins::link))
            .route("/api/plugins/sleep", post!(Plugins::sleep))
            .route("/api/plugins/windows", post!(Plugins::switch_windows))
            .route("/api/plugins/leftovers", post!(Plugins::leftovers))
            .route("/api/plugins/pack/remove", post!(Plugins::remove_pack))
            .route("/api/plugins/restart", post!(Plugins::restart))
    }

    async fn post<F: Future<Output = Result<Value, Refused>>>(
        self: &Arc<Self>,
        request: Request,
        f: impl FnOnce(Arc<Self>, Request) -> F,
    ) -> Response {
        if *request.method() != Method::POST {
            return method("POST required");
        }
        if self.owner.app.hello.read_only {
            return answer(Err(no(StatusCode::FORBIDDEN, "read-only mode")));
        }
        answer(f(self.clone(), request).await)
    }

    /// GET: writes nothing, waits for no job. The page asks every second.
    fn look(self: &Arc<Self>) -> Shows {
        let mut job = self.page().job.clone();
        if job.running && !job.stopping {
            job.setup = self.shows.get().map(|s| s.waits()).unwrap_or_default();
        }
        let (now, restarting) = (self.owner.now(), self.others.busy());
        let (mut rows, mut state) = (Vec::new(), Arc::<State>::default());
        let mut error = String::new();
        match (&now, self.store.get()) {
            (Now::Broken(why), _) => error.clone_from(why),
            (_, None) => error = STARTS.into(),
            (_, Some(store)) => match store.look() {
                Err(e) => error = e,
                Ok(now_there) => {
                    state = now_there;
                    rows = store.rows(&state);
                    if job.running {
                        // it may be getting them
                        rows.iter_mut().for_each(|r| r.missing = Missing::default());
                    }
                    let idle = now == Now::Nothing && !job.running && !restarting;
                    if idle && !self.owner.app.hello.read_only {
                        if state.pending.is_some() {
                            error = self.finish(store);
                        }
                        if state.in_phase(&[RESTART]) {
                            self.look_for_plugins(store);
                        }
                    }
                }
            },
        }
        let error = format!("{} {error}", self.others.trouble());
        let store = self.store.get();
        Shows {
            rows,
            job,
            scan: self.others.scan(),
            restart_needed: store.is_some_and(|s| s.needs_restart(&state) || s.links_wait()),
            restarting,
            // in steps, so that the answer stays the same for a while
            room: store.and_then(|s| Some(s.spare().ok()? / ROOM * ROOM)),
            asks: self.others.asks(),
            windows: store.map(|s| s.windows_shown(&state)).unwrap_or_default(),
            error: error.trim().into(),
        }
    }

    fn text(&self, shows: Shows) -> Bytes {
        let mut last = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, text)) = last.as_ref().filter(|(before, _)| *before == shows) {
            return text.clone();
        }
        let text = Bytes::from(go_text(&shows.json(), 2) + "\n");
        *last = Some((shows, text.clone()));
        text
    }

    /// A cut set blocks every change. Tries to end it, not often, and gives what the last try said.
    fn finish(self: &Arc<Self>, store: &Arc<Store>) -> String {
        let mut page = self.page();
        let waits = page.finished.is_some_and(|then| then.elapsed() < FINISH);
        if !page.finishes && !waits {
            page.finishes = true;
            let (all, store) = (self.clone(), store.clone());
            let begun = thread::Builder::new().spawn(move || {
                let done = caught(|| store.finish()).and_then(|done| done);
                let mut page = all.page();
                page.finishes = false;
                page.finished = Some(Instant::now());
                page.finish_error = done.err().unwrap_or_default();
            });
            page.finishes = begun.is_ok();
        }
        page.finish_error.clone()
    }

    fn database(&self) -> Seen {
        let time = |path: PathBuf| fs::metadata(path).ok()?.modified().ok();
        let file = &self.owner.paths.database;
        let mut wal = file.clone().into_os_string();
        wal.push("-wal");
        let times = [time(file.clone()), time(wal.into())];
        (times, self.others.started())
    }

    /// The user can switch the Push off and on: Live finds new plugins then too, and nobody tells us.
    /// Asks Live's list in the background, once for each change of it.
    fn look_for_plugins(self: &Arc<Self>, store: &Arc<Store>) {
        let now = self.database();
        // no list, or no Live that could have read it
        let (true, Some(started)) = (now.0.iter().any(Option::is_some), now.1) else {
            return;
        };
        let mut page = self.page();
        let waits = page.again.is_some_and(|again| Instant::now() < again);
        let news = page.again.is_some() || page.seen != Some(now);
        if page.looks || waits || !news {
            return;
        }
        page.looks = true;
        page.seen = Some(now);
        let (all, store) = (self.clone(), store.clone());
        let begun = thread::Builder::new().spawn(move || {
            let done = caught(|| store.seen_by_live(&(all.list)()?, started));
            let done = done.and_then(|done| done);
            let mut page = all.page();
            page.looks = false;
            page.again = done.is_err().then(|| Instant::now() + AGAIN);
            drop(page);
            if let Err(e) = done {
                log::line(&format!("plugins: Live's plugin list: {e}"));
            }
        });
        if begun.is_err() {
            page.looks = false;
            page.seen = None;
        }
    }

    /// Our own state first, then the turn. Blocks.
    fn begin(&self, what: Turn) -> Result<Busy, Refused> {
        let live = || conflict(LIVE);
        if self.aside.load(Relaxed) {
            self.owner.clear_the_way();
        }
        if self.owner.now() == Now::Nothing && self.others.busy() {
            return Err(live());
        }
        self.owner.begin(what, |was| match was {
            Now::Broken(why) => no(StatusCode::SERVICE_UNAVAILABLE, why.clone()),
            Now::Starts => conflict(STARTS),
            Now::Does(Turn::Job) => conflict("Another job is running."),
            _ if self.others.busy() => live(),
            _ => conflict(HELD),
        })
    }

    fn store(&self) -> Result<Arc<Store>, Refused> {
        self.store.get().cloned().ok_or_else(|| conflict(STARTS))
    }

    fn claim(
        self: &Arc<Self>,
        what: &'static str,
        id: &str,
        step: &str,
    ) -> Result<Claimed, Refused> {
        let turn = self.begin(Turn::Job)?;
        let stop = Stop::default();
        let end = stop.clone();
        let end = self.owner.app.at_end(move || end.stop());
        let mut page = self.page();
        page.number += 1;
        page.stop = stop.clone();
        page.job = Shown {
            running: true,
            what,
            id: id.into(),
            step: step.into(),
            ..Shown::default()
        };
        Ok(Claimed {
            all: self.clone(),
            turn: Some(turn),
            number: page.number,
            stop,
            did: Err("The job could not begin.".into()),
            _end: end,
        })
    }

    fn report(&self, step: &str, done: u64, total: u64) {
        let job = &mut self.page().job;
        if job.step != step {
            job.step = step.into();
        }
        (job.done, job.total) = (done, total);
    }

    /// What it did stays on the page until the next job.
    fn ended(&self, did: Result<Did, String>) {
        let seen = self.database(); // only a later change can come from a restart
        let mut page = self.page();
        let job = &mut page.job;
        job.step.clear();
        (job.done, job.total) = (0, 0);
        match did {
            Ok(did) => {
                job.notes.extend(did.notes);
                if !did.plugins.is_empty() {
                    self.owner.app.say(&NEW, Duration::from_secs(6));
                    page.seen = Some(seen);
                }
            }
            Err(e) => {
                log::line(&format!("plugins: {}: {e}", job.what));
                job.error = e;
            }
        }
    }

    /// `f` on the thread of the job. `always`: turn on what plugins need, also when none came in.
    fn run(
        claimed: Claimed,
        always: bool,
        f: impl FnOnce(Order) -> Result<Did, String> + Send + 'static,
    ) -> Result<Value, Refused> {
        let go = move || {
            let mut claimed = claimed;
            let all = claimed.all.clone();
            let reports = all.clone();
            let done = caught(|| {
                let store = all.store().map_err(|e| e.text)?;
                let mut did = f(Order {
                    store: &store,
                    tools: (all.tools)(&claimed.stop),
                    stop: claimed.stop.clone(),
                    report: Box::new(move |step, done, total| reports.report(step, done, total)),
                    limits: job::LIMITS,
                })?;
                if always || !did.plugins.is_empty() {
                    // it is in: a panic here takes nothing back
                    match caught(|| all.turn_on()) {
                        Ok(notes) => did.notes.extend(notes),
                        Err(e) => did.notes.push(e),
                    }
                }
                Ok(did)
            });
            claimed.did = done.and_then(|done| done);
            drop(claimed); // shows it, and gives the turn back
        };
        let begun = thread::Builder::new().name("job".into()).spawn(go);
        begun.map_err(|e| failed(format!("The job could not begin: {e}")))?;
        Ok(json!({ "ok": true }))
    }

    /// Without these two a plugin is installed and does not show on Push. Says what changed, and what
    /// could not be done.
    fn turn_on(&self) -> Vec<String> {
        let mut notes = Vec::new();
        let folder = &self.owner.paths.push_display;
        if !folder.is_dir() {
            let text = "Push Display is not installed, so Push does not show its Plugins category.";
            notes.push(text.into());
        }
        match show_category(folder) {
            Ok(true) => {
                notes.push("Push's own Plugins category is on from the next restart.".into())
            }
            Ok(false) => {}
            Err(e) => notes.push(e),
        }
        if !self.others.racks_are_on() {
            notes.push(match self.others.racks_on() {
                Ok(()) => "Racks and encoders on Push are on now.".into(),
                Err(e) => {
                    format!(
                        "Racks and encoders on Push could not be turned on: {}",
                        e.text
                    )
                }
            });
        }
        notes
    }

    async fn install(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        let [id] = texts(request, ["id"]).await?;
        if let Now::Broken(why) = self.owner.now() {
            return Err(no(StatusCode::SERVICE_UNAVAILABLE, why)); // the list can be what is broken
        }
        let all = self.recipes.as_deref().unwrap_or_default();
        let r = all.iter().find(|r| r.id == id).cloned();
        let unknown = || {
            no(
                StatusCode::NOT_FOUND,
                "There is no such plugin in the list.",
            )
        };
        let r = r.ok_or_else(unknown)?;
        work(move || {
            let claimed = self.claim("install", &r.id, "Starting")?;
            Plugins::run(claimed, true, move |order| install::install(order, &r))
        })
        .await
    }

    /// The answer comes when the files are stored. The job goes on.
    async fn add(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        // a task of its own: also when the client has gone, it comes to its end
        let done = tokio::spawn(self.receive(request)).await;
        done.unwrap_or_else(|_| Err(failed("Push Manager has a bug here, see its log".into())))
    }

    async fn receive(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        // claimed before the body is read: two uploads would fill the disk
        let all = self.clone();
        let mut claimed = work(move || all.claim("add", "", "Uploading")).await?;
        let store = self.store()?;
        let (head, body) = request.into_parts();
        let total = head.headers.get(CONTENT_LENGTH);
        let total = total.and_then(|n| n.to_str().ok()?.parse().ok());
        let total = total.unwrap_or(0);
        let kind = head.headers.get(CONTENT_TYPE);
        let coming = upload::Coming {
            kind: kind.map_or(Vec::new(), |kind| kind.as_bytes().to_vec()),
            size: total,
            limits: self.limits,
            stop: claimed.stop.clone(),
            told: Box::new(move |done| self.report("Uploading", done, total)),
            body,
        };
        match upload::receive(store, coming).await {
            // here, it only begins a thread: `work` could say that all places are taken
            Ok(folder) => Plugins::run(claimed, false, move |order| add::add(order, folder)),
            Err(e) => {
                claimed.did = Err(e.text.clone());
                let _ = work(move || {
                    drop(claimed);
                    Ok(())
                })
                .await;
                Err(e)
            }
        }
    }

    async fn cancel(self: Arc<Self>, _: Request) -> Result<Value, Refused> {
        work(move || {
            let mut page = self.page();
            if !page.job.running {
                return Err(conflict("No job is running."));
            }
            page.job.stopping = true;
            let stop = page.stop.clone();
            drop(page);
            stop.stop();
            Ok(json!({ "ok": true }))
        })
        .await
    }

    async fn remove(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        let [id] = texts(request, ["id"]).await?;
        work(move || {
            let _turn = self.begin(Turn::Change)?;
            match self.store()?.mark_remove(&id).map_err(failed)? {
                true => Ok(json!({ "ok": true })),
                false => Err(no(
                    StatusCode::NOT_FOUND,
                    "This plugin was not installed by Push Manager.",
                )),
            }
        })
        .await
    }

    /// Works after the next restart of Live.
    async fn link(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        let [plugin, on] = texts(request, ["plugin", "on"]).await?;
        work(move || {
            let _turn = self.begin(Turn::Change)?;
            let done = self.store()?.set_link(&plugin, on == "on");
            done.map_err(failed)?;
            Ok(json!({ "ok": true }))
        })
        .await
    }

    /// Works when Live loads the plugin the next time.
    async fn sleep(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        let [plugin, on] = texts(request, ["plugin", "on"]).await?;
        work(move || {
            let _turn = self.begin(Turn::Change)?;
            let done = self.store()?.set_sleep(&plugin, on == "on");
            done.map_err(failed)?;
            Ok(json!({ "ok": true }))
        })
        .await
    }

    /// On: a job, it can take minutes. Off: at the next restart of Live. Off with `delete`: all of it
    /// goes too, at once if no plugin of it is in the plugin folder.
    async fn switch_windows(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        let all = body(request, BODY, &["on", "delete"]).await?;
        let (Some(on), Some(delete)) = (all["on"].as_bool(), all["delete"].as_bool()) else {
            let text = "bad JSON: on and delete must be true or false";
            return Err(no(StatusCode::BAD_REQUEST, text));
        };
        work(move || match on {
            true => self.windows_on(),
            false => self.windows_off(delete),
        })
        .await
    }

    async fn leftovers(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        let all = body(request, BODY, &["delete"]).await?;
        let Some(delete) = all["delete"].as_bool() else {
            let text = "bad JSON: delete must be true or false";
            return Err(no(StatusCode::BAD_REQUEST, text));
        };
        work(move || {
            let none = || conflict("This version of Push Manager cannot run Windows plugins.");
            let wine = self.store()?.wine().cloned().ok_or_else(none)?;
            if !delete {
                let _turn = self.begin(Turn::Change)?;
                wine.keep().map_err(failed)?;
                return Ok(json!({ "ok": true }));
            }
            let claimed = self.claim("leftovers", "", "Deleting what the installer left")?;
            Plugins::run(claimed, false, move |order| {
                let stop = || order.stop.stopped();
                let done = wine.sweep(&stop);
                if stop() {
                    return Err("The job was stopped.".into());
                }
                done.map_err(|e| format!("Not all could be deleted: {e}"))?;
                Ok(Did::default())
            })
        })
        .await
    }

    fn windows_are_on(&self) -> bool {
        self.store.get().is_some_and(|store| store.switch().on)
    }

    fn windows_on(self: &Arc<Self>) -> Result<Value, Refused> {
        let none = || conflict("This version of Push Manager cannot run Windows plugins.");
        let wine = self.store()?.wine().cloned().ok_or_else(none)?;
        let on = windows::Switch {
            on: true,
            delete: false,
        };
        if wine.ready() {
            let _turn = self.begin(Turn::Change)?;
            self.store()?.set_switch(on).map_err(failed)?;
            return Ok(json!({ "ok": true }));
        }
        let claimed = self.claim("windows", "", "Starting")?;
        Plugins::run(claimed, false, move |order| {
            if !wine.installed() {
                let room = order.store.room();
                room.map_err(|e| format!("Push cannot do this now: {e}"))?;
            }
            let stop = || order.stop.stopped();
            let done = wine.turn_on(&stop, &order.report);
            if stop() {
                return Err("The job was stopped.".into());
            }
            done.map_err(|e| format!("Windows plugins could not be turned on: {e}"))?;
            order.store.set_switch(on)?;
            Ok(Did::default())
        })
    }

    fn windows_off(self: &Arc<Self>, delete: bool) -> Result<Value, Refused> {
        let new = windows::Switch { on: false, delete };
        let store = self.store()?;
        if !delete || !store.can_delete_wine() {
            let _turn = self.begin(Turn::Change)?;
            store.set_switch(new).map_err(failed)?;
            return Ok(json!({ "ok": true }));
        }
        if !store.wine_is_free() {
            return Err(conflict(windows::WINDOW_OPEN));
        }
        let claimed = self.claim("windows", "", "Deleting Wine")?;
        store.set_switch(new).map_err(failed)?;
        Plugins::run(claimed, false, move |order| {
            let done = order.store.tidy();
            match done.error.is_empty() {
                true => Ok(Did {
                    notes: done.notes,
                    ..Did::default()
                }),
                false => Err(done.error),
            }
        })
    }

    async fn remove_pack(self: Arc<Self>, request: Request) -> Result<Value, Refused> {
        let [plugin, pack] = texts(request, ["plugin", "pack"]).await?;
        work(move || {
            let _turn = self.begin(Turn::Change)?;
            let store = self.store()?;
            let kept = store.remove_pack(&plugin, &pack).map_err(failed)?;
            store.tidy_originals();
            let unknown = || format!("there is no pack {pack} for {plugin}");
            let kept = kept.ok_or_else(|| no(StatusCode::NOT_FOUND, unknown()))?;
            Ok(json!({ "kept": kept, "ok": true })) // changed by the user
        })
        .await
    }

    /// Plugins go in and out while Live is off. Turns the scan on if it is off and one of ours needs it.
    async fn restart(self: Arc<Self>, _: Request) -> Result<Value, Refused> {
        work(move || {
            let turn = self.begin(Turn::Restart)?;
            let store = self.store()?;
            let state = store.load().map_err(failed)?;
            let needs = store.needs_scan(&state);
            let scan = (needs && self.others.scan() == Scan::Off).then_some(true);
            // now: nothing may wait for it when Live is off
            let steady = store.hold(HOLD).map_err(conflict)?;
            let newest = Arc::new(Mutex::new(None));
            let (all, found) = (self.clone(), newest.clone());
            let with = store.clone();
            let stopped = move |until| {
                match caught(|| steady.apply(until)) {
                    Ok(done) => {
                        all.add_notes(&done.notes);
                        all.add_error(&done.error);
                        *found.lock().unwrap_or_else(PoisonError::into_inner) = Some(done.newest);
                    }
                    Err(e) => all.add_error(&e),
                }
                all.forget_error(NOT_GIVEN); // of the restart before
                let given = caught(|| with.give_settings(until)).and_then(|given| given);
                all.add_error(&given.err().unwrap_or_default());
            };
            let all = self.clone();
            let after = move || {
                let newest = newest.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(names) = newest {
                    all.owner.app.link.newest(&names);
                }
                // slow: Live is back
                match caught(|| store.tidy()) {
                    Ok(done) => {
                        all.add_notes(&done.notes);
                        all.add_error(&done.error);
                    }
                    Err(e) => all.add_error(&e),
                }
                store.tidy_originals();
            };
            self.others
                .restart(Restart::new(turn, stopped, after), scan)?;
            Ok(json!({ "ok": true }))
        })
        .await
    }
}

/// The fields of a small request, all of them text.
async fn texts<const N: usize>(request: Request, keys: [&str; N]) -> Result<[String; N], Refused> {
    let all = texts_of(request, BODY, &keys).await?;
    all.try_into().map_err(|_| bug())
}

/// As many as `keys`.
async fn texts_of(request: Request, most: usize, keys: &[&str]) -> Result<Vec<String>, Refused> {
    let all = body(request, most, keys).await?;
    if let Some(key) = keys.iter().find(|key| !all[**key].is_string()) {
        let text = format!("bad JSON: {key} is not a text");
        return Err(no(StatusCode::BAD_REQUEST, text));
    }
    let text = |key: &&str| all[*key].as_str().unwrap_or_default().into();
    Ok(keys.iter().map(text).collect())
}

impl Shows {
    fn json(&self) -> Value {
        let mut all = json!({
            "rows": self.rows.iter().map(row).collect::<Vec<_>>(),
            "job": shown(&self.job),
            "scan": match self.scan {
                Scan::On => "on",
                Scan::Off => "off",
                Scan::Unknown => "unknown",
            },
            "restart_needed": self.restart_needed,
            "asks": self.asks,
            "restarting": self.restarting,
            "room": self.room,
            "windows": {
                "on": self.windows.on,
                "ready": self.windows.ready,
                "installed": self.windows.installed,
                "bytes": self.windows.bytes,
                "download": winplugins::DOWNLOAD,
                "waits": self.windows.waits,
            },
            "error": self.error,
        });
        if self.windows.settings {
            all["windows"]["settings"] = true.into();
        }
        if self.windows.old {
            all["windows"]["old"] = true.into();
        }
        if !self.windows.left.is_empty() {
            let left = self.windows.left.iter();
            let left = left.map(|(name, bytes)| json!({ "name": name, "bytes": bytes }));
            all["windows"]["left"] = left.collect();
        }
        all
    }
}

fn shown(job: &Shown) -> Value {
    let mut all = json!({
        "running": job.running,
        "stopping": job.stopping,
        "what": job.what,
        "id": job.id,
        "step": job.step,
        "done": job.done,
        "total": job.total,
        "notes": job.notes,
        "error": job.error,
    });
    if !job.setup.is_empty() {
        all["setup"] = job.setup.as_str().into();
    }
    all
}

fn row(row: &Row) -> Value {
    let pack = |p: &RowPack| {
        json!({
            "plugin": p.plugin,
            "name": p.name,
            "source": p.source,
            "count": p.count,
            "same": p.same,
        })
    };
    json!({
        "id": row.id,
        "name": row.name,
        "kind": row.kind,
        "size": row.size,
        "hosts": row.hosts,
        "homepage": row.homepage,
        "phase": row.phase,
        "managed": row.managed,
        "installed": row.installed,
        "recipe": row.recipe,
        "windows": row.windows,
        "sleep": row.sleep.iter().map(|(bundle, on)| (bundle.clone(), Value::Bool(*on))).collect::<Map<_, _>>(),
        "packs": row.packs.iter().map(pack).collect::<Vec<_>>(),
        "missing": {
            "names": row.missing.names,
            "size": row.missing.size,
            "hosts": row.missing.hosts,
            "removed": row.missing.removed,
        },
    })
}

#[cfg(test)]
mod tests;
