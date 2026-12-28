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
    /// `device_view`: we stand in for Push's device view, one of our Live devices is selected.
    Focus {
        device_view: bool,
    },
    Blur,
}

/// Holds the session, and makes a new one when Push Manager starts again. `quiet`: it sends a line each
/// second, so longer without one means it is gone. `pads_to_live`: it plays the pads. Ends when `on` says false.
pub fn run(
    addr: SocketAddr,
    app: &str,
    pass: &[u8],
    pads_to_live: bool,
    quiet: Duration,
    mut on: impl FnMut(Home) -> bool,
) {
    let pass: Vec<_> = pass.iter().map(u8::to_string).collect();
    let pads = if pads_to_live { "&pads=1" } else { "" };
    let path = format!(
        "/api/surface/session?app={app}&pass_cc={}{pads}",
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
