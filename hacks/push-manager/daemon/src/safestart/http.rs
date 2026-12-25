//! /api/safestart: is Push Hack's screen on, why not, and at the next start. /prepare: hacks off now,
//! screen off from the next start. /on: takes that back, or tries again.

use super::{Guard, State, Trouble};
use crate::folders::answer;
use crate::link::{Link, Turn};
use crate::log;
use crate::system::json_answer;
use crate::web::{Refused, work};
use axum::Router;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use serde_json::json;
use std::sync::Arc;
use std::thread;
use tokio::sync::oneshot;

/// The guard with Go's turn: no job, restart or update beside a change. Also in read-only mode: that
/// is about files.
pub struct Changes {
    pub guard: Arc<Guard>,
    link: Link,
}

impl Changes {
    pub fn new(guard: Arc<Guard>, link: Link) -> Arc<Changes> {
        Arc::new(Changes { guard, link })
    }

    /// Hacks off, no hook from the next start. Some seconds, 4 minutes at most.
    pub fn prepare(&self) -> Result<State, Trouble> {
        self.run(|guard| guard.prepare())
    }

    pub fn screen_on(&self) -> Result<State, Trouble> {
        self.run(|guard| guard.screen_on())
    }

    fn run(&self, f: impl FnOnce(&Arc<Guard>) -> Result<(), Trouble>) -> Result<State, Trouble> {
        let held = self.link.turn(Turn::Prepare);
        let _held = held.map_err(|no| Trouble::Busy(no.text))?;
        let done = f(&self.guard);
        if let Err(e @ Trouble::Other(_)) = &done {
            log::line(&format!("safestart: {}", e.text()));
        }
        done.map(|()| self.guard.state())
    }
}

type Do = fn(&Changes) -> Result<State, Trouble>;

pub fn routes(changes: Arc<Changes>) -> Router {
    let (prepare, on) = (changes.clone(), changes.clone());
    Router::new()
        .route(
            "/api/safestart",
            any(async move |method: Method| state(changes, method).await),
        )
        .route(
            "/api/safestart/prepare",
            any(async move |method: Method| change(prepare, method, Changes::prepare).await),
        )
        .route(
            "/api/safestart/on",
            any(async move |method: Method| change(on, method, Changes::screen_on).await),
        )
}

async fn state(changes: Arc<Changes>, method: Method) -> Response {
    if method != Method::GET {
        return Refused::new(StatusCode::METHOD_NOT_ALLOWED, "GET required").into_response();
    }
    match work(move || Ok(changes.guard.state())).await {
        Ok(state) => json_answer(&state.json()),
        Err(e) => e.into_response(),
    }
}

/// It is made also when the client goes, on a thread of its own: it waits for all hacks.
async fn change(changes: Arc<Changes>, method: Method, f: Do) -> Response {
    if method != Method::POST {
        return Refused::new(StatusCode::METHOD_NOT_ALLOWED, "POST required").into_response();
    }
    let (told, done) = oneshot::channel();
    let run = move || _ = told.send(f(&changes));
    let no = |status, text: &str| answer(Err(Refused::new(status, text)));
    if let Err(e) = thread::Builder::new().name("safestart".into()).spawn(run) {
        return no(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
    }
    match done.await {
        Ok(Ok(state)) => json_answer(&json!({ "ok": true, "state": state.json() })),
        Ok(Err(e)) => {
            let status = match e {
                Trouble::NoGuard | Trouble::NoTimeout => StatusCode::NOT_IMPLEMENTED,
                Trouble::Busy(_) => StatusCode::CONFLICT,
                Trouble::Other(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            no(status, e.text())
        }
        Err(_) => no(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Push Manager has a bug here",
        ),
    }
}
