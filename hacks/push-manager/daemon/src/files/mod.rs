//! files of the user: list, upload, download, copy, rename, delete.

mod change;
mod form;
mod list;
mod place;
mod shelf;
mod steps;
mod transfer;
mod zip;

use crate::web::{App, Refused, work};
use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use place::{Folder, Roots};
use std::collections::HashMap;
use std::ffi::OsString;
use std::future::poll_fn;
use std::os::unix::ffi::OsStringExt;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use steps::Steps;
use tokio::sync::OwnedMutexGuard;

/// All routes are here. false: Go answers them.
pub const READY: bool = true;

/// What all routes share.
struct Files {
    app: Arc<App>,
    roots: Roots,
    steps: Steps,
    /// Who writes, for each disk. See `turn`.
    turns: Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>,
    /// Folders without old temporary files, and when we looked, see shelf.rs.
    swept: Mutex<Vec<((u64, u64), Instant)>>,
}

type Turn = OwnedMutexGuard<()>;

pub fn routes(app: Arc<App>) -> Router {
    let steps = Steps::new(app.tmp());
    routes_with(app, steps)
}

fn routes_with(app: Arc<App>, steps: Steps) -> Router {
    let files = Arc::new(Files {
        roots: Roots::new(&app.hello),
        steps,
        turns: Mutex::default(),
        swept: Mutex::default(),
        app,
    });
    macro_rules! route {
        ($f:path) => {{
            let files = files.clone();
            any(async move |request: Request| $f(files, request).await)
        }};
    }
    Router::new()
        .route("/api/list", route!(list::list))
        .route("/api/download", route!(transfer::download))
        .route("/api/upload", route!(transfer::upload))
        .route("/api/delete", route!(change::delete))
        .route("/api/copy", route!(change::copy))
        .route("/api/rename", route!(change::rename))
}

impl Files {
    fn may_write(&self) -> Result<(), Refused> {
        if self.app.hello.read_only {
            return Err(Refused::new(StatusCode::FORBIDDEN, "read-only mode"));
        }
        Ok(())
    }

    /// Waits for a disk, without a thread. Held for one piece only, so that nobody waits long. Who
    /// has one touches no other disk and takes no second one: a disk that hangs stops only itself.
    async fn turn(&self, disk: u64) -> Turn {
        let turn = {
            let mut all = self.turns.lock().unwrap();
            all.retain(|_, turn| Arc::strong_count(turn) > 1);
            all.entry(disk).or_default().clone()
        };
        turn.lock_owned().await
    }

    /// The end of a request that changed something on the disk of `on`, see `Steps::land`.
    async fn land(self: &Arc<Files>, on: Folder) -> Result<(), Refused> {
        let Some(disk) = self.steps.drive(&on) else {
            return Ok(());
        };
        let (files, turn) = (self.clone(), self.turn(disk).await);
        work(move || {
            let _turn = turn;
            files.steps.land(&on)
        })
        .await
    }
}

fn wrong(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::BAD_REQUEST, text)
}

/// Query as Go reads it: values are bytes, what cannot be read is left out.
struct Query {
    all: Vec<(Vec<u8>, Vec<u8>)>,
    /// Something was left out.
    bad: bool,
}

impl Query {
    fn new(uri: &Uri) -> Query {
        let mut query = Query {
            all: Vec::new(),
            bad: false,
        };
        let text = uri.query().unwrap_or("").as_bytes();
        for pair in text.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
            let n = pair.iter().position(|b| *b == b'=');
            let (key, value) = pair.split_at(n.unwrap_or(pair.len()));
            let value = value.strip_prefix(b"=").unwrap_or(value);
            match (form::unescaped(key, true), form::unescaped(value, true)) {
                (Some(key), Some(value)) if !pair.contains(&b';') => query.all.push((key, value)),
                _ => query.bad = true,
            }
        }
        query
    }

    /// The first with this name, or "".
    fn get(&self, key: &str) -> &[u8] {
        let found = self.all.iter().find(|p| p.0 == key.as_bytes());
        found.map_or(b"", |p| &p.1)
    }

    fn path(&self) -> Option<OsString> {
        let path = self.get("path");
        (!path.is_empty()).then(|| OsString::from_vec(path.to_vec()))
    }

    fn want_path(&self) -> Result<OsString, Refused> {
        self.path().ok_or_else(|| wrong("path required"))
    }

    fn advanced(&self) -> bool {
        self.get("advanced") == b"1"
    }
}

/// UTF-8 for JSON. Go puts one mark for each bad byte.
fn text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| '\u{fffd}'));
    }
    out
}

fn json(text: String) -> Response {
    ([(CONTENT_TYPE, "application/json")], text + "\n").into_response()
}

/// `{"copied": "/data/Music/a"}`
fn done(what: &str, path: &[u8]) -> Response {
    json(serde_json::json!({ what: text(path) }).to_string())
}

/// Next bytes of a request. None: all is there. Err: the client has gone.
async fn next(body: &mut Body) -> Option<Result<Bytes, axum::Error>> {
    poll_fn(|cx| Pin::new(&mut *body).poll_frame(cx))
        .await
        .map(|piece| piece.map(|f| f.into_data().unwrap_or_default()))
}

#[cfg(test)]
mod tests;
