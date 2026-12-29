//! Is Push Display there? Without it no picture shows, and nothing else would say why.

use crate::http;
use serde_json::Value;
use std::io::{self, Read};
use std::net::SocketAddr;
use std::thread;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(2);
const BACK: &str = "screen: Push Display is there again";

/// Asks Push Manager each `every`, and says when Push Display goes missing or comes back. Only then: no answer from Push
/// Manager is the news of `home`. Ends when `say` says false.
pub fn watch(manager: SocketAddr, every: Duration, mut say: impl FnMut(&str) -> bool) {
    let mut before = None;
    let mut said: Option<String> = None;
    loop {
        let now = trouble(manager).ok();
        // twice the same: once is nothing, Push's own app starts again
        if let Some(now) = &now
            && *now != said
            && (now.is_none() || before.as_ref() == Some(now))
        {
            if !say(now.as_deref().unwrap_or(BACK)) {
                return;
            }
            said.clone_from(now);
        }
        before = now;
        thread::sleep(every);
    }
}

/// Why no picture shows. None: one does. Error: no answer that says it.
fn trouble(manager: SocketAddr) -> io::Result<Option<String>> {
    let status = ask(manager, "/api/display/status")?;
    let connected = status["connected"]
        .as_bool()
        .ok_or(io::ErrorKind::InvalidData)?;
    if !connected {
        let text = "screen: Push Manager is there, but Push Display is not. No picture shows";
        return Ok(Some(text.into()));
    }
    if status["direct"] == true {
        return Ok(None); // Push Manager draws by itself, Push's own app is stopped
    }
    // connected is only the file, and that stays when a start leaves Push Display out
    let guard = ask(manager, "/api/safestart")?;
    let why = guard["reason"].as_str().unwrap_or_default();
    Ok((guard["screen"] == "off").then(|| {
        format!("screen: Push has started without Push Display (reason: {why}). No picture shows")
    }))
}

fn ask(manager: SocketAddr, path: &str) -> io::Result<Value> {
    let mut body = String::new();
    http::stream(manager, path, LIMIT)?
        .take(16 << 10)
        .read_to_string(&mut body)?;
    Ok(serde_json::from_str(&body)?)
}
