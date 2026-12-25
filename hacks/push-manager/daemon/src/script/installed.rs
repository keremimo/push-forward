//! The files of the script in the User Library, and the old scripts of single hacks that it replaces.
//! Those go only when the user says so: a hack that has no update yet may need one.

use super::Script;
use crate::web::Refused;
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::fs;

/// Only these can be removed. A name never becomes a path unchecked.
const OLD: [&str; 2] = ["PushHackArrangement", "PushHackBrowser"];

/// For the System page.
pub fn state(script: &Script) -> Value {
    let folder = script.root.join("PushHack");
    let is_there = folder.join("__init__.py").exists();
    let text = fs::read(folder.join("protocol.py")).unwrap_or_default();
    let version = match is_there {
        true => version(&String::from_utf8_lossy(&text)),
        false => String::new(),
    };
    let hello = script.hello();
    let running = hello.is_ok();
    let (runs, protocol) = hello.unwrap_or_default();
    let is_dir = |name: &&str| {
        let old = fs::symlink_metadata(script.root.join(name));
        old.is_ok_and(|m| m.is_dir())
    };
    json!({
        "installed": is_there,
        "installed_version": version,
        "running": running,
        "running_version": runs,
        "protocol": protocol,
        // the files are not those that Live has loaded
        "needs_restart": !version.is_empty() && version != runs,
        "old_scripts": OLD.into_iter().filter(is_dir).collect::<Value>(),
    })
}

/// SCRIPT_VERSION = "1.2.3"
fn version(text: &str) -> String {
    let found = text.lines().find_map(|line| {
        let (version, _) = line.strip_prefix("SCRIPT_VERSION = \"")?.split_once('"')?;
        Some(version).filter(|v| !v.is_empty())
    });
    found.unwrap_or_default().into()
}

pub fn remove_old(script: &Script, name: &str) -> Result<(), Refused> {
    let no = |status, text: &str| Err(Refused::new(status, text));
    if !OLD.contains(&name) {
        return no(StatusCode::BAD_REQUEST, "not an old Push Hack script");
    }
    if !script.root.join("PushHack/__init__.py").exists() {
        return no(StatusCode::CONFLICT, "PushHack is not installed");
    }
    let old = script.root.join(name);
    if !fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir()) {
        return no(StatusCode::NOT_FOUND, "not installed"); // a link too: we do not follow it
    }
    fs::remove_dir_all(old)
        .map_err(|e| Refused::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}
