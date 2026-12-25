//! Updates of Push Hack itself: the look for a new release, its install, and the routes
//! /api/update/*. Plan: plans/2026-10-20-push-hack-self-update.md.
//!
//! An update cut at any point leaves a Push that starts: `swap` has the order, `finish` the way back.

mod apply;
mod check;
pub mod finish;
mod layout;
mod settings;
pub mod sign;
mod swap;

use crate::folders::go_letters;
use crate::link::{Link, Turn};
use crate::live::look::Proc;
use crate::run::how;
use crate::short::{output, start};
use crate::system::json_answer;
use crate::web::{App, Refused, work};
use crate::{clock, log};
use axum::Router;
use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use check::{Checker, TOO_SOON};
use finish::Outcome;
use rustix::fs::statvfs;
use rustix::rand::{GetRandomFlags, getrandom};
use serde_json::{Map, Value, json};
use settings::Settings;
use sign::Key;
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};
use tokio::sync::oneshot;

/// All routes are here.
pub const READY: bool = true;

/// Refusals that the user reads.
pub const NO_ADDRESS: &str = "This build has no update address";
pub const NEEDS_INSTALLER: &str = "This version needs the installer on a computer";
pub const NO_LAYOUT: &str = "This version does not say which layout it needs, so it was not installed. Nothing was changed.";
pub const HOOK_MISMATCH: &str =
    "this release needs a new display hook: restart Push first, then update";
const BUSY: &str = "an update is already running";
const NOT_NEWEST: &str = "that is not the newest release";

/// What Go says about this slice, in hello. All paths are absolute.
#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    /// Of the list of releases. "": this build never updates.
    pub url: String,
    /// For the User-Agent.
    pub slug: String,
    /// Public keys, built into Go's half. See `sign::built_in`.
    pub release_keys: String,
    pub bench_keys: String,
    /// <push-hack>/update
    pub dir: PathBuf,
    /// <push-hack>/hacks
    pub hacks: PathBuf,
    pub logs: PathBuf,
    /// Where the Remote Script PushHack goes.
    pub script: PathBuf,
    /// /etc/init.d. Only read.
    pub init: PathBuf,
}

impl Paths {
    pub fn read(from: &Value) -> Option<Paths> {
        let text = |key: &str| from[key].as_str().map(String::from);
        let path = |key: &str| text(key).map(PathBuf::from).filter(|p| p.is_absolute());
        Some(Paths {
            url: text("url")?,
            slug: text("slug")?,
            release_keys: text("release_keys")?,
            bench_keys: text("bench_keys")?,
            dir: path("dir")?,
            hacks: path("hacks")?,
            logs: path("logs")?,
            script: path("script")?,
            init: path("init")?,
        })
    }
}

/// What the look, the install and the way back share. Fixed.
pub struct Setup {
    /// This program's release. "dev" never updates.
    pub installed: String,
    pub slug: String,
    pub url: String,
    pub dir: PathBuf,
    /// Of `check`.
    pub state: PathBuf,
    pub keys: Vec<Key>,
    /// All addresses of a release start with one of these. The signature decides, not the address: the
    /// repo can get a new name.
    pub allowed: Vec<String>,
    /// Name in the release, and its place here, for each of `swap::ORDER`.
    pub targets: Vec<(&'static str, PathBuf)>,
    pub script: Option<PathBuf>,
    pub settings: Settings,
    pub machine: Box<dyn Machine>,
}

impl Setup {
    fn new(app: &App, paths: &Paths) -> Setup {
        let installed = app.hello.version.clone();
        let keys = sign::built_in(&installed, &paths.release_keys, &paths.bench_keys);
        let keys = keys.unwrap_or_else(|e| {
            log::line(&format!("no update can be installed: {e}"));
            Vec::new()
        });
        let mut allowed = vec!["https://github.com/".to_owned()];
        // state.json is from the original and our old builds: never read, their releases are not ours.
        // Bench has its own file: its versions are not "newest seen" for others
        let state = match sign::is_bench(&installed) {
            true => {
                let host = paths.url.split_once("://").and_then(|(scheme, rest)| {
                    let host = rest
                        .split(['/', '?', '#'])
                        .next()
                        .filter(|h| !h.is_empty())?;
                    Some(format!("{scheme}://{host}/"))
                });
                allowed.extend(host);
                "release-state-bench.json"
            }
            false => "release-state.json",
        };
        Setup {
            slug: paths.slug.clone(),
            url: paths.url.clone(),
            dir: paths.dir.clone(),
            state: paths.dir.join(state),
            keys,
            allowed,
            targets: swap::ORDER.map(|p| (p, paths.hacks.join(p))).into(),
            script: Some(paths.script.clone()),
            settings: Settings::open(paths.dir.join("settings.json")),
            machine: Box::new(Real {
                paths: paths.clone(),
                environment: app.hello.environment.clone(),
            }),
            installed,
        }
    }

    fn target(&self, path: &str) -> Option<&Path> {
        let found = self.targets.iter().find(|(name, _)| *name == path);
        found.map(|(_, dest)| dest.as_path())
    }

    fn allows(&self, url: &str) -> Result<(), String> {
        match self.allowed.iter().any(|start| url.starts_with(start)) {
            true => Ok(()),
            false => Err(format!("{url} is not an allowed download address")),
        }
    }
}

/// The Push itself. Tests have their own.
pub trait Machine: Send + Sync {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
    /// Number of the installed service scripts, see `layout`.
    fn layout(&self) -> i64;
    /// What a program says to -version.
    fn version_of(&self, program: &Path) -> Result<String, String>;
    /// Version of the display hook that Push3 has loaded, if any.
    fn loaded_hook(&self) -> Option<u32>;
    /// Free bytes. None: not known.
    fn free(&self, folder: &Path) -> Option<u64>;
    fn start_helper(&self, program: &Path) -> Result<apply::End, String>;
}

struct Real {
    paths: Paths,
    /// Of Push Manager: the helper starts the next one.
    environment: Vec<String>,
}

impl Machine for Real {
    fn layout(&self) -> i64 {
        let ids = ["push-manager", "push-catalog", "push-display"];
        layout::installed(&ids.map(|id| self.paths.init.join(format!("push-hack-{id}"))))
    }

    fn version_of(&self, program: &Path) -> Result<String, String> {
        let mut command = Command::new(program);
        command.arg("-version");
        let said = output(command, false, Duration::from_secs(10));
        said.map(|said| said.trim().into()).map_err(|(how, _)| how)
    }

    fn loaded_hook(&self) -> Option<u32> {
        let framebuf = self.paths.hacks.join("push-display/framebuf");
        if !fs::metadata(&framebuf).ok()?.is_file() {
            return None;
        }
        let mut head = [0; 8];
        File::open(framebuf).ok()?.read_exact(&mut head).ok()?;
        let [magic, version] = [&head[..4], &head[4..]];
        let number = |four: &[u8]| four.try_into().map(u32::from_le_bytes).ok();
        // "HSUP": the hook's magic
        (number(magic) == Some(0x5055_5348)).then(|| number(version))?
    }

    fn free(&self, folder: &Path) -> Option<u64> {
        let disk = statvfs(folder).ok()?;
        Some(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    /// Our end must not end it. It makes itself a session of its own (Go's main), that needs `unsafe`
    /// here.
    fn start_helper(&self, program: &Path) -> Result<apply::End, String> {
        let text = |e: io::Error| e.to_string();
        let _ = fs::create_dir_all(&self.paths.logs);
        let mut options = File::options();
        let log = options.append(true).create(true);
        let log = log.open(self.paths.logs.join("update.log")).map_err(text)?;
        let pairs = self
            .environment
            .iter()
            .filter_map(|pair| pair.split_once('='));
        let mut command = Command::new(program);
        command
            .args([finish::FINISH, finish::IN_RUST, "-update-dir"])
            .arg(&self.paths.dir)
            .env_clear()
            .envs(pairs)
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(text)?)
            .stderr(log);
        let mut child = start(&mut command).map_err(text)?;
        let (told, end) = mpsc::channel();
        let wait = move || {
            let ended = match child.wait() {
                Ok(status) if status.success() => Ok(()),
                Ok(status) => Err(how(status)),
                Err(e) => Err(e.to_string()),
            };
            let _ = told.send(ended);
        };
        thread::Builder::new()
            .name("helper".into())
            .spawn(wait)
            .map_err(text)?;
        Ok(end)
    }
}

/// An update in progress, or how it failed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApplyState {
    /// "", downloading, verifying, installing, restarting, failed
    pub phase: &'static str,
    pub version: String,
    pub error: String,
}

impl ApplyState {
    fn runs(&self) -> bool {
        !["", "failed"].contains(&self.phase)
    }
}

/// For the bar on the Push's screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    /// This build has no address.
    pub off: bool,
    /// The version to offer.
    pub offer: String,
    /// The version that only install.sh can bring.
    pub installer: String,
    /// Why the newest release cannot be used.
    pub refused: String,
    pub apply: ApplyState,
}

/// The owner of all this.
pub struct Updates {
    setup: Arc<Setup>,
    checker: Checker,
    link: Link,
    apply: Mutex<ApplyState>,
    /// The helper of an update before our start still works.
    helper: AtomicBool,
    /// What Go has for its screen.
    told: Mutex<Option<Bar>>,
}

impl Updates {
    /// None: a Go that does not know this slice. An update that was cut off ends here first.
    pub fn new(app: &Arc<App>) -> Option<Arc<Updates>> {
        let setup = Setup::new(app, app.hello.updates.as_ref()?);
        let proc = Path::new("/proc");
        let updates = Updates::with(setup, app.link.clone());
        if !finish::recover(&updates.setup, proc) {
            updates.wait_for_helper(proc);
        }
        Some(updates)
    }

    /// It can stop us at any moment: until it is gone, nothing else of ours begins.
    fn wait_for_helper(self: &Arc<Self>, proc: &Path) {
        self.helper.store(true, Ordering::Relaxed);
        let turn = |all: &Updates| all.link.turn(Turn::Update).ok();
        let (all, proc, mut held) = (self.clone(), proc.to_owned(), turn(self));
        let wait = move || {
            loop {
                thread::sleep(Duration::from_secs(1));
                if finish::recover(&all.setup, &proc) {
                    return all.helper.store(false, Ordering::Relaxed);
                }
                held = held.take().or_else(|| turn(&all)); // Live was on its way back
            }
        };
        let _ = thread::Builder::new().name("helper".into()).spawn(wait);
    }

    fn with(setup: Setup, link: Link) -> Arc<Updates> {
        let setup = Arc::new(setup);
        Arc::new(Updates {
            checker: Checker::new(setup.clone()),
            setup,
            link,
            apply: Mutex::default(),
            helper: AtomicBool::new(false),
            told: Mutex::default(),
        })
    }

    /// The daily look. Without an address there is none.
    pub fn begin(self: &Arc<Self>) {
        self.tell();
        if self.setup.url.is_empty() {
            return;
        }
        let all = self.clone();
        let run = move || {
            // no network while USB-A settles after a boot. Then 1 min, and up to 10 min more, so that
            // not all Pushes call together
            let up = Proc::default().uptime().unwrap_or(Duration::MAX);
            thread::sleep(Duration::from_secs(30).saturating_sub(up));
            let mut some = [0; 2];
            let _ = getrandom(&mut some, GetRandomFlags::empty());
            let some = u64::from(u16::from_le_bytes(some)) * 600 / 65536;
            thread::sleep(Duration::from_secs(60 + some));
            loop {
                if all.setup.settings.get().auto {
                    let _ = all.checker.check(false);
                }
                all.tell();
                thread::sleep(Duration::from_secs(60));
            }
        };
        if let Err(e) = thread::Builder::new().name("updates".into()).spawn(run) {
            log::line(&format!("update check: {e}"));
        }
    }

    pub fn bar(&self) -> Bar {
        let status = self.checker.status();
        let version = match (&status.latest, status.visible()) {
            (Some(latest), true) => latest.version.clone(),
            _ => String::new(),
        };
        let (offer, installer) = match status.needs_installer {
            true => (String::new(), version),
            false => (version, String::new()),
        };
        Bar {
            off: status.no_address,
            offer,
            installer,
            refused: status.refused,
            apply: self.state(),
        }
    }

    /// Go's screen draws from it, so no frame waits for us.
    fn tell(&self) {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        let bar = self.bar();
        if told.as_ref() != Some(&bar) && self.link.update(&bar).is_ok() {
            *told = Some(bar);
        }
    }

    fn state(&self) -> ApplyState {
        let state = self.apply.lock().unwrap_or_else(PoisonError::into_inner);
        state.clone()
    }

    fn set(&self, state: ApplyState) {
        *self.apply.lock().unwrap_or_else(PoisonError::into_inner) = state;
        self.tell();
    }

    /// How the last update ended, until the user has seen it.
    pub fn result(&self) -> Option<Outcome> {
        Outcome::load(&self.setup.dir)
    }

    /// Starts the update to `version`. It must be the newest release that we know, signed, and newer
    /// than what runs. Nothing else is ever installed. Waits for Go's turn: call it from a thread.
    pub fn install(self: &Arc<Self>, version: &str) -> Result<(), Refused> {
        let no = |text: &str| Err(Refused::new(StatusCode::CONFLICT, text));
        let status = self.checker.status();
        if status.no_address {
            return no(NO_ADDRESS);
        }
        let Some(release) = status.latest.filter(|r| r.version == version) else {
            return no(NOT_NEWEST);
        };
        if !status.refused.is_empty() {
            return no(&status.refused);
        }
        if !status.available {
            return no(NOT_NEWEST);
        }
        let busy = || Refused::new(StatusCode::TOO_MANY_REQUESTS, BUSY);
        if self.state().runs() || self.helper.load(Ordering::Relaxed) {
            return Err(busy());
        }
        // nothing else of ours begins until we have ended, or the update has failed
        let held = self.link.turn(Turn::Update)?;
        {
            let mut state = self.apply.lock().unwrap_or_else(PoisonError::into_inner);
            if state.runs() {
                return Err(busy());
            }
            *state = ApplyState {
                phase: "downloading",
                version: version.into(),
                error: String::new(),
            };
        }
        Outcome::clear(&self.setup.dir); // of an older one: `apply::watch` would take it for its own
        self.tell();
        let all = self.clone();
        let run = move || {
            let _held = held;
            let version = &release.version;
            let told = |state| all.set(state);
            let work = || match apply::run(&all.setup, Some(&all.checker), &release, &told) {
                Ok((end, pending)) => apply::watch(&all.setup, &end, &pending),
                Err(e) => {
                    log::line(&format!("update to {version} failed: {e}"));
                    ApplyState::failed(version, e)
                }
            };
            let bug = |_| ApplyState::failed(version, "Push Manager has a bug here".into());
            let ended = catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(bug);
            all.set(ended);
        };
        let begun = thread::Builder::new().name("update".into()).spawn(run);
        begun.map(drop).map_err(|e| {
            self.set(ApplyState::default());
            Refused::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        })
    }

    /// For the page. Reads a file.
    fn json(&self) -> Value {
        let s = self.checker.status();
        let switches = self.setup.settings.get();
        let time = |at: Option<SystemTime>| at.map_or(Value::Null, |at| clock::write(at).into());
        let latest = s.latest.as_ref().map(|r| {
            json!({
                "version": r.version,
                "tag": r.tag,
                "url": r.url,
                "prerelease": r.prerelease,
            })
        });
        let apply = Some(self.state()).filter(|state| !state.phase.is_empty());
        let apply =
            apply.map(|a| json!({ "phase": a.phase, "version": a.version, "error": a.error }));
        json!({
            "disabled": if s.no_address { NO_ADDRESS } else { "" },
            "installed": self.setup.installed,
            "latest": latest,
            "available": s.available,
            "refused": s.refused,
            "needs_installer": s.needs_installer,
            "visible": s.visible(),
            "dismissed": s.dismissed,
            "last_check": time(s.last_check),
            "next_check": time(s.next_check.filter(|_| switches.auto)),
            "last_error": s.last_error,
            "auto_check": switches.auto,
            "include_prerelease": switches.prerelease,
            "apply": apply,
            "result": self.result().map(|r| r.json()),
        })
    }

    async fn answer(self: Arc<Self>, status: StatusCode) -> Result<Response, Refused> {
        let text = work(move || Ok(go_letters(self.json().to_string()) + "\n")).await?;
        Ok((status, [(CONTENT_TYPE, "application/json")], text).into_response())
    }
}

pub fn routes(updates: Arc<Updates>) -> Router {
    macro_rules! route {
        ($f:expr) => {{
            let updates = updates.clone();
            any(
                async move |request: Request| match $f(updates, request).await {
                    Ok(answer) => answer,
                    Err(e) => Refused::into_response(e),
                },
            )
        }};
    }
    Router::new()
        .route("/api/update/status", route!(status))
        .route("/api/update/check", route!(check))
        .route("/api/update/dismiss", route!(dismiss))
        .route("/api/update/settings", route!(switches))
        .route("/api/update/apply", route!(install))
        .route("/api/update/ack", route!(ack))
        // only for our own screen, see front::hidden
        .route("/inside/update", route!(for_the_screen))
        .route("/inside/update/install", route!(install))
}

type Answered = Result<Response, Refused>;

fn only(request: &Request, method: &Method) -> Result<(), Refused> {
    match request.method() == method {
        true => Ok(()),
        false => {
            let text = format!("{method} only");
            Err(Refused::new(StatusCode::METHOD_NOT_ALLOWED, text))
        }
    }
}

fn bad(text: &str) -> Refused {
    Refused::new(StatusCode::BAD_REQUEST, text)
}

/// One small JSON object.
async fn body(request: Request) -> Option<Map<String, Value>> {
    let text = to_bytes(request.into_body(), 1 << 10).await.ok()?;
    serde_json::from_slice(&text).ok()
}

async fn version(request: Request) -> Result<String, Refused> {
    let body = body(request).await;
    let version = body.as_ref().and_then(|body| body.get("version")?.as_str());
    let version = version.filter(|v| !v.is_empty());
    let version = version.ok_or_else(|| bad(r#"body: {"version":"..."}"#))?;
    Ok(version.into())
}

/// What the bar on the Push's screen shows.
async fn for_the_screen(updates: Arc<Updates>, _: Request) -> Answered {
    let all = work(move || {
        let bar = updates.bar();
        let apply = &bar.apply;
        let state = json!({"phase": apply.phase, "version": apply.version, "error": apply.error});
        Ok(json!({
            "no_address": bar.off,
            "pending": bar.offer,
            "needs_installer": bar.installer,
            "refused": bar.refused,
            "state": state,
            "result": updates.result().map(|r| r.json()),
        }))
    });
    Ok(json_answer(&all.await?))
}

async fn status(updates: Arc<Updates>, request: Request) -> Answered {
    only(&request, &Method::GET)?;
    updates.answer(StatusCode::OK).await
}

/// A request that failed is no error here: the status has last_error.
async fn check(updates: Arc<Updates>, request: Request) -> Answered {
    only(&request, &Method::POST)?;
    let (all, (told, done)) = (updates.clone(), oneshot::channel());
    // its own thread: `work` is not for one that waits for the network
    let look = move || {
        let _ = told.send(all.checker.check(true));
        all.tell();
    };
    if let Err(e) = thread::Builder::new().name("check".into()).spawn(look) {
        return Err(Refused::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            e.to_string(),
        ));
    }
    match done.await {
        Ok(Err(e)) if e == NO_ADDRESS => Err(Refused::new(StatusCode::CONFLICT, e)),
        Ok(Err(e)) if e == TOO_SOON => {
            let text = "checked less than a minute ago";
            Err(Refused::new(StatusCode::TOO_MANY_REQUESTS, text))
        }
        _ => updates.answer(StatusCode::OK).await,
    }
}

async fn dismiss(updates: Arc<Updates>, request: Request) -> Answered {
    only(&request, &Method::POST)?;
    let version = version(request).await?;
    let all = updates.clone();
    work(move || {
        all.checker.dismiss(&version);
        all.tell();
        Ok(())
    })
    .await?;
    updates.answer(StatusCode::OK).await
}

async fn switches(updates: Arc<Updates>, request: Request) -> Answered {
    if request.method() == Method::GET {
        return updates.answer(StatusCode::OK).await;
    }
    if request.method() != Method::POST {
        let text = "GET or POST only";
        return Err(Refused::new(StatusCode::METHOD_NOT_ALLOWED, text));
    }
    let body = body(request).await.ok_or_else(|| bad("invalid body"))?;
    let switch = |key: &str| match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(on) => on.as_bool().map(Some).ok_or_else(|| bad("invalid body")),
    };
    let (auto, prerelease) = (switch("auto_check")?, switch("include_prerelease")?);
    let all = updates.clone();
    work(move || {
        all.setup.settings.set(auto, prerelease).map_err(|e| {
            let text = format!("save failed: {e}");
            Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text)
        })?;
        all.tell();
        Ok(())
    })
    .await?;
    updates.answer(StatusCode::OK).await
}

async fn install(updates: Arc<Updates>, request: Request) -> Answered {
    only(&request, &Method::POST)?;
    let version = version(request).await?;
    let all = updates.clone();
    work(move || all.install(&version)).await?;
    updates.answer(StatusCode::ACCEPTED).await
}

/// The user has seen how the last update ended.
async fn ack(updates: Arc<Updates>, request: Request) -> Answered {
    only(&request, &Method::POST)?;
    let dir = updates.setup.dir.clone();
    work(move || {
        Outcome::clear(&dir);
        Ok(())
    })
    .await?;
    updates.answer(StatusCode::OK).await
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
