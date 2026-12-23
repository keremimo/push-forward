//! state of the Push: roots, stats, unmount, USB input. Answers as Go's main.go, stats.go and
//! usbinput.go. Nothing of a drive stays open here.

mod addresses;
mod modprobe;
mod stats;
#[cfg(test)]
mod tests;

use crate::web::{App, Refused, work};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::RawQuery;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use percent_encoding::percent_decode;
use rustix::io::Errno;
use rustix::mount::{UnmountFlags, unmount};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::pin::pin;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::timeout;

/// All routes are here. false: Go answers them.
pub const READY: bool = true;

/// Threads of `web::work` for roots, and as many for stats: a broken drive or process can hold them.
const PLACES: usize = 4;
/// For one of them, then 503.
const PLACE_WAIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 10 });
/// Of a JSON body.
const MOST: usize = 64 << 10;

/// Where all is. Tests have their own.
struct At {
    proc: PathBuf,
    sys: PathBuf,
    locks: PathBuf, // of mount.sh, for each drive
    modprobe: PathBuf,
    unmount: fn(&Path) -> io::Result<()>,
    disk: fn(&Path) -> io::Result<[u64; 2]>,
}

struct System {
    app: Arc<App>,
    at: At,
    roots: Arc<Semaphore>,
    stats: Arc<Semaphore>,
    usbhid: Arc<Semaphore>, // one: the last wish must win
    drives: Mutex<HashMap<OsString, Weak<Semaphore>>>, // that somebody takes off now
}

pub fn routes(app: Arc<App>) -> Router {
    let at = At {
        proc: "/proc".into(),
        sys: "/sys".into(),
        locks: "/tmp".into(),
        modprobe: "modprobe".into(),
        // NOFOLLOW: a link must not take another disk away
        unmount: |drive| Ok(unmount(drive, UnmountFlags::NOFOLLOW)?),
        disk: stats::disk,
    };
    routes_at(app, at)
}

fn routes_at(app: Arc<App>, at: At) -> Router {
    let s = Arc::new(System {
        app,
        at,
        roots: Arc::new(Semaphore::new(PLACES)),
        stats: Arc::new(Semaphore::new(PLACES)),
        usbhid: Arc::new(Semaphore::new(1)),
        drives: Mutex::default(),
    });
    let (stats, off, hid, state) = (s.clone(), s.clone(), s.clone(), s.clone());
    Router::new()
        .route(
            "/api/roots",
            any(async move |RawQuery(q): RawQuery| roots(s, q).await),
        )
        .route(
            "/api/stats",
            any(async move |headers: HeaderMap| stats::answer(stats, &headers).await),
        )
        .route(
            "/api/unmount",
            any(async move |RawQuery(q): RawQuery| eject(off, q).await),
        )
        .route(
            "/api/input/usbhid",
            any(async move |method: Method, body: Body| usbhid(hid, method, body).await),
        )
        .route(
            "/api/input/usbhid/status",
            any(async move || state.usbhid_state()),
        )
}

/// First come, first served. None free for 10 s: 503.
async fn place(places: Arc<Semaphore>) -> Result<OwnedSemaphorePermit, Refused> {
    let place = timeout(PLACE_WAIT, places.acquire_owned()).await;
    place.ok().and_then(Result::ok).ok_or_else(busy)
}

fn busy() -> Refused {
    let text = "Push Manager is busy. Try again in a moment.";
    Refused::new(StatusCode::SERVICE_UNAVAILABLE, text)
}

/// `web::work` for a look at a drive. Short, but a broken drive can hang: it holds `PLACES` of the
/// threads at most, also when the clients have gone.
async fn look<T: Send + 'static>(
    places: Arc<Semaphore>,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Refused> {
    let place = place(places).await?;
    let done = work(move || {
        let _place = place;
        Ok(f())
    });
    done.await
}

/// A change that can take long: on a thread of its own, none of `web::work`. It is made also when the
/// client goes while it waits or runs, as in Go. The 503 is only for a client that hears it. At the
/// end of the program nobody asks for what still waits. For rare things: a new thread is dear.
async fn apart<T: Send + 'static>(
    places: Arc<Semaphore>,
    f: impl FnOnce(oneshot::Sender<T>) + Send + 'static,
) -> Result<T, Refused> {
    let (client, _here) = oneshot::channel::<()>(); // closed when we are dropped
    let done = tokio::spawn(async move {
        let mut place = pin!(places.acquire_owned()); // keeps its turn
        let place = match timeout(PLACE_WAIT, place.as_mut()).await {
            Err(_) if client.is_closed() => place.await,
            Err(_) => return Err(busy()),
            Ok(place) => place,
        };
        let place = place.map_err(|_| busy())?;
        let (say, said) = oneshot::channel();
        let begun = thread::Builder::new().spawn(move || {
            let _place = place;
            f(say)
        });
        begun.map_err(|_| busy())?;
        Ok(said.await.expect("the thread has a bug, logged"))
    });
    done.await.expect("logged") // 500, see web::catch
}

/// Go's httpx.JSON.
fn json_answer(value: &Value) -> Response {
    let text = format!("{value:#}\n");
    ([(CONTENT_TYPE, "application/json")], text).into_response()
}

/// Bytes that are no UTF-8 become marks, one for each byte, as Go's JSON does.
fn text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for part in bytes.utf8_chunks() {
        out.push_str(part.valid());
        out.extend(part.invalid().iter().map(|_| '\u{fffd}'));
    }
    out
}

/// First value with this name. Go's url.ParseQuery: a pair with a bad % or a ; does not count.
fn value_of(query: Option<&str>, name: &str) -> Vec<u8> {
    let decode = |text: &str| {
        let mut parts = text.as_bytes().split(|b| *b == b'%');
        parts.next();
        let good = parts.all(|p| p.len() > 1 && p[..2].iter().all(u8::is_ascii_hexdigit));
        good.then(|| percent_decode(text.replace('+', " ").as_bytes()).collect::<Vec<u8>>())
    };
    let pairs = query.unwrap_or_default().split('&');
    pairs
        .filter(|pair| !pair.contains(';'))
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
        .filter(|(key, _)| decode(key).is_some_and(|key| key == name.as_bytes()))
        .find_map(|(_, value)| decode(value))
        .unwrap_or_default()
}

async fn roots(s: Arc<System>, query: Option<String>) -> Result<Response, Refused> {
    let advanced = value_of(query.as_deref(), "advanced") == b"1";
    let all = look(s.roots.clone(), move || all_roots(&s.app, advanced));
    Ok(json_answer(&all.await?))
}

fn all_roots(app: &App, advanced: bool) -> Value {
    let hello = &app.hello;
    let mut all = Vec::new();
    for root in &hello.roots {
        if *root == hello.media {
            all.extend(drives(root));
            continue;
        }
        let name = root.file_name().unwrap_or(root.as_os_str());
        all.push(json!({
            "path": text(root.as_os_str().as_bytes()),
            "name": text(name.as_bytes()),
            "exists": fs::metadata(root).is_ok(),
        }));
    }
    if advanced {
        let path = text(hello.files.as_os_str().as_bytes());
        all.push(json!({"path": path, "name": "data (read-only)", "exists": true}));
    }
    Value::Array(all)
}

/// Folders on another disk than `media`: the others are leftovers. Swap is not for files.
fn drives(media: &Path) -> Vec<Value> {
    let Ok(own) = fs::metadata(media).map(|m| m.dev()) else {
        return Vec::new();
    };
    let mounted = |path: &Path| fs::metadata(path).is_ok_and(|m| m.dev() != own);
    names(media)
        .into_iter()
        .filter(|(name, folder)| *folder && !name.as_bytes().starts_with(b"swap"))
        .map(|(name, _)| (media.join(&name), name))
        .filter(|(path, _)| mounted(path))
        .map(|(path, name)| {
            json!({
                "path": text(path.as_os_str().as_bytes()),
                "name": text(name.as_bytes()),
                "exists": true,
                "removable": true,
            })
        })
        .collect()
}

/// In a folder, by bytes, and if it is a folder itself. Not there: empty.
fn names(folder: &Path) -> Vec<(OsString, bool)> {
    let mut all: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name(), e.file_type().is_ok_and(|t| t.is_dir())))
        .collect();
    all.sort_unstable();
    all
}

async fn eject(s: Arc<System>, query: Option<String>) -> Result<Response, Refused> {
    let path = PathBuf::from(OsString::from_vec(value_of(query.as_deref(), "path")));
    let Some(name) = drive_name(&s.app.hello.media, &path) else {
        let text = "only /run/media/* paths allowed";
        return Err(Refused::new(StatusCode::FORBIDDEN, text));
    };
    let done = apart(s.drive(&name), move |say| {
        let drive = s.app.hello.media.join(&name);
        let done = (s.at.unmount)(&drive)
            .map_err(|e| refused(&name, &e))
            .map(|()| {
                // else mount.sh does not mount it the next time
                let mut lock = OsString::from(".automount-");
                lock.push(&name);
                let _ = fs::remove_file(s.at.locks.join(lock));
                json!({"unmounted": text(drive.as_os_str().as_bytes())})
            });
        let _ = say.send(done);
    });
    Ok(json_answer(&done.await??))
}

/// The name right under `media`, after "." and ".." are gone, as Go's filepath.Clean does it.
fn drive_name(media: &Path, path: &Path) -> Option<OsString> {
    if !path.is_absolute() {
        return None;
    }
    let mut clean = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::Normal(name) => clean.push(name),
            Component::ParentDir => _ = clean.pop(),
            _ => {}
        }
    }
    (clean.parent() == Some(media)).then(|| clean.file_name().map(OsStr::to_owned))?
}

/// 500 with "<name>: <reason>", in one line.
fn refused(name: &OsStr, e: &io::Error) -> Refused {
    let name = text(name.as_bytes()).replace(char::is_control, " ");
    let reason = if e.raw_os_error() == Some(Errno::BUSY.raw_os_error()) {
        "device or resource busy".into() // musl: Resource busy
    } else {
        let reason = e.to_string();
        reason
            .split(" (os error")
            .next()
            .unwrap_or_default()
            .to_string()
    };
    let text = format!("{name}: {reason}");
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text)
}

impl System {
    /// One place for each drive: one that hangs stops no other.
    fn drive(&self, name: &OsStr) -> Arc<Semaphore> {
        let mut drives = self.drives.lock().unwrap();
        drives.retain(|_, place| place.strong_count() > 0);
        drives.get(name).and_then(Weak::upgrade).unwrap_or_else(|| {
            let place = Arc::new(Semaphore::new(1));
            drives.insert(name.into(), Arc::downgrade(&place));
            place
        })
    }

    /// Loaded: a USB keyboard or mouse works.
    fn usbhid_state(&self) -> Response {
        let on = fs::metadata(self.at.sys.join("module/usbhid")).is_ok();
        json_answer(&json!({ "enabled": on }))
    }
}

async fn usbhid(s: Arc<System>, method: Method, body: Body) -> Result<Response, Refused> {
    if method != Method::POST {
        let text = "POST required";
        return Err(Refused::new(StatusCode::METHOD_NOT_ALLOWED, text));
    }
    let body = to_bytes(body, MOST).await.ok();
    let Some(on) = body.and_then(|body| enabled(&body)) else {
        return Err(Refused::new(StatusCode::BAD_REQUEST, "bad JSON"));
    };
    // -r takes usbkbd and usbmouse too. a device that is in use: an error, no harm
    let args: &[&str] = if on { &["usbhid"] } else { &["-r", "usbhid"] };
    let done = apart(s.usbhid.clone(), move |say| {
        modprobe::run(&s.app, &s.at.modprobe, args, |done| {
            let _ = say.send(done.map(|()| s.usbhid_state())); // before the next one begins
        });
    });
    done.await?
}

/// No key: false, as Go. But never for a key that is only written in another way.
fn enabled(body: &[u8]) -> Option<bool> {
    let all = match serde_json::from_slice(body).ok()? {
        Value::Object(all) => all,
        Value::Null => Map::new(),
        _ => return None,
    };
    let other = |key: &String| key != "enabled" && key.eq_ignore_ascii_case("enabled");
    if all.keys().any(other) {
        return None;
    }
    match all.get("enabled") {
        None | Some(Value::Null) => Some(false),
        Some(on) => on.as_bool(),
    }
}
