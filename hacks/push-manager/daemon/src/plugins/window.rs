//! A plugin's own window in the web page. One at a time.
//!
//!     GET  /api/plugins/window                       which plugins have one, and what is open
//!     POST /api/plugins/window/pin     {"plugin"}    shows a PIN on the Push, gives {"ask"}
//!     POST /api/plugins/window/cancel  {"ask"}       takes this PIN away
//!     POST /api/plugins/window/open    {"plugin","pin","device","room"}   gives {"session"}. device:
//!                                      number of a linked one in Live, or "". room: see Room, or ""
//!                                      pin "": for a browser that had a right one, see known.rs
//!     POST /api/plugins/window/forget  {"session"}   no browser is known. Its own window stays
//!     POST /api/plugins/window/again   {"session","device"}   after it has ended, or to
//!                                      connect with Live. device "": as before
//!     POST /api/plugins/window/size    {"session","room"}   the page has another size
//!     POST /api/plugins/window/token   {"session"}   gives {"token"} for one WebSocket
//!     POST /api/plugins/window/send    {"session"}   gives Live the whole sound
//!     POST /api/plugins/window/presets {"session"}   gives {"presets": [{"name","folder"}]}: those of
//!                                      its plugin in the User Library
//!     POST /api/plugins/window/preset  {"session","number"}   loads one of this list
//!     POST /api/plugins/window/web     {"session"}   gives {"port","token"}: for the plugin's window
//!                                      that is a web page, see window/web.rs
//!     POST /api/plugins/window/page    {"session"}   gives {"address","waits","port","app"}: what the
//!                                      plugin wants to open in a browser, or null. waits: for `answer`.
//!                                      port: for the app on a computer. app: it asks now
//!     POST /api/plugins/window/answer  {"session","address"}   a http://localhost:... that the user's
//!                                      browser could not open: we give it to the plugin. {"ok","text"}
//!     POST /api/plugins/window/page-done {"session"}   the user does not need it any more
//!     POST /api/plugins/window/close   {"session"}
//!     POST /api/plugins/window/done    {"session"}   the user is done with the installer
//!     GET  /api/plugins/window/sign-in   only on the Push itself, for the app through SSH. Gives
//!                                      {"plugin","port","at"}: where a plugin waits for its sign-in, or null
//!     GET  /api/page/open              one of our pages is looked at, see window/awake.rs
//!
//! The screen of the Push loads presets without a window, see window/hand.rs. It shows a window too,
//! without a page: window/push.rs. That one is not in the answers here.
//!
//! The plugin ":setup" is the installer that needs the user, see window/setup.rs.
//!
//! The WebSocket itself comes from front.rs, see `App::on_socket` and window/socket.rs.

mod awake;
mod hand;
mod known;
mod pace;
mod pages;
mod ports;
mod presets;
mod push;
mod registry;
mod run;
pub(crate) mod screen;
mod setup;
mod socket;
pub(crate) mod web;
mod wine;

use super::bundles::{bundle_name, exists, has_live_device};
use super::disk::{base, path_in, top};
use super::links::{Link, sockets};
use super::store::Store;
use super::windows::is_windows;
use super::{conflict, no, texts, texts_of};
use crate::folders::{answer, method};
use crate::front::Ends;
use crate::link::Paths;
use crate::live::Live;
use crate::log;
use crate::owner::Owner;
use crate::run::Stop;
use crate::web::{AtEnd, Refused, bug, route, work};
use crate::winplugins::Wish;
use axum::extract::Request;
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{Method, StatusCode};
use axum::response::Response;
use axum::{Extension, Router};
pub use registry::NOT_GIVEN;
use rustix::rand::{GetRandomFlags, getrandom};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::fs;
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// The PIN is on the screen, and good.
const PIN: Duration = Duration::from_secs(90);
/// Wrong ones, then no new PIN for `PAUSE`.
const TRIES: u32 = 5;
const PAUSE: Duration = Duration::from_secs(60);
/// From the token to its WebSocket.
const TOKEN: Duration = Duration::from_secs(30);
/// After its end a session can open its window again without a PIN.
const AGAIN: Duration = Duration::from_secs(15 * 60);

/// Of a request with the values of a device: Live shows 128 at most.
const VALUES: usize = 64 << 10;

/// In the place of a plugin's name.
const SETUP: &str = ":setup";
const SETUP_OVER: &str = "The installer has ended.";
/// The state for `load`, in our folder: only we write there.
const PRESET: &str = "preset";
const OTHER: &str = "This window belongs to another page now, or it was closed.";

/// The app asks once a second.
const APP: Duration = Duration::from_secs(5);
const NOT_LOCAL: &str = "This is not the right address. It starts with http://localhost: or http://127.0.0.1: and a number.";
const NOT_WAITING: &str =
    "The plugin does not wait for this address any more. Start the sign-in again in its window.";

pub struct Windows {
    owner: Owner,
    live: Arc<Live>,
    all: Mutex<All>,
    /// The thread of a window has it until nothing of it runs.
    one: Mutex<()>,
    /// Presets from the screen of the Push. Held for each thing it does, never while `all` is.
    hand: Mutex<hand::Hand>,
    _at_end: AtEnd,
}

#[derive(Default)]
struct All {
    pin: Option<Pin>,
    wrong: u32,
    pause: Option<Instant>,
    number: u64,
    session: Option<Session>,
    /// Bundles that ended soon with the graphics chip. Until we end.
    no_gpu: HashSet<String>,
    setup: Option<setup::Setup>,
    /// The app on a computer asked for sign-ins.
    app: Option<Instant>,
}

struct Pin {
    /// of the page that asked
    ask: String,
    digits: String,
    plugin: String,
    until: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Starts,
    Open,
    Ended,
}

/// From the right PIN on.
struct Session {
    /// changes with each start
    number: u64,
    secret: String,
    /// name of the bundle
    plugin: String,
    /// The linked one in Live that the user chose.
    device: Option<u32>,
    phase: Phase,
    step: String,
    done: u64,
    total: u64,
    size: (u64, u64),
    /// Of the device in Live.
    linked: Option<u32>,
    /// a preset goes to Live only with the button
    manual: bool,
    /// Why it ended, for the user.
    error: String,
    ended: Option<Instant>,
    stop: Stop,
    token: Option<(String, Instant)>,
    /// Xvnc's.
    socket: Option<PathBuf>,
    viewer: Option<TcpStream>,
    /// No viewer since.
    alone: Option<Instant>,
    input: Option<ChildStdin>,
    touch: pace::Touch,
    /// Room in the page. None: the plugin keeps its own size.
    room: Option<Room>,
    gpu: bool,
    /// Class ID, from the plugin's program. "": not known yet.
    class: String,
    /// As the page has seen them.
    presets: Vec<presets::Preset>,
    /// The answer to `keep`: the whole sound is in the file.
    kept: Option<bool>,
    /// Web pages that the plugin has opened, and the last one.
    opened: u64,
    page: Option<pages::Page>,
    /// Its programs have it in their environment, see ports.rs.
    mark: Vec<u8>,
    /// Its window is a web page, if the plugin says so.
    web: Option<Arc<web::Web>>,
    /// Its window is on the screen of the Push, not in a page.
    push: Option<push::OnPush>,
}

/// In real pixels, and how many of them make one of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    width: u16,
    height: u16,
    scale: f64,
}

impl Room {
    /// "2614 1464 2"
    fn read(text: &str) -> Option<Room> {
        let mut words = text.split(' ').map(|w| w.parse::<f64>().ok());
        let mut next = || words.next()?.filter(|n| n.is_finite() && *n > 0.0);
        let (width, height, scale) = (next()?, next()?, next()?);
        Some(Room {
            width: width.clamp(100.0, 2560.0) as u16,
            height: height.clamp(100.0, 1600.0) as u16,
            scale: scale.clamp(1.0, 4.0),
        })
    }

    fn text(self) -> String {
        format!("{} {} {:.3}", self.width, self.height, self.scale)
    }
}

impl Session {
    fn new(plugin: String, device: Option<u32>) -> Session {
        Session {
            number: 0,
            secret: secret(),
            plugin,
            device,
            phase: Phase::Starts,
            step: "Starting".into(),
            done: 0,
            total: 0,
            size: (0, 0),
            linked: None,
            manual: false,
            error: String::new(),
            ended: None,
            stop: Stop::default(),
            token: None,
            socket: None,
            viewer: None,
            alone: None,
            input: None,
            touch: pace::Touch::default(),
            room: None,
            gpu: false,
            class: String::new(),
            presets: Vec::new(),
            kept: None,
            opened: 0,
            page: None,
            mark: Vec::new(),
            web: None,
            push: None,
        }
    }

    fn page(&self) -> Option<&pages::Page> {
        self.page.as_ref().filter(|page| page.counts())
    }

    /// Everybody in the network can read it: no address, no secret.
    fn json(&self) -> Value {
        json!({
            "number": self.number,
            "plugin": bundle_name(&self.plugin),
            "setup": self.plugin == SETUP,
            "phase": match self.phase {
                Phase::Starts => "starts",
                Phase::Open => "open",
                Phase::Ended => "ended",
            },
            "step": self.step,
            "done": self.done,
            "total": self.total,
            "width": self.size.0,
            "height": self.size.1,
            "linked": self.linked,
            "manual": self.manual,
            "presets": !self.class.is_empty(),
            "error": self.error,
            "page": self.page().map_or(0, |page| page.number),
            "web": self.web.as_ref().map_or(Value::Null, |web| web.json()),
        })
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut random = [0; N];
    while getrandom(&mut random, GetRandomFlags::empty()) != Ok(N) {}
    random
}

fn secret() -> String {
    random::<16>().iter().map(|b| format!("{b:02x}")).collect()
}

/// In the same time for each wrong one.
fn same(a: &str, b: &str) -> bool {
    let differs = a
        .bytes()
        .zip(b.bytes())
        .fold(0, |all, (a, b)| all | (a ^ b));
    a.len() == b.len() && differs == 0
}

fn cookie_of(request: &Request) -> Option<String> {
    let cookie = request.headers().get(COOKIE)?;
    cookie.to_str().ok().map(String::from)
}

impl Store {
    /// For each row of the page: its bundles that can show a window.
    fn windows(&self) -> Result<Map<String, Value>, String> {
        let state = self.look()?;
        let mut all = Map::new();
        for row in self.rows(&state) {
            let mut bundles = Vec::new();
            if let Some(r) = self.recipes.iter().find(|r| r.id == row.id) {
                bundles.extend(r.package.bundles.iter().map(|b| base(b).to_owned()));
            }
            if let Some(p) = state.plugins.iter().find(|p| p.id == row.id) {
                bundles.extend(p.bundles.keys().map(|b| base(b).to_owned()));
            }
            bundles.extend(row.id.strip_prefix("disk:").map(String::from));
            bundles.sort_unstable();
            bundles.dedup();
            bundles.retain(|name| self.has_window(name));
            if !bundles.is_empty() {
                all.insert(row.id, bundles.into());
            }
        }
        Ok(all)
    }

    /// It is in Live's folder now. A Windows plugin also needs Wine.
    fn has_window(&self, name: &str) -> bool {
        let path = path_in(&self.vst3, name);
        let path = Path::new(&path);
        exists(path.join("Contents/x86_64-linux"))
            && !has_live_device(path)
            && (self.wine_is_there() || !self.is_for_windows(name))
    }

    /// The maker's one can be behind the link.
    fn is_for_windows(&self, name: &str) -> bool {
        self.places(name).iter().any(is_windows)
    }

    fn wine_is_there(&self) -> bool {
        wine::Wine::beside(&home(&self.paths)).is_there()
    }

    /// Wine is deleted: the window's folder has a copy of its registry, and changes to it can wait. None is
    /// open.
    pub(super) fn forget_wine(&self) -> Result<(), String> {
        self.drop_settings()?;
        wine::forget(&home(&self.paths).join("run"))
            .map_err(|e| format!("The window's Wine folder: {e}"))
    }

    fn can_open(&self, name: &str) -> Result<(), Refused> {
        match !name.contains('/') && self.has_window(name) {
            true => Ok(()),
            false => Err(no(
                StatusCode::NOT_FOUND,
                "There is no such plugin with a window.",
            )),
        }
    }
}

/// The devices of a linked plugin in this Live, with their sockets.
fn devices(bundle: &str, live: Option<u32>) -> Vec<(u32, PathBuf)> {
    devices_in(&sockets(bundle), live)
}

/// Files link-<number of Live>-<device>.sock.
fn devices_in(folder: &Path, live: Option<u32>) -> Vec<(u32, PathBuf)> {
    let Some(start) = live.map(|n| format!("link-{n}-")) else {
        return Vec::new();
    };
    let device = |name: &str| {
        name.strip_prefix(&start)?
            .strip_suffix(".sock")?
            .parse()
            .ok()
    };
    let all = fs::read_dir(folder).into_iter().flatten().flatten();
    let all = all.filter_map(|e| Some((device(e.file_name().to_str()?)?, e.path())));
    let mut all: Vec<_> = all.collect();
    all.sort_unstable();
    all
}

/// Our folder. It may not be there yet.
fn home(paths: &Paths) -> PathBuf {
    let parent = paths.dir.parent().unwrap_or(&paths.dir);
    parent.join("plugin-window")
}

/// The store, when it is open.
type With = Arc<dyn Fn() -> Option<Arc<Store>> + Send + Sync>;
/// What a route does with the texts that it was given.
type Do = fn(&Arc<Windows>, &Arc<Store>, Vec<String>) -> Result<Value, Refused>;

impl Windows {
    pub fn new(owner: &Owner, live: Arc<Live>) -> Arc<Windows> {
        let folder = home(&owner.paths);
        awake::repair(&folder);
        // Wine's programs do not end with us
        if exists(folder.join("run/wine"))
            && let Err(e) = wine::forget(&folder.join("run"))
        {
            log::line(&format!("window: {e}"));
        }
        let all = Arc::new(Windows {
            owner: owner.clone(),
            live,
            all: Mutex::default(),
            one: Mutex::default(),
            hand: Mutex::default(),
            _at_end: owner.app.at_end(move || awake::end(&folder)),
        });
        let sockets = all.clone();
        owner.app.on_socket(move |asks, stream| {
            let all = sockets.clone();
            let begun = thread::Builder::new().name("window socket".into());
            if let Err(e) = begun.spawn(move || socket::serve(&all, &asks, stream)) {
                log::line(&format!("window: {e}"));
            }
        });
        all
    }

    fn all(&self) -> MutexGuard<'_, All> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `f` on the session with this number, if it is still the one.
    fn with<T>(&self, number: u64, f: impl FnOnce(&mut Session) -> T) -> Option<T> {
        let mut all = self.all();
        all.session.as_mut().filter(|s| s.number == number).map(f)
    }

    /// The same code for all: a copy for each route made the program 200 KB larger.
    async fn post(
        self: Arc<Self>,
        store: With,
        request: Request,
        keys: &'static [&'static str],
        most: usize,
        f: Do,
    ) -> Response {
        if *request.method() != Method::POST {
            return method("POST required");
        }
        if self.owner.app.hello.read_only {
            return answer(Err(no(StatusCode::FORBIDDEN, "read-only mode")));
        }
        let texts = match texts_of(request, most, keys).await {
            Ok(texts) => texts,
            Err(e) => return answer(Err(e)),
        };
        let done = work(move || {
            let store = store().ok_or_else(|| conflict(super::STARTS))?;
            f(&self, &store, texts)
        });
        answer(done.await)
    }

    pub fn router(
        self: Arc<Self>,
        store: impl Fn() -> Option<Arc<Store>> + Send + Sync + 'static,
    ) -> Router {
        let store: With = Arc::new(store);
        macro_rules! post {
            ($keys:tt, $f:expr) => {
                post!($keys, super::BODY, $f)
            };
            ($keys:tt, $most:expr, $f:expr) => {{
                let f: Do =
                    |all, store, texts| $f(all, store, texts.try_into().map_err(|_| bug())?);
                let (all, store) = (self.clone(), store.clone());
                route(move |request| all.post(store, request, &$keys, $most, f))
            }};
        }
        let (all, with) = (self.clone(), store.clone());
        let get = async move |request: Request| {
            if *request.method() != Method::GET {
                return method("GET required");
            }
            let cookie = cookie_of(&request);
            let look = work(move || {
                let store = with();
                let secret = cookie.as_deref().and_then(known::secret_in);
                let is_known = |store: &Arc<Store>| known::is_known(store, secret, known::now());
                let known = store.as_ref().is_some_and(is_known);
                let plugins = store.as_ref().map(|store| store.windows()).transpose();
                let plugins = plugins.unwrap_or_default().unwrap_or_default(); // the page has the error
                let links = store
                    .and_then(|store| store.links().ok())
                    .unwrap_or_default();
                let live = all.live.number();
                let link = |link: Link| {
                    let devices = devices(&link.bundle, live);
                    let devices: Vec<_> = devices.into_iter().map(|(number, _)| number).collect();
                    let text = json!({ "on": link.on, "is_in": link.is_in, "waits": link.waits, "devices": devices });
                    (link.bundle, text)
                };
                let links: Map<_, _> = links.into_iter().map(link).collect();
                let all = all.all();
                // one on the screen of the Push is not a page's
                let in_page = all.session.as_ref().filter(|s| s.push.is_none());
                let window = in_page.map(Session::json);
                Ok(json!({ "plugins": plugins, "links": links, "known": known, "window": window }))
            });
            answer(look.await)
        };
        let (all, with) = (self.clone(), store.clone());
        // like `post`, and with the cookie
        let open = async move |request: Request| {
            if *request.method() != Method::POST {
                return method("POST required");
            }
            if all.owner.app.hello.read_only {
                return answer(Err(no(StatusCode::FORBIDDEN, "read-only mode")));
            }
            let cookie = cookie_of(&request);
            let texts = match texts(request, ["plugin", "pin", "device", "room"]).await {
                Ok(texts) => texts,
                Err(e) => return answer(Err(e)),
            };
            let done = work(move || {
                let store = with().ok_or_else(|| conflict(super::STARTS))?;
                let secret = cookie.as_deref().and_then(known::secret_in);
                all.open(&store, texts, secret)
            });
            match done.await {
                Ok((session, secret)) => {
                    let mut answer = answer(Ok(session));
                    let cookie = secret.and_then(|s| known::cookie(&s).parse().ok());
                    if let Some(cookie) = cookie {
                        answer.headers_mut().insert(SET_COOKIE, cookie);
                    }
                    answer
                }
                Err(e) => answer(Err(e)),
            }
        };
        let folder = home(&self.owner.paths);
        let page = async move |ends: Option<Extension<Ends>>| {
            if let Some(Extension(Ends { to, from })) = ends {
                awake::page(&folder, to, from);
            }
            StatusCode::NO_CONTENT
        };
        let all = self.clone();
        let sign_in = async move |ends: Option<Extension<Ends>>| {
            // through SSH it comes from here
            let is_here = |ends: Ends| ends.to.to_canonical().is_loopback();
            if !ends.is_some_and(|Extension(ends)| is_here(ends)) {
                return answer(Err(no(StatusCode::FORBIDDEN, "only on the Push itself")));
            }
            answer(work(move || Ok(all.sign_in())).await)
        };
        Router::new()
            .route(
                "/inside/presets/find",
                post!(["plugin"], Windows::hand_find),
            )
            .route(
                "/inside/presets/match",
                post!(["values"], VALUES, Windows::hand_match),
            )
            .route(
                "/inside/presets/load",
                post!(["device", "number"], Windows::hand_load),
            )
            .route(
                "/inside/presets/undo",
                post!(["device"], Windows::hand_undo),
            )
            .route(
                "/inside/presets/save",
                post!(["device"], Windows::hand_save),
            )
            .route("/inside/presets/forget", post!([], Windows::hand_forget))
            .route(
                "/inside/window/open",
                post!(["plugin", "device"], Windows::push_open),
            )
            .route(
                "/inside/window/tell",
                post!(["window", "lines"], push::MOST, Windows::push_tell),
            )
            .route("/inside/window/rest", post!(["window"], Windows::push_rest))
            .route("/api/plugins/window/sign-in", axum::routing::get(sign_in))
            .route("/api/page/open", axum::routing::get(page))
            .route("/api/plugins/window", route(get))
            .route("/api/plugins/window/pin", post!(["plugin"], Windows::pin))
            .route(
                "/api/plugins/window/cancel",
                post!(["ask"], Windows::cancel),
            )
            .route("/api/plugins/window/open", route(open))
            .route(
                "/api/plugins/window/forget",
                post!(["session"], Windows::forget),
            )
            .route(
                "/api/plugins/window/again",
                post!(["session", "device"], Windows::again),
            )
            .route(
                "/api/plugins/window/size",
                post!(["session", "room"], Windows::size),
            )
            .route(
                "/api/plugins/window/token",
                post!(["session"], Windows::token),
            )
            .route("/api/plugins/window/web", post!(["session"], Windows::web))
            .route(
                "/api/plugins/window/send",
                post!(["session"], Windows::send),
            )
            .route(
                "/api/plugins/window/presets",
                post!(["session"], Windows::presets),
            )
            .route(
                "/api/plugins/window/preset",
                post!(["session", "number"], Windows::preset),
            )
            .route(
                "/api/plugins/window/page",
                post!(["session"], Windows::page),
            )
            .route(
                "/api/plugins/window/answer",
                post!(["session", "address"], Windows::answer),
            )
            .route(
                "/api/plugins/window/page-done",
                post!(["session"], Windows::page_done),
            )
            .route(
                "/api/plugins/window/close",
                post!(["session"], Windows::close),
            )
            .route(
                "/api/plugins/window/done",
                post!(["session"], Windows::done),
            )
    }

    fn can_open(&self, store: &Store, plugin: &str) -> Result<(), Refused> {
        match plugin == SETUP {
            true if self.all().setup.is_none() => Err(conflict(SETUP_OVER)),
            true => Ok(()),
            false => store.can_open(plugin),
        }
    }

    fn pin(self: &Arc<Self>, store: &Store, [plugin]: [String; 1]) -> Result<Value, Refused> {
        self.can_open(store, &plugin)?;
        let digits = u64::from_le_bytes(random()) % 1_000_000;
        let digits = format!("{digits:06}");
        let ask = secret();
        {
            let mut all = self.all();
            if let Some(left) = all
                .pause
                .and_then(|p| p.checked_duration_since(Instant::now()))
            {
                let left = left.as_secs() + 1;
                let text = format!("Too many wrong PINs. Try again in {left} seconds.");
                return Err(no(StatusCode::TOO_MANY_REQUESTS, text));
            }
            all.pin = Some(Pin {
                ask: ask.clone(),
                digits: digits.clone(),
                plugin: plugin.clone(),
                until: Instant::now() + PIN,
            });
        }
        // the font of the screen has only ASCII
        let file = self.all().setup.as_ref().map(|s| s.file.clone());
        let file = file.filter(|_| plugin == SETUP);
        let name = file.as_deref().unwrap_or(bundle_name(&plugin));
        let name = name.chars().filter(|c| (' '..='~').contains(c));
        let title = format!("Open the window of {}", name.take(40).collect::<String>());
        let digits = format!("{} {}", &digits[..3], &digits[3..]);
        let note = "Type this PIN in the web page";
        let lines = [(&*title, 2), (&*digits, 5), (note, 2)];
        let shown = self.owner.app.link.show(&lines, PIN.as_secs());
        shown.map_err(|_| crate::web::busy())?;
        Ok(json!({ "ask": ask, "seconds": PIN.as_secs() }))
    }

    /// The page does not want it any more. An older page: nothing happens.
    fn cancel(self: &Arc<Self>, _: &Store, [ask]: [String; 1]) -> Result<Value, Refused> {
        let mut all = self.all();
        if all.pin.take_if(|pin| same(&pin.ask, &ask)).is_some() {
            self.hide_pin();
        }
        Ok(json!({ "ok": true }))
    }

    fn hide_pin(&self) {
        let _ = self.owner.app.link.show(&[], 0);
    }

    fn open(
        self: &Arc<Self>,
        store: &Arc<Store>,
        [plugin, digits, device, room]: [String; 4],
        secret: Option<&str>,
    ) -> Result<(Value, Option<String>), Refused> {
        let digits: String = digits.chars().filter(|c| !c.is_whitespace()).collect();
        let now = known::now();
        let secret = if digits.is_empty() {
            if !known::renew(store, secret, now) {
                return Err(no(StatusCode::FORBIDDEN, "Type the PIN on the Push."));
            }
            self.can_open(store, &plugin)?;
            secret.map(String::from)
        } else {
            self.check(&plugin, &digits)?;
            let new = known::add(store, now);
            // the window opens all the same, and the next one asks again
            new.inspect_err(|e| log::line(&format!("window: {e}"))).ok()
        };
        let mut session = Session::new(plugin, device.parse().ok());
        session.room = Room::read(&room);
        Ok((self.start(store, session)?, secret))
    }

    fn check(&self, plugin: &str, digits: &str) -> Result<(), Refused> {
        let forbidden = |text: &str| Err(no(StatusCode::FORBIDDEN, text));
        let mut all = self.all();
        let good = all
            .pin
            .as_ref()
            .filter(|p| p.until > Instant::now() && p.plugin == plugin);
        let Some(pin) = good else {
            return forbidden("This PIN is too old. Ask for a new one.");
        };
        if !same(&pin.digits, digits) {
            all.wrong += 1;
            if all.wrong < TRIES {
                return forbidden("This is not the PIN on the Push.");
            }
            (all.wrong, all.pin) = (0, None);
            all.pause = Some(Instant::now() + PAUSE);
            self.hide_pin();
            return forbidden("Too many wrong PINs. Wait a minute, then ask for a new one.");
        }
        (all.wrong, all.pin) = (0, None);
        self.hide_pin();
        Ok(())
    }

    /// Also closes the window of another browser.
    fn forget(self: &Arc<Self>, store: &Store, [mine]: [String; 1]) -> Result<Value, Refused> {
        known::forget_all(store).map_err(super::failed)?;
        let mut all = self.all();
        let other = |s: &&mut Session| s.push.is_none() && !same(&s.secret, &mine);
        if let Some(s) = all.session.as_mut().filter(other) {
            s.secret = secret(); // nobody gets it
            s.stop.stop();
        }
        Ok(json!({ "ok": true }))
    }

    /// In the place of the one before.
    fn start(self: &Arc<Self>, store: &Arc<Store>, mut session: Session) -> Result<Value, Refused> {
        let secret = session.secret.clone();
        self.push_away(session.push.is_none())?;
        let mut all = self.all();
        // another request came in between: a window on the Push is never replaced while it runs
        let runs = |s: &&Session| s.push.is_some() && s.phase != Phase::Ended;
        if let Some(s) = all.session.as_ref().filter(runs) {
            return Err(conflict(push::closing(&s.plugin)));
        }
        let is_setup = session.plugin == SETUP;
        match &all.setup {
            None if is_setup => return Err(conflict(SETUP_OVER)),
            Some(setup) if setup.runs => {
                if !is_setup {
                    return Err(conflict("An installer is open. Finish it first."));
                }
                // another page takes its window over: the installer goes on
                let ours = all.session.as_mut().filter(|s| s.plugin == SETUP);
                let ours = ours.ok_or_else(|| conflict(SETUP_OVER))?;
                (ours.secret, ours.token) = (secret.clone(), None);
                if let Some(viewer) = ours.viewer.take() {
                    let _ = viewer.shutdown(Shutdown::Both);
                }
                return Ok(json!({ "session": secret }));
            }
            _ => {}
        }
        all.number += 1;
        let number = all.number;
        session.number = number;
        let old = all.session.replace(session);
        drop(all);
        if let Some(old) = old {
            old.stop.stop();
            if let Some(viewer) = old.viewer {
                let _ = viewer.shutdown(Shutdown::Both);
            }
        }
        let (all, store) = (self.clone(), store.clone());
        let begun = thread::Builder::new().name("window".into()).spawn(move || {
            let _one = all.one.lock().unwrap_or_else(PoisonError::into_inner);
            let ended = super::caught(|| run::window(&all, &store, number));
            let why = ended.and_then(|ended| ended).err().unwrap_or_default();
            if !why.is_empty() {
                log::line(&format!("window: {why}"));
            }
            let _ = fs::remove_file(home(&store.paths).join(PRESET));
            all.owner.app.strip.set(None); // also after a panic
            all.with(number, |s| {
                s.phase = Phase::Ended;
                s.error = why;
                s.ended = Some(Instant::now());
                (s.token, s.socket, s.input, s.page) = (None, None, None, None);
                s.web = None;
                if let Some(viewer) = s.viewer.take() {
                    let _ = viewer.shutdown(Shutdown::Both);
                }
            });
        });
        begun.map_err(|e| super::failed(format!("The window could not begin: {e}")))?;
        Ok(json!({ "session": secret }))
    }

    /// The session with this secret.
    fn mine<T>(&self, secret: &str, f: impl FnOnce(&mut Session) -> T) -> Result<T, Refused> {
        let mut all = self.all();
        let session = all.session.as_mut().filter(|s| {
            same(&s.secret, secret) && s.ended.is_none_or(|ended| ended.elapsed() < AGAIN)
        });
        session
            .map(f)
            .ok_or_else(|| no(StatusCode::FORBIDDEN, OTHER))
    }

    fn again(
        self: &Arc<Self>,
        store: &Arc<Store>,
        [secret, device]: [String; 2],
    ) -> Result<Value, Refused> {
        let (plugin, before, room) =
            self.mine(&secret, |s| (s.plugin.clone(), s.device, s.room))?;
        let device = device.parse().ok().or(before);
        let mut session = Session::new(plugin, device);
        (session.secret, session.room) = (secret, room);
        self.start(store, session)
    }

    fn token(self: &Arc<Self>, _: &Store, [secret_]: [String; 1]) -> Result<Value, Refused> {
        self.mine(&secret_, |s| {
            if s.phase != Phase::Open {
                return Err(conflict("The window is not open."));
            }
            let token = secret();
            s.token = Some((token.clone(), Instant::now() + TOKEN));
            Ok(json!({ "token": token }))
        })?
    }

    fn web(self: &Arc<Self>, _: &Store, [mine]: [String; 1]) -> Result<Value, Refused> {
        let web = self.mine(&mine, |s| s.web.clone())?;
        match web.and_then(|web| web.token()) {
            Some(token) => Ok(json!({ "port": web::PORT, "token": token })),
            None => Err(conflict("The plugin has no web page now.")),
        }
    }

    fn send(self: &Arc<Self>, _: &Store, [secret]: [String; 1]) -> Result<Value, Refused> {
        self.tell(&secret, "send\n")
    }

    /// Reads the User Library each time: sets come and go.
    fn presets(self: &Arc<Self>, store: &Store, [mine]: [String; 1]) -> Result<Value, Refused> {
        let class = self.mine(&mine, |s| s.class.clone())?;
        if class.is_empty() {
            return Err(conflict("The window is not open."));
        }
        let all = presets::find(&store.paths.library, &class);
        let all =
            all.map_err(|e| super::failed(format!("The User Library cannot be read: {e}")))?;
        let one = |p: &presets::Preset| json!({ "name": p.name, "folder": p.folder });
        let shown: Vec<_> = all.iter().map(one).collect();
        self.mine(&mine, |s| s.presets = all)?;
        Ok(json!({ "presets": shown }))
    }

    /// Into the window, and into Live if they are linked.
    fn preset(
        self: &Arc<Self>,
        store: &Store,
        [mine, number]: [String; 2],
    ) -> Result<Value, Refused> {
        let (class, preset) = self.mine(&mine, |s| {
            let i = number.parse::<usize>().ok();
            (s.class.clone(), i.and_then(|i| s.presets.get(i)).cloned())
        })?;
        let preset = preset.ok_or_else(|| conflict("Open the list of presets again."))?;
        let put = presets::read(&store.paths.library, &preset, &class).and_then(|state| {
            let home = home(&store.paths);
            store.disk.write(&top(&home)?, PRESET, &state)?;
            Ok(home.join(PRESET))
        });
        let failed = |e| super::failed(format!("{} could not be loaded: {e}", preset.name));
        let file = put.map_err(failed)?;
        self.tell(&mine, &format!("load {}\n", file.display()))
    }

    /// Only for the page of this window.
    fn page(self: &Arc<Self>, _: &Store, [mine]: [String; 1]) -> Result<Value, Refused> {
        let page = |s: &mut Session| Some((s.page()?.address.clone(), s.mark.clone()));
        let Some((address, mark)) = self.mine(&mine, page)? else {
            return Ok(json!({ "address": null }));
        };
        let doors = ports::doors(&mark);
        let port = ports::waits(&address, &doors).map(|door| door.port);
        let app = self.all().app.is_some_and(|at| at.elapsed() < APP);
        Ok(json!({ "address": address, "waits": !doors.is_empty(), "port": port, "app": app }))
    }

    /// The app forwards this port of its computer to the plugin. It gets no address.
    fn sign_in(&self) -> Value {
        let page = {
            let mut all = self.all();
            all.app = Some(Instant::now());
            let session = all.session.as_ref().filter(|s| s.phase == Phase::Open);
            session.and_then(|s| {
                let name = bundle_name(&s.plugin).to_owned();
                Some((name, s.page()?.address.clone(), s.mark.clone()))
            })
        };
        let door = page.and_then(|(name, address, mark)| {
            Some((name, ports::waits(&address, &ports::doors(&mark))?))
        });
        match door {
            Some((name, door)) => json!({ "plugin": name, "port": door.port, "at": door.at }),
            None => json!({ "plugin": null, "port": null, "at": null }),
        }
    }

    /// Neither the address nor what the plugin says is logged or given on.
    fn answer(self: &Arc<Self>, _: &Store, [mine, address]: [String; 2]) -> Result<Value, Refused> {
        let of_window = self.mine(&mine, |s| {
            (s.phase == Phase::Open, s.mark.clone(), s.touch.clone())
        });
        let (true, mark, touch) = of_window? else {
            return Err(conflict("The window is not open."));
        };
        let bad = |text: &str| Err(no(StatusCode::BAD_REQUEST, text));
        let Some(address) = ports::Local::read(&address) else {
            return bad(NOT_LOCAL);
        };
        let doors = ports::doors(&mark);
        let Some(door) = doors.into_iter().find(|door| door.port == address.port) else {
            return Err(conflict(NOT_WAITING));
        };
        touch.now_touched(); // else it can be held just now
        let text = match ports::give(door, &address) {
            ports::Heard::Took => "The plugin has it. Look at its window.",
            ports::Heard::Silent => {
                "The plugin has it, but does not say if it is right. Look at its window."
            }
            ports::Heard::Refused(status) => {
                let text = format!(
                    "The plugin did not take this address (error {status}). Start the sign-in again in its window."
                );
                return Err(conflict(text));
            }
            ports::Heard::Away => return Err(conflict(NOT_WAITING)),
        };
        Ok(json!({ "ok": true, "text": text }))
    }

    fn page_done(self: &Arc<Self>, _: &Store, [mine]: [String; 1]) -> Result<Value, Refused> {
        self.mine(&mine, |s| s.page = None)?;
        Ok(json!({ "ok": true }))
    }

    fn size(self: &Arc<Self>, _: &Store, [secret, room]: [String; 2]) -> Result<Value, Refused> {
        let bad = || no(StatusCode::BAD_REQUEST, "bad size");
        let room = Room::read(&room).ok_or_else(bad)?;
        let news = self.mine(&secret, |s| {
            let news = s.gpu && s.input.is_some() && s.room != Some(room);
            s.room = Some(room);
            news
        })?;
        match news {
            true => self.tell(&secret, &format!("size {}\n", room.text())),
            false => Ok(json!({ "ok": true })),
        }
    }

    /// One line for the plugin's program. A few bytes: never waits long.
    fn tell(&self, secret: &str, line: &str) -> Result<Value, Refused> {
        let sent = self.mine(secret, |s| {
            let input = s.input.as_mut()?;
            std::io::Write::write_all(input, line.as_bytes()).ok()
        })?;
        sent.ok_or_else(|| conflict("The window is not open."))?;
        Ok(json!({ "ok": true }))
    }

    fn done(self: &Arc<Self>, _: &Store, [secret]: [String; 1]) -> Result<Value, Refused> {
        self.mine(&secret, |_| ())?;
        let mut all = self.all();
        let setup = all.setup.as_mut().filter(|s| s.runs);
        setup.ok_or_else(|| conflict(SETUP_OVER))?.wish = Wish::Done;
        Ok(json!({ "ok": true }))
    }

    fn close(self: &Arc<Self>, _: &Store, [old]: [String; 1]) -> Result<Value, Refused> {
        self.mine(&old, |s| {
            s.secret = secret(); // nobody gets it
            s.stop.clone()
        })?
        .stop();
        Ok(json!({ "ok": true }))
    }
}

#[cfg(test)]
mod tests;
