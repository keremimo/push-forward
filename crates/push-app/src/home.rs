//! Our session with Push Hack Home: when the screen and the buttons are ours.

use crate::http;
use serde_json::Value;
use std::io::BufRead;
use std::net::SocketAddr;
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    /// A new session: it knows nothing of our card yet.
    Ready,
    /// `device_view`: we stand in for Push's device view. One of our Live devices is selected, or with
    /// `plugin_view` a plugin whose own window we show. `region`: our part of the pads is only ours.
    Focus {
        device_view: bool,
        plugin_view: bool,
        region: bool,
    },
    Blur,
}

/// Holds the session, and makes a new one when Push Manager starts again. `quiet`: it sends a line each
/// second, so longer without one means it is gone. `pads_to_live`: it plays the pads. `region`: but for these,
/// column, row, width and height from the bottom left. Ends when `on` says false.
pub fn run(
    addr: SocketAddr,
    app: &str,
    pass: &[u8],
    pads_to_live: bool,
    region: Option<[u8; 4]>,
    quiet: Duration,
    mut on: impl FnMut(Home) -> bool,
) {
    let pass: Vec<_> = pass.iter().map(u8::to_string).collect();
    let pads = if pads_to_live { "&pads=1" } else { "" };
    // a part of the pads only while Live plays them: else all are ours
    let region = region
        .filter(|_| pads_to_live)
        .map(|r| r.map(|n| n.to_string()));
    let region = region.map_or(String::new(), |r| format!("&region={}", r.join(",")));
    let path = format!(
        "/api/surface/session?app={app}&pass_cc={}{pads}{region}",
        pass.join(",")
    );
    let first = Duration::from_millis(500);
    let mut wait = first;
    let mut said = String::new();
    loop {
        let session = http::stream(addr, &path, quiet);
        // once for each change, not for each try
        let now = session
            .as_ref()
            .map_or_else(|e| format!("no session: {e}"), |_| "connected".into());
        if now != said {
            eprintln!("home: {now}");
            said = now;
        }
        if let Ok(mut r) = session {
            wait = first;
            let (mut line, mut name, mut data) = (String::new(), String::new(), Value::Null);
            let mut ours = false;
            while let Ok(1..) = r.read_line(&mut line) {
                let text = line.trim_end();
                if let Some(n) = text.strip_prefix("event: ") {
                    name = n.to_owned();
                } else if let Some(d) = text.strip_prefix("data: ") {
                    data = serde_json::from_str(d).unwrap_or_default();
                } else if text.is_empty() {
                    let data = std::mem::take(&mut data);
                    let go = match std::mem::take(&mut name).as_str() {
                        "ready" => on(Home::Ready),
                        "focus" => {
                            ours = true;
                            on(Home::Focus {
                                device_view: data["device_view"] == true,
                                plugin_view: data["plugin_view"] == true,
                                region: data["region"] == true,
                            })
                        }
                        "blur" if std::mem::take(&mut ours) => on(Home::Blur),
                        _ => true,
                    };
                    if !go {
                        return;
                    }
                }
                line.clear();
            }
            if ours && !on(Home::Blur) {
                return;
            }
        }
        thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_secs(5));
    }
}
