//! /api/live/*, but the switch and the restart of Live. A trouble with Live is an answer with "ok": false,
//! never an error of the server.

use super::{OLD, SHORT, Script, installed, tree};
use crate::folders::{go_text, look};
use crate::web::Refused;
use axum::Router;
use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::thread;
use tokio::sync::oneshot;

type Answered = Result<Value, Refused>;

pub fn routes(script: Arc<Script>) -> Router {
    macro_rules! route {
        ($f:expr) => {{
            let script = script.clone();
            any(
                async move |request: Request| match $f(script, request).await {
                    Ok(value) => {
                        let text = go_text(&value, 2) + "\n";
                        ([(CONTENT_TYPE, "application/json")], text).into_response()
                    }
                    Err(e) => Refused::into_response(e),
                },
            )
        }};
    }
    Router::new()
        .route(
            "/api/live/play",
            route!(async |s, _| ask(s, |s| transport(s, "play")).await),
        )
        .route(
            "/api/live/stop",
            route!(async |s, _| ask(s, |s| transport(s, "stop")).await),
        )
        .route(
            "/api/live/playing",
            route!(async |s, _| ask(s, playing).await),
        )
        .route("/api/live/tempo", route!(async |s, _| ask(s, tempo).await))
        .route("/api/live/scale", route!(async |s, _| ask(s, scale).await))
        .route(
            "/api/live/plugins",
            route!(async |s, _| ask(s, plugins).await),
        )
        .route(
            "/api/live/plugin-tree",
            route!(async |s, _| ask(s, plugin_tree).await),
        )
        .route("/api/live/listen", route!(listen))
        .route("/api/live/load", route!(load))
        .route(
            "/api/live/script",
            route!(async |s, _| apart(s, |s| Ok(installed::state(s))).await),
        )
        .route("/api/live/script/remove-old", route!(remove_old))
}

/// On a thread of its own: Live can take its time. `web::work` is not for that.
async fn apart(
    script: Arc<Script>,
    f: impl FnOnce(&Script) -> Answered + Send + 'static,
) -> Answered {
    let failed = |e: String| Refused::new(StatusCode::INTERNAL_SERVER_ERROR, e);
    let (told, done) = oneshot::channel();
    let run = move || _ = told.send(f(&script));
    let begun = thread::Builder::new().name("live".into()).spawn(run);
    begun.map_err(|e| failed(e.to_string()))?;
    let bug = |_| failed("Push Manager has a bug here".into());
    done.await.map_err(bug)?
}

/// The fields of the answer, or why not.
async fn ask(
    script: Arc<Script>,
    f: impl FnOnce(&Script) -> Result<Value, String> + Send + 'static,
) -> Answered {
    let answer =
        move |script: &Script| Ok(f(script).unwrap_or_else(|e| json!({ "error": e, "ok": false })));
    apart(script, answer).await
}

fn transport(script: &Script, command: &str) -> Result<Value, String> {
    script.call("transport", command, Value::Null, SHORT)?;
    Ok(json!({ "ok": true }))
}

fn state(script: &Script) -> Result<Map<String, Value>, String> {
    match script.call("transport", "get", Value::Null, SHORT)? {
        Value::Object(all) => Ok(all),
        _ => Err(OLD.into()),
    }
}

fn playing(script: &Script) -> Result<Value, String> {
    let on = state(script)?
        .get("playing")
        .map_or(Some(false), Value::as_bool);
    Ok(json!({ "ok": true, "playing": on.ok_or(OLD)? }))
}

fn tempo(script: &Script) -> Result<Value, String> {
    let bpm = state(script)?.get("tempo").cloned().unwrap_or(json!(0));
    match bpm.is_number() {
        true => Ok(json!({ "bpm": plain(bpm), "ok": true })),
        false => Err(OLD.into()),
    }
}

/// The Set's scale, the one that Push's Scale button edits. "supported" is false on a Live without it.
fn scale(script: &Script) -> Result<Value, String> {
    let data = script.call("notes", "scale", Value::Null, SHORT)?;
    let on = |key: &str| data.get(key).map_or(Some(false), Value::as_bool);
    let (supported, mode) = (on("supported").ok_or(OLD)?, on("mode").ok_or(OLD)?);
    let root = super::number(&data, "root").ok_or(OLD)?;
    let intervals = data["intervals"].clone();
    let n = match &intervals {
        Value::Null => 0,
        all => all.as_array().ok_or(OLD)?.len(),
    };
    if supported && (!(0..=11).contains(&root) || n == 0) {
        return Err(format!("scale: implausible scale {data}"));
    }
    Ok(json!({
        "intervals": intervals,
        "mode": mode,
        "name": super::text(&data, "name").ok_or(OLD)?,
        "ok": true,
        "root": root,
        "supported": supported,
    }))
}

fn plugins(script: &Script) -> Result<Value, String> {
    let all = tree::Node {
        plugins: script.plugins()?,
        ..Default::default()
    };
    Ok(json!({ "ok": true, "plugins": all.json()["plugins"] }))
}

/// A bad file: a note, and folders by vendor. The note goes to the Push's screen: ASCII only.
fn plugin_tree(script: &Script) -> Result<Value, String> {
    let plugins = script.plugins()?;
    let (folders, note) = match look(&script.folders) {
        Ok(folders) => (folders, String::new()),
        Err(e) => (Vec::new(), format!("plugin-folders.json is not valid: {e}")),
    };
    let note: String = note.chars().filter(|c| (' '..='~').contains(c)).collect();
    Ok(json!({ "note": note, "ok": true, "tree": tree::build(&plugins, &folders).json() }))
}

fn bad(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::BAD_REQUEST, text)
}

fn post(request: &Request, text: &str) -> Result<(), Refused> {
    match request.method() == Method::POST {
        true => Ok(()),
        false => Err(Refused::new(StatusCode::METHOD_NOT_ALLOWED, text)),
    }
}

async fn body(request: Request) -> Result<Map<String, Value>, String> {
    let body = to_bytes(request.into_body(), 64 << 10)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

/// The silent MIDI track that listens to the selected one. GET: its state. POST {"on", "port"}. The
/// answer is the script's own.
async fn listen(script: Arc<Script>, request: Request) -> Answered {
    let (mut command, mut args) = ("get", Value::Null);
    if request.method() == Method::POST {
        let body = body(request)
            .await
            .map_err(|e| bad(format!("bad JSON: {e}")))?;
        let port = body.get("port").and_then(Value::as_str).unwrap_or_default();
        command = match body.get("on") == Some(&json!(true)) {
            false => "off",
            true if port.is_empty() || port.contains(['\n', '\r']) => {
                return Err(bad("port: a MIDI port name is needed"));
            }
            true => "on",
        };
        if command == "on" {
            args = json!({ "port": port });
        }
    }
    let asks = move |script: &Script| match script.call("listen", command, args, SHORT)? {
        data @ Value::Object(_) => Ok(plain(data)),
        _ => Err(OLD.into()),
    };
    ask(script, asks).await
}

/// As Go writes what it has read: keys in order, 1.0 as 1.
fn plain(mut value: Value) -> Value {
    value.sort_all_objects();
    fn numbers(value: &mut Value) {
        match value {
            Value::Array(all) => all.iter_mut().for_each(numbers),
            Value::Object(all) => all.values_mut().for_each(numbers),
            Value::Number(n) if n.is_f64() => {
                let whole = n.as_f64().filter(|n| n.fract() == 0.0 && n.abs() < 1e15);
                if let Some(whole) = whole {
                    *value = json!(whole as i64);
                }
            }
            _ => {}
        }
    }
    numbers(&mut value);
    value
}

/// {"name", "category", "type": "preset" | "sample" | "plugin", "preset"}
async fn load(script: Arc<Script>, request: Request) -> Answered {
    post(&request, "POST required")?;
    let body = body(request).await.map_err(|_| bad("name required"))?;
    let get = |key: &str| super::text(&Value::Object(body.clone()), key);
    let all = [get("name"), get("category"), get("type"), get("preset")];
    let [Some(name), Some(category), Some(kind), Some(preset)] = all else {
        return Err(bad("name required"));
    };
    if name.is_empty() {
        return Err(bad("name required"));
    }
    let loads = move |script: &Script| {
        match &*kind {
            "sample" => script.load_sample(&name),
            "plugin" => script.load_plugin(&name, &preset),
            _ => script.load(&name, &category),
        }?;
        Ok(json!({ "ok": true }))
    };
    ask(script, loads).await
}

/// {"name": "PushHackBrowser"}
async fn remove_old(script: Arc<Script>, request: Request) -> Answered {
    post(&request, "POST only")?;
    let body = body(request).await.map_err(|_| bad("bad JSON"))?;
    let name = super::text(&Value::Object(body), "name").ok_or_else(|| bad("bad JSON"))?;
    let remove = move |script: &Script| {
        installed::remove_old(script, &name)?;
        Ok(installed::state(script))
    };
    apart(script, remove).await
}
