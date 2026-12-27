//! Support report: one ZIP that a user sends us when something is wrong. Made when asked, kept in memory
//! for an hour, one at a time. Its address has a random name, and a QR code of it lets a phone take the
//! file with no computer in between. For the code there is a short address, `/r/<id>`, also in big letters
//! (see `qr::link`).
//!
//! In it: `report.txt` (versions, the start check, services), the end of each log of ours, and the list of
//! add-ons. Each line goes through `setup::report::clean` first: no names of Sets, files and networks, no
//! serial numbers, no passwords. Logs of add-ons stay out: we do not know what they write.

use crate::brand;
use crate::files::zip::Writer;
use crate::front::Ends;
use crate::qr::{Code, link};
use crate::setup::place::{Place, service_name};
use crate::setup::report::{clean, end_of, text};
use crate::system::addresses;
use crate::update::finish::{Services, System};
use crate::web::{App, Refused, work};
use axum::extract::Path as Name;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Extension, Router};
use rustix::rand::{GetRandomFlags, getrandom};
use serde_json::{Value, json};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Then it is gone, and its address with it.
const KEEP: Duration = Duration::from_secs(3600);
/// Of each log, from its end.
const LOG: u64 = 256 << 10;
/// The ZIP writer takes no more at once.
const BLOCK: usize = 64 << 10;
/// Ours: we know what they write.
const LOGS: [&str; 5] = [
    "push-manager.log",
    "push-catalog.log",
    "push-display.log",
    "push-hook.log",
    "update.log",
];
const GONE: &str = "This report is gone. Make a new one.";
const NO_ADDRESS: &str = "Your Push is in no network that a phone can reach.";

/// Where it reads. A test has its own.
#[derive(Clone)]
struct At {
    /// "/" on a Push.
    root: PathBuf,
    /// Of the installer app, with its log.
    setup: PathBuf,
    /// "eth0: 192.0.2.7"
    addresses: fn() -> Vec<String>,
}

struct Made {
    id: String,
    zip: Vec<u8>,
    /// Then it is gone.
    until: Instant,
}

struct Reports {
    app: Arc<App>,
    at: At,
    now: Mutex<Option<Arc<Made>>>,
    /// One is made at a time.
    turn: tokio::sync::Mutex<()>,
}

pub fn routes(app: Arc<App>) -> Router {
    let at = At {
        root: "/".into(),
        setup: "/data/push-hack-setup".into(),
        addresses: || addresses::all().unwrap_or_default(),
    };
    routes_at(app, at)
}

fn routes_at(app: Arc<App>, at: At) -> Router {
    routes_of(Arc::new(Reports {
        app,
        at,
        now: Mutex::default(),
        turn: tokio::sync::Mutex::default(),
    }))
}

fn routes_of(all: Arc<Reports>) -> Router {
    let (file, short, big) = (all.clone(), all.clone(), all.clone());
    Router::new()
        .route(
            "/r/{id}",
            any(async move |method, Name(id): Name<String>| zip(&short, method, &id)),
        )
        .route(
            "/R/{id}",
            any(async move |method, Name(id): Name<String>| zip(&big, method, &id)),
        )
        .route(
            "/api/report",
            any(async move |method, ends| state(all, method, ends).await),
        )
        .route(
            "/api/report/{name}",
            any(async move |method, ends, Name(name): Name<String>| one(file, method, ends, &name)),
        )
}

type From = Option<Extension<Ends>>;

/// The address of the Push itself, without a name: not every phone finds `push.local`.
pub fn ip(text: &str) -> Option<&str> {
    let ip = text.rsplit(": ").next()?;
    ip.parse::<std::net::Ipv4Addr>().ok().map(|_| ip)
}

impl Reports {
    fn now(&self) -> Option<Arc<Made>> {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        if now
            .as_ref()
            .is_some_and(|made| Instant::now() >= made.until)
        {
            *now = None;
        }
        now.clone()
    }

    /// Where a phone finds us: the address this browser came to, else the first one of the Push.
    fn host(&self, from: &From) -> Option<String> {
        let ours = from
            .as_ref()
            .map(|Extension(ends)| ends.from.to_canonical());
        let ip = match ours {
            Some(IpAddr::V4(ip)) if !ip.is_loopback() => ip.to_string(),
            _ => (self.at.addresses)().iter().find_map(|a| ip(a))?.to_owned(),
        };
        Some(format!("http://{ip}:{}", self.app.port()))
    }

    fn about(&self, made: Option<Arc<Made>>, from: &From) -> Value {
        let Some(made) = made else {
            return json!({ "id": "" });
        };
        let path = format!("/api/report/{}.zip", made.id);
        let short = format!("/r/{}", made.id);
        let link = self.host(from).map(|host| format!("{host}{short}"));
        let left = made
            .until
            .saturating_duration_since(Instant::now())
            .as_secs()
            / 60;
        json!({
            "id": made.id,
            "name": name(&made.id),
            "size": made.zip.len(),
            "path": path,
            "short": short,
            "link": link.unwrap_or_default(),
            "minutes": left,
        })
    }
}

/// As the phone saves it.
fn name(id: &str) -> String {
    format!("{}-report-{id}.zip", brand::SLUG)
}

fn json_answer(value: &Value) -> Response {
    let kind = [
        (CONTENT_TYPE, "application/json"),
        (CACHE_CONTROL, "no-store"),
    ];
    (kind, value.to_string() + "\n").into_response()
}

/// GET: the one that is there. POST: a new one in its place.
async fn state(all: Arc<Reports>, method: Method, from: From) -> Result<Response, Refused> {
    if method == Method::GET {
        return Ok(json_answer(&all.about(all.now(), &from)));
    }
    if method != Method::POST {
        return Err(Refused::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "GET or POST only",
        ));
    }
    let _turn = all.turn.lock().await;
    let at = all.at.clone();
    let zip = work(move || pack(&at)).await?;
    let mut id = [0u8; 6];
    while getrandom(&mut id, GetRandomFlags::empty()) != Ok(id.len()) {}
    let made = Arc::new(Made {
        id: id.iter().map(|b| format!("{b:02x}")).collect(),
        zip,
        until: Instant::now() + KEEP,
    });
    *all.now.lock().unwrap_or_else(PoisonError::into_inner) = Some(made.clone());
    crate::log::line(&format!("report: made, {} bytes", made.zip.len()));
    Ok(json_answer(&all.about(Some(made), &from)))
}

fn gone() -> Refused {
    Refused::new(StatusCode::NOT_FOUND, GONE)
}

/// The file. `id`: big letters too, as a code has them.
fn zip(all: &Reports, method: Method, id: &str) -> Result<Response, Refused> {
    if method != Method::GET {
        return Err(Refused::new(StatusCode::METHOD_NOT_ALLOWED, "GET only"));
    }
    let id = id.to_ascii_lowercase();
    let made = all.now().filter(|made| made.id == id).ok_or_else(gone)?;
    let save = format!("attachment; filename=\"{}\"", name(&id));
    let head = [
        (CONTENT_TYPE, "application/zip".to_owned()),
        (CONTENT_DISPOSITION, save),
        (CACHE_CONTROL, "no-store".to_owned()),
    ];
    Ok((head, made.zip.clone()).into_response())
}

/// `<id>.zip`: the file. `<id>.svg`: the QR code of its short address.
fn one(all: Arc<Reports>, method: Method, from: From, file: &str) -> Result<Response, Refused> {
    let (id, kind) = file.rsplit_once('.').ok_or_else(gone)?;
    match kind {
        "zip" => zip(&all, method, id),
        "svg" if method == Method::GET => {
            all.now().filter(|made| made.id == id).ok_or_else(gone)?;
            let no = || Refused::new(StatusCode::SERVICE_UNAVAILABLE, NO_ADDRESS);
            let address = format!("{}/r/{id}", all.host(&from).ok_or_else(no)?);
            let code = Code::of(&link(&address)).ok_or_else(no)?;
            let head = [(CONTENT_TYPE, "image/svg+xml"), (CACHE_CONTROL, "no-store")];
            Ok((head, code.svg()).into_response())
        }
        _ => Err(gone()),
    }
}

/// Add-ons on this Push: folder, version, if it has a service (then it starts with the Push), and if it
/// runs now. No other word of `hack.json`. Not `enabled-hacks`: that is only the list that Prepare keeps.
fn add_ons(place: &Place, runs: &dyn Fn(&str) -> bool) -> String {
    let plain = |s: &str| {
        !s.is_empty()
            && s.len() < 60
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
    };
    let word = |yes: bool| if yes { "yes" } else { "no" };
    let mut all = Vec::new();
    let folders = fs::read_dir(place.base().join("hacks"));
    for one in folders.into_iter().flatten().flatten() {
        let id = one.file_name().to_string_lossy().into_owned();
        if !plain(&id) {
            continue;
        }
        let about = fs::read(one.path().join("hack.json")).unwrap_or_default();
        let about: Value = serde_json::from_slice(&about).unwrap_or_default();
        let version = about["version"]
            .as_str()
            .filter(|v| plain(v))
            .unwrap_or("-");
        let service = word(place.init(&id).exists());
        let runs = word(runs(&service_name(&id)));
        all.push(format!("{id} {version}, service {service}, runs {runs}"));
    }
    all.sort();
    all.join("\n") + "\n"
}

/// The end of a log, each line cleaned. The first line can be half: it goes.
fn log(path: &Path) -> String {
    let end = end_of(path, LOG);
    let whole = fs::metadata(path).is_ok_and(|m| m.len() <= LOG);
    let lines = end.lines().skip(if whole { 0 } else { 1 });
    let mut out = String::new();
    for line in lines.filter_map(clean) {
        out += &line;
        out.push('\n');
    }
    out
}

/// Blocks: reads files, and looks at the Push app.
fn pack(at: &At) -> Result<Vec<u8>, Refused> {
    let place = Place(at.root.clone());
    let base = place.base();
    let mut system = System::new();
    let report = text(&place, &at.setup, &mut system);
    let add_ons = add_ons(&place, &|service| system.is_alive(service));
    let mut files = vec![
        ("report.txt".to_owned(), report),
        ("add-ons.txt".to_owned(), add_ons),
    ];
    for name in LOGS {
        let path = base.join("logs").join(name);
        if path.exists() {
            files.push((format!("logs/{name}"), log(&path)));
        }
    }
    let (mut writer, mut out) = (Writer::new(), Vec::new());
    let broken = |e: std::io::Error| Refused::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    for (name, text) in files {
        writer.file(name.into_bytes(), text.len() as u64, &mut out);
        for block in text.as_bytes().chunks(BLOCK) {
            writer.data(block, &mut out).map_err(broken)?;
        }
        writer.end(&mut out).map_err(broken)?;
    }
    writer.finish(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests;
