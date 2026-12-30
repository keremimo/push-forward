//! /api/surface*: Home and the sessions of apps. /api/ui/tabs, /api/hacks/installed.

use super::http::{Answered, Asked, away, bad, conflict, failed, json_answer, route, wrong};
use super::surface::{Event, Io, Surface};
use super::{Push, stream, tabs};
use crate::query::{Query, text};
use crate::web::{Refused, work};
use axum::Router;
use axum::body::Bytes;
use axum::extract::RawQuery;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::any;
use push_screen::{Pass, Region};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::time::{interval, timeout};

const MOST: usize = 4 << 10;
/// An app that does not read for so long is gone.
const PATIENCE: Duration = Duration::from_secs(5);
const PING: Duration = Duration::from_secs(1);

pub fn routes(p: &Arc<Push>) -> Router {
    let mut all = Router::new();
    all = route(all, p, "/api/surface", MOST, |p, _| Ok(state(p)));
    all = route(all, p, "/api/surface/status", MOST, status);
    all = route(all, p, "/api/surface/input", MOST, input);
    all = route(all, p, "/api/surface/leave", MOST, leave);
    all = route(all, p, "/api/surface/open", MOST, open);
    all = route(all, p, "/api/surface/star", MOST, star);
    all = route(all, p, "/api/ui/tabs", 1 << 20, ui_tabs);
    all = route(all, p, "/api/hacks/installed", MOST, |p, _| {
        let all = p.hacks();
        Ok(json_answer(&all.iter().map(|h| h.json()).collect()))
    });
    let p = p.clone();
    all.route(
        "/api/surface/session",
        any(async move |RawQuery(q): RawQuery| session(p, Query::new(q.as_deref())).await),
    )
}

fn state(p: &Arc<Push>) -> Response {
    let (mut all, more) = p.with_surface(|s, io| {
        let v = s.view(io);
        let entries: Value = v.entries.iter().map(|e| e.json()).collect();
        let (owner, app) = s.owner();
        let all = json!({"owner": owner.name(), "app": app, "last": v.last, "entries": entries});
        (all, s.device_view())
    });
    let mut device = p.device_state();
    for (key, value) in more {
        device[key] = value;
    }
    all["device_view"] = device;
    json_answer(&all)
}

/// What the font has.
pub fn ascii(s: &str) -> String {
    s.chars().filter(|c| (' '..='~').contains(c)).collect()
}

fn status(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let app = f.text("app")?;
    let mut lines = f.list("lines", |v| v.as_str().map(ascii))?.into_iter();
    let lines = std::array::from_fn(|_| lines.next().unwrap_or_default());
    p.with_surface(|s, io| s.status(io, &app, lines))
        .map_err(conflict)?;
    Ok(json_answer(&json!({"ok": true})))
}

/// Does it, and answers with the new state.
fn act(p: &Arc<Push>, f: impl FnOnce(&mut Surface, &dyn Io) -> Result<(), String>) -> Answered {
    p.with_surface(f).map_err(conflict)?;
    Ok(state(p))
}

fn input(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let (app, on) = (f.text("app")?, f.yes("input")?);
    act(p, |s, io| s.set_input(io, &app, on))
}

fn leave(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let (app, home) = (f.text("app")?, f.text("to")? == "home");
    act(p, |s, io| s.leave(io, &app, home))
}

fn open(p: &Arc<Push>, r: Asked) -> Answered {
    if p.app.quiet() {
        return Err(away(super::QUIET));
    }
    r.want_post()?;
    let id = r.fields("bad JSON")?.text("id")?;
    act(p, |s, io| s.open(io, &id))
}

fn star(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let (id, star, first) = (f.text("id")?, f.yes("star")?, f.yes("super")?);
    act(p, |s, io| {
        io.set_star(&id, star, first);
        s.redraw(io);
        Ok(())
    })
}

fn ui_tabs(p: &Arc<Push>, r: Asked) -> Answered {
    if r.post() {
        let all = r
            .body
            .as_deref()
            .and_then(|b| serde_json::from_slice(b).ok());
        let all = all.and_then(|v| tabs::choices(&v));
        let all = all.ok_or_else(|| bad("invalid body: a list of entries is wanted"))?;
        p.tabs
            .save(all)
            .map_err(|e| failed(format!("save failed: {e}")))?;
        p.list_reload();
    } else if !r.get() {
        return Err(wrong("GET or POST only"));
    }
    let all: Value = p.entries().iter().map(|e| e.json()).collect();
    Ok(json_answer(&json!({"entries": all, "max": tabs::MOST})))
}

// ---- an app that runs

const NO_REGION: &str =
    "region: column,row,width,height of pads inside the 8 x 8, for example 6,0,2,2";

/// "6,0,2,2": column and row from the bottom left, width, height. None: not four numbers inside the pads.
fn region(asked: &str) -> Option<Region> {
    let all: Vec<u8> = asked
        .split(',')
        .map(|n| n.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [column, row, width, height] = all[..] else {
        return None;
    };
    let region = Region {
        column,
        row,
        width,
        height,
    };
    // as the hook reads it: what it would not take is no region
    Region::read(region.write()).map(|_| region)
}

/// Open as long as the app runs: server-sent events, and a line each second, so that both sides see soon
/// when the other one is gone.
async fn session(p: Arc<Push>, q: Query) -> Answered {
    if p.app.quiet() {
        return Err(away(super::QUIET));
    }
    let app = text(q.get("app"));
    let mut pass = Pass {
        ccs: 0,
        pads: q.get("pads") == b"1",
        region: None,
    };
    let region = match &*text(q.get("region")) {
        "" => None,
        asked => Some(region(asked).ok_or_else(|| bad(NO_REGION))?),
    };
    for cc in text(q.get("pass_cc")).split(',') {
        if let Some(cc) = cc.trim().parse().ok().filter(|cc: &u8| *cc < 128) {
            pass.ccs |= 1 << cc;
        }
    }
    let (at, name) = (p.clone(), app.clone());
    let (number, events, owner) = work(move || {
        let card = at.home_entries().iter().any(|e| e.app && e.id == name);
        if !card && at.plugin_view_app().as_deref() != Some(&*name) {
            let text = format!(
                "no app {name:?}: an installed, enabled hack with \"surface\" in its hack.json"
            );
            return Err(Refused::new(StatusCode::NOT_FOUND, text));
        }
        if region.is_some() {
            at.look_for_regions(); // reads the hook: not with the surface
        }
        Ok(at.with_surface(|s, io| {
            let (number, events) = s.connect(io, &name, pass, region);
            let (owner, app) = s.owner();
            (number, events, json!({"owner": owner.name(), "app": app}))
        }))
    })
    .await?;
    let (send, answer) = stream::events();
    tokio::spawn(async move {
        talk(&p, &send, events, owner).await;
        drop(send);
        p.later(move |p| p.with_surface(|s, io| s.close(io, &app, number)));
    });
    Ok(answer)
}

/// Until one side is gone.
async fn talk(p: &Push, to: &Sender<Bytes>, mut events: Receiver<Event>, owner: Value) {
    let write = async |text: String| {
        let sent = timeout(PATIENCE, to.send(text.into())).await;
        matches!(sent, Ok(Ok(())))
    };
    let event = |(name, data): Event| format!("event: {name}\ndata: {data}\n\n");
    if !write(event(("ready", owner))).await {
        return;
    }
    // one that starts again while it stands in for Push's device view: nothing else changes then
    p.later(|p| p.look_at_device());
    let mut ping = interval(PING);
    ping.tick().await; // the first comes at once
    loop {
        let text = tokio::select! {
            _ = to.closed() => return,
            next = events.recv() => match next {
                Some(next) => event(next),
                None => return,
            },
            _ = ping.tick() => ": ping\n\n".into(),
        };
        if !write(text).await {
            return;
        }
    }
}
