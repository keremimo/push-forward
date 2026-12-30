//! A plugin's own window, for an app. The app that shows the window of the plugin that is selected
//! (`surface.plugin_view` in its hack.json, see surface.rs) asks here, with its name in the header
//! X-Push-Hack-App. Only while it has the surface for that: else 409.
//!
//!     POST /api/window/open {}                   the window of the plugin that is selected in Live. Gives
//!                                                {"window","bundle","over"}, or {"error"}: lines for the
//!                                                screen that say why there is none
//!     POST /api/window/tell {"window","lines"}   as /inside/window/tell (plugins/window/push.rs). While
//!                                                the window is open also "picture": where its picture is
//!     POST /api/window/rest {"window"}           nobody looks any more
//!
//! Which plugin and which device in Live it is, only we say: the app never names one, so it cannot open
//! another window than the one of the selection. The window is the one of the plugin that plays in Live,
//! and its end stays with the plugins' part: an app can only say that nobody looks.
//!
//! The picture is a file without a name (`push_draw::strip`). An app gets it as a file of this process,
//! /proc/<us>/fd/<n>, with device and inode: that number can be another file a moment later, and the app
//! must look before it reads.
//!
//! All asks run one after another on a thread of their own, never on a thread of `web::work`: to open a
//! window can take its time. When the app gives the surface away, we say `rest` for it.
//!
//! Locks: the surface first, then `Host::window`. Nobody asks the plugins' part with one of them.

use super::super::http::{APP, Answered, bad, conflict, json_answer, wrong};
use super::super::list::ascii;
use super::super::list::presets::plugins;
use super::{LIMIT, OPEN, reason, text};
use crate::screen::{Push, lock, log};
use crate::web::Refused;
use axum::Router;
use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::routing::any;
use serde_json::{Value, json};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

const MOST: usize = 64 << 10;
const NOT_SHOWN: &str = "this app does not show a plugin's window now";
const NO_PLUGIN: &str = "No plugin is selected in Live.";

type Job = Box<dyn FnOnce(&Arc<Push>) + Send>;
/// The app's name and what it sent.
type Ask = fn(&Arc<Push>, &str, &Value) -> Result<Value, Refused>;

/// What stays of an app's asks.
#[derive(Default)]
pub struct Host {
    /// The window that an app got from us, by its name at the plugins' part.
    window: Mutex<Option<String>>,
    /// To the thread that asks.
    jobs: Mutex<Option<Sender<Job>>>,
}

pub fn routes(p: &Arc<Push>) -> Router {
    let all: [(&str, Ask); 3] = [
        ("/api/window/open", Push::host_open),
        ("/api/window/tell", Push::host_tell),
        ("/api/window/rest", Push::host_rest),
    ];
    all.into_iter().fold(Router::new(), |routes, (path, f)| {
        let p = p.clone();
        routes.route(path, any(async move |r: Request| ask(&p, r, f).await))
    })
}

/// Gives the ask to its thread, and waits for the answer without a thread.
async fn ask(p: &Arc<Push>, request: Request, f: Ask) -> Answered {
    let (head, body) = request.into_parts();
    if head.method != Method::POST {
        return Err(wrong("POST required"));
    }
    let app = head.headers.get(APP).and_then(|v| v.to_str().ok());
    let app = app.unwrap_or("").to_owned();
    let body = to_bytes(body, MOST).await.map_err(|_| bad("too long"))?;
    let asked: Value = match body.is_empty() {
        true => json!({}),
        false => serde_json::from_slice(&body).map_err(|_| bad("bad JSON"))?,
    };
    let (send, answer) = oneshot::channel();
    p.host_job(Box::new(move |p| {
        let _ = send.send(f(p, &app, &asked));
    }));
    let gone = || Refused::new(StatusCode::SERVICE_UNAVAILABLE, "Push Manager is ending.");
    Ok(json_answer(&answer.await.map_err(|_| gone())??))
}

/// As lines for the screen: ASCII, and no longer than a line there.
fn lines(why: &str) -> String {
    let all: Vec<String> = why.lines().map(|line| ascii(line, 130)).collect();
    all.join("\n")
}

impl Push {
    /// One after another, on a thread that starts with the first of them.
    fn host_job(self: &Arc<Self>, job: Job) {
        let mut jobs = lock(&self.window.1.jobs);
        let job = match jobs.as_ref() {
            Some(to) => match to.send(job) {
                Ok(()) => return,
                Err(back) => back.0, // the thread has ended: a new one
            },
            None => job,
        };
        let (send, all) = channel::<Job>();
        let _ = send.send(job);
        *jobs = Some(send);
        self.spawn("window-host", move |p| {
            for job in all {
                job(p);
            }
        });
    }

    /// The selection whose window this app shows now. Err: it does not, 409.
    fn host_shows(&self, app: &str) -> Result<String, Refused> {
        let key = self.with_surface(|s, _| s.plugin_shown(app).map(String::from));
        key.ok_or_else(|| conflict(NOT_SHOWN))
    }

    fn host_open(self: &Arc<Self>, app: &str, _: &Value) -> Result<Value, Refused> {
        let key = self.host_shows(app)?;
        let no = |why: &str| Ok(json!({ "error": lines(why) }));
        let found = match plugins(self) {
            Ok((_, found)) if !found.is_empty() => found,
            Ok(_) => return no(NO_PLUGIN),
            Err(e) => return no(&reason(&e)),
        };
        let (bundle, device) = match self.device_of(&found) {
            Ok(found) => found,
            Err(why) => return no(&why),
        };
        // the answer can take seconds: another window goes first
        let body = json!({ "plugin": bundle, "device": device.to_string() }).to_string();
        let opened = match self.get("POST", "/inside/window/open", &body, OPEN) {
            Ok(opened) => opened,
            Err(e) => return no(&reason(&e)),
        };
        let window = text(&opened, "window");
        // the app can have given the surface away meanwhile, or show another plugin: then nobody looks
        let still = self.with_surface(|s, _| {
            let shown = s.plugin_shown(app) == Some(&*key);
            if shown {
                *lock(&self.window.1.window) = Some(window.clone());
            }
            shown
        });
        if !still {
            self.window_rest(&window);
            return Err(conflict(NOT_SHOWN));
        }
        log!("window: open for {app}");
        Ok(json!({ "window": window, "bundle": bundle, "over": opened["over"] == true }))
    }

    fn host_tell(self: &Arc<Self>, app: &str, asked: &Value) -> Result<Value, Refused> {
        self.host_shows(app)?;
        let body = json!({ "window": text(asked, "window"), "lines": text(asked, "lines") });
        // an error: the window is not the app's any more. To open it again says why
        let said = self.get("POST", "/inside/window/tell", &body.to_string(), LIMIT);
        let mut said = said.unwrap_or_else(|e| {
            log!("window: tell: {e}");
            Value::Null
        });
        if !said.is_object() {
            said = json!({ "phase": "ended" });
        }
        let error = text(&said, "error");
        if !error.is_empty() {
            said["error"] = json!(lines(&reason(&error)));
        }
        let open = said["phase"] == "open" && said["rests"] != true;
        if let Some(file) = self.app.strip.get().filter(|_| open)
            && let Ok(is) = file.metadata()
        {
            // we hold the file here, so the number is this file now
            let path = format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd());
            said["picture"] = json!({ "path": path, "device": is.dev(), "inode": is.ino() });
        }
        Ok(said)
    }

    /// Only the window that an app got from us: its name is the key.
    fn host_rest(self: &Arc<Self>, _: &str, asked: &Value) -> Result<Value, Refused> {
        let window = text(asked, "window");
        let ours = lock(&self.window.1.window)
            .take_if(|name| *name == window)
            .is_some();
        if ours {
            self.window_rest(&window);
        }
        Ok(json!({ "ok": ours }))
    }

    /// The app that showed a plugin's window gave the surface away. The surface is held: the plugins' part
    /// is asked later.
    pub(in crate::screen) fn host_left(&self) {
        if let Some(window) = lock(&self.window.1.window).take() {
            self.later(move |p| p.window_rest(&window));
        }
    }
}
