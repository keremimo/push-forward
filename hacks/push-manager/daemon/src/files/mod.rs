//! files of the user: list, upload, download, copy, rename, delete.

mod change;
pub mod drives;
pub mod form;
mod list;
pub mod place;
mod shelf;
pub mod steps;
mod transfer;
mod zip;

use crate::query::{Query, text};
use crate::web::{App, Refused, THREAD_WAIT};
use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use drives::{Claim, Drives, Names};
use place::Roots;
use std::collections::HashMap;
use std::ffi::OsString;
use std::future::poll_fn;
use std::os::unix::ffi::OsStringExt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use steps::Steps;
use tokio::sync::OwnedMutexGuard;
use tokio::time::Instant;

/// All routes are here. false: Go answers them.
pub const READY: bool = true;

/// What all routes share.
struct Files {
    app: Arc<App>,
    roots: Roots,
    steps: Arc<Steps>,
    /// Who writes, for each disk. See `turn`.
    turns: Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>,
    /// Work on drives has its own places.
    drives: Drives,
    /// Folders without old temporary files, and when we looked, see shelf.rs.
    swept: Mutex<Vec<((u64, u64), std::time::Instant)>>,
}

type Turn = OwnedMutexGuard<()>;

pub fn routes(app: Arc<App>) -> Router {
    let steps = app.steps();
    routes_with(app, steps)
}

fn routes_with(app: Arc<App>, steps: impl Into<Arc<Steps>>) -> Router {
    let files = Arc::new(Files {
        roots: Roots::new(&app.hello),
        steps: steps.into(),
        turns: Mutex::default(),
        drives: Drives::default(),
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

    /// Waits for a disk, without a thread. Of a file, held for one piece only, so that nobody waits
    /// long. Who has one changes no other disk and takes no second one: a disk that hangs stops only
    /// itself.
    async fn turn(&self, disk: u64) -> Turn {
        let turn = {
            let mut all = lock(&self.turns);
            all.retain(|_, turn| Arc::strong_count(turn) > 1);
            all.entry(disk).or_default().clone()
        };
        turn.lock_owned().await
    }

    /// The turn of a disk, and a place on the drives that the work touches. The turn first: who
    /// waits for it must not hold the places that a list of the same drive wants. Only a way over a
    /// drive to the disk of /data goes the other way round: who has the turn of that disk never waits
    /// for a drive.
    async fn turn_on(
        &self,
        disk: u64,
        names: &Names,
    ) -> Result<(Turn, Option<Claim>, Instant), Refused> {
        let until = || Instant::now() + THREAD_WAIT;
        if self.steps.is_ours(disk) {
            let claim = self.drives.claim(names, until()).await?;
            return Ok((self.turn(disk).await, claim, until()));
        }
        let turn = self.turn(disk).await;
        let until = until();
        Ok((turn, self.drives.claim(names, until).await?, until))
    }

    /// Work that changes this disk, in its turn.
    async fn change<T: Send + 'static>(
        &self,
        disk: u64,
        names: &Names,
        f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
    ) -> Result<T, Refused> {
        let (turn, claim, until) = self.turn_on(disk, names).await?;
        let f = move || {
            let _turn = turn;
            f()
        };
        drives::claimed(claim, names.clone(), until, f).await
    }
}

/// Also after a panic of another request: that one has failed, and the next must not fail with it.
fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wrong(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::BAD_REQUEST, text)
}

/// What all file routes read from the address.
impl Query {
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

fn json(text: impl Into<Vec<u8>>) -> Response {
    let mut text = text.into();
    text.push(b'\n');
    ([(CONTENT_TYPE, "application/json")], text).into_response()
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
