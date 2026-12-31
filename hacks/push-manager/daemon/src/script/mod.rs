//! The Remote Script PushHack, inside Live: what it is asked, and its files. It is on 127.0.0.1:7704.
//! One line of JSON each way, one connection for each request:
//! {"id":1,"ns":"transport","cmd":"get"}, then {"id":1,"ok":true,"data":{..}} or
//! {"ok":false,"error":"code"}.

mod installed;
mod routes;
mod tree;

pub use routes::routes;

use crate::link::Hello;
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// For what the script knows at once.
pub const SHORT: Duration = Duration::from_secs(3);
/// A load walks Live's browser on its engine thread and answers when it is done.
pub const LOAD: Duration = Duration::from_secs(25);
const CONNECT: Duration = Duration::from_secs(2);
/// Of an answer: the plugins with all their presets.
const MOST: u64 = 64 << 20;

const OLD: &str =
    "the Remote Script does not answer like PushHack (install PushHack, or update it)";

/// Where the script is, and what goes with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    pub address: SocketAddr,
    /// Live's folder Remote Scripts.
    pub root: PathBuf,
    /// plugin-folders.json
    pub folders: PathBuf,
}

/// A plugin that Live has scanned, with the preset files that it knows for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub vendor: String,
    pub name: String,
    pub presets: Value,
}

/// Live's `performance_impact` of a track that costs something. Empty ones have up to 0.008, a synth that plays
/// a chord 0.06.
const MUCH: f64 = 0.02;

/// How full Live is, by Live itself. Percent of the time that it has for each block of sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub average: f64,
    pub peak: f64,
    /// Names of the tracks that cost the most, the first one first. Empty: none costs much.
    pub heaviest: Vec<String>,
}

impl Usage {
    /// From the script's `usage.get`. None: no answer that we know.
    pub fn read(data: &Value) -> Option<Usage> {
        let track = |t: &Value| {
            let much = t["impact"].as_f64()? >= MUCH;
            much.then(|| t["name"].as_str().map(Into::into))?
        };
        Some(Usage {
            average: data["average"].as_f64()?,
            peak: data["peak"].as_f64()?,
            heaviest: data["tracks"]
                .as_array()?
                .iter()
                .filter_map(track)
                .collect(),
        })
    }
}

impl Script {
    /// None: not here, as in some tests.
    pub fn new(hello: &Hello) -> Option<Arc<Script>> {
        Some(Arc::new(Script {
            address: ([127, 0, 0, 1], 7704).into(),
            root: hello.script.clone()?,
            folders: hello.plugins.as_ref()?.folders.clone(),
        }))
    }

    /// One request. `space` "": a command of the script itself. Gives "data". Waits: never from a
    /// thread that draws or reads buttons.
    pub fn call(
        &self,
        space: &str,
        command: &str,
        args: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        let mut request = json!({ "id": 1, "cmd": command });
        if !space.is_empty() {
            request["ns"] = space.into();
        }
        if let (Some(request), Value::Object(args)) = (request.as_object_mut(), args) {
            request.extend(args);
        }
        let line = self.send(&request, limit)?;
        // the old PushHackBrowser answers "OK" or "ERROR", no JSON
        let answer: Map<String, Value> = serde_json::from_slice(&line).map_err(|_| OLD)?;
        match answer.get("ok") {
            Some(Value::Bool(true)) => Ok(answer.get("data").cloned().unwrap_or_default()),
            Some(Value::Bool(false)) => Err(words(answer.get("error").and_then(Value::as_str))),
            _ => Err(OLD.into()),
        }
    }

    fn send(&self, request: &Value, limit: Duration) -> Result<Vec<u8>, String> {
        let address = self.address;
        let stream = TcpStream::connect_timeout(&address, CONNECT)
            .map_err(|e| format!("dial tcp {address}: {}", say(&e)))?;
        let failed = |e: io::Error| format!("tcp {address}: {}", say(&e));
        stream.set_write_timeout(Some(limit)).map_err(failed)?;
        stream.set_read_timeout(Some(limit)).map_err(failed)?;
        (&stream)
            .write_all(format!("{request}\n").as_bytes())
            .map_err(failed)?;
        let mut line = Vec::new();
        let read = BufReader::new(&stream)
            .take(MOST)
            .read_until(b'\n', &mut line);
        match read {
            Err(e) if line.is_empty() => Err(failed(e)),
            _ if line.is_empty() => Err("EOF".into()),
            _ => Ok(line),
        }
    }

    /// None: Live or the script does not say it in time.
    pub fn usage(&self, limit: Duration) -> Option<Usage> {
        Usage::read(&self.call("usage", "get", Value::Null, limit).ok()?)
    }

    /// Version and protocol of the script that runs.
    pub fn hello(&self) -> Result<(String, i64), String> {
        let data = self.call("", "hello", Value::Null, SHORT)?;
        let version = text(&data, "script_version").ok_or(OLD)?;
        Ok((version, number(&data, "protocol").ok_or(OLD)?))
    }

    /// Onto the track that is selected. `category`: of the preset browser, says where Live looks.
    pub fn load(&self, name: &str, category: &str) -> Result<(), String> {
        let mut args = json!({ "name": name });
        let scope = match category {
            "Instruments" => "instruments",
            "Audio Effects" => "audio_effects",
            "MIDI Effects" => "midi_effects",
            "Drums" => "drums",
            _ => "", // everywhere
        };
        if !scope.is_empty() {
            args["scope"] = scope.into();
        }
        self.call("browser", "load", args, LOAD).map(drop)
    }

    pub fn load_sample(&self, name: &str) -> Result<(), String> {
        self.call("browser", "load_sample", json!({ "name": name }), LOAD)
            .map(drop)
    }

    /// `preset` "": as the plugin starts.
    pub fn load_plugin(&self, plugin: &str, preset: &str) -> Result<(), String> {
        let mut args = json!({ "plugin": plugin });
        if !preset.is_empty() {
            args["preset"] = preset.into();
        }
        self.call("browser", "load_plugin", args, LOAD).map(drop)
    }

    pub fn plugins(&self) -> Result<Vec<Plugin>, String> {
        let data = self.call("browser", "list_plugins", Value::Null, LOAD)?;
        let read = |one: &Value| {
            Some(Plugin {
                vendor: text(one, "vendor")?,
                name: text(one, "name")?,
                presets: one["presets"].clone(),
            })
        };
        let all = match &data["plugins"] {
            Value::Null if data.is_object() => return Ok(Vec::new()),
            all => all
                .as_array()
                .map(|all| all.iter().map(read).collect::<Option<_>>()),
        };
        all.flatten().ok_or_else(|| OLD.into())
    }
}

/// "": not there.
fn text(from: &Value, key: &str) -> Option<String> {
    match from.as_object()?.get(key) {
        None | Some(Value::Null) => Some(String::new()),
        text => text?.as_str().map(Into::into),
    }
}

fn number(from: &Value, key: &str) -> Option<i64> {
    match from.as_object()?.get(key) {
        None | Some(Value::Null) => Some(0),
        n => n?.as_i64(),
    }
}

/// Its codes, for a user.
fn words(code: Option<&str>) -> String {
    match code.unwrap_or_default() {
        "not_found" => "no matching item in Live's browser",
        "not_loadable" => "that browser item cannot be loaded",
        "unknown_ns" | "unknown_cmd" => {
            "the Remote Script is too old (install PushHack, or update it)"
        }
        "no_port" => "a MIDI port name is needed",
        "no_such_root" => "Live's browser has no such root",
        "failed" => "Live refused (see Live's Log.txt)",
        code => code,
    }
    .into()
}

/// The two that a page sees often.
fn say(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::ConnectionRefused => "connect: connection refused".into(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "i/o timeout".into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests;
