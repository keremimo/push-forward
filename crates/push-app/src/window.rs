//! A plugin's own window, for the add-on that shows it. Such an add-on has `"plugin_view": true` under `surface` in its
//! `hack.json`. When the player presses Device View on a plugin whose device view Push shows already, the screen is
//! ours ([`crate::Out::plugin_view`] says so), and Push Manager opens the window of that plugin for us: the one of the
//! plugin that plays in Live, on Live's own screen, which nobody sees. We get a part of it as a picture
//! ([`push_draw::strip`]), and say in lines what the mouse does there.
//!
//! Which plugin it is, only Push Manager says: the one that is selected in Live. The screen stays ours while that
//! plugin is selected. When it goes, Push Manager says for us that nobody looks at the window any more.
//!
//! Every call here waits for Push Manager: never call one from [`crate::App::on`]. Give them a thread of their own, and
//! [`crate::Wake`] the loop when an answer is there.

use crate::http::Poster;
use push_draw::strip;
use serde_json::{Value, json};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::OpenOptionsExt;
use std::time::Duration;

/// To open a window can take its time: another window goes first, and a Windows plugin starts slowly.
const OPEN: Duration = Duration::from_secs(60);
const LIMIT: Duration = Duration::from_secs(12);

/// The line to Push Manager's part for windows.
pub struct Host(Poster);

/// What [`Host::open`] gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opened {
    Window {
        /// Its name, for [`Host::tell`] and [`Host::rest`].
        window: String,
        /// The plugin's bundle, for example "Vital.vst3": a name to keep things by.
        bundle: String,
        /// A menu of the plugin was open already.
        over: bool,
    },
    /// There is no window. Why, as lines for the screen (ASCII).
    No(String),
    /// The screen is not ours for a plugin's window, or not any more.
    NotOurs,
}

/// How the window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Its program starts: no window yet.
    Starts,
    Open,
    /// It has ended, or it is not ours any more. To open it again says why.
    Ended,
}

/// What [`Host::tell`] gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub phase: Phase,
    /// It was put to rest, because nobody asked for a while. [`Host::open`] wakes it.
    pub rests: bool,
    /// Width and height of the whole window.
    pub size: (u32, u32),
    /// Something lies over the window: a menu or a question of the plugin.
    pub over: bool,
    /// Once: a question of the plugin came up there, away from its window. Look at it.
    pub look: Option<(i32, i32)>,
    /// Why the window ended, as lines for the screen. Empty: no reason was given.
    pub error: String,
    /// Where the picture is, while the window is open.
    pub picture: Option<Picture>,
}

/// The picture of the window: a file without a name, in Push Manager's process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub path: String,
    pub device: u64,
    pub inode: u64,
}

impl Picture {
    /// Opens the file, to read it with [`push_draw::strip::head`] and [`push_draw::strip::read`]. None: it is not that
    /// file any more (the window has ended, and its place is another file's now), or we may not read it. Open it again
    /// only when [`Host::tell`] gives another `Picture`: for the same window it stays the same file.
    pub fn open(&self) -> Option<File> {
        let ours = |is: &Metadata| {
            let whole = is.is_file() && is.len() == strip::SIZE;
            whole && is.dev() == self.device && is.ino() == self.inode
        };
        // before, so that we never open what is no file. And after: only that says what we have
        if !ours(&fs::metadata(&self.path).ok()?) {
            return None;
        }
        let mut how = OpenOptions::new();
        how.read(true);
        // O_NONBLOCK: if a pipe took the file's place in that moment, to open it does not wait for its other end
        #[cfg(target_os = "linux")]
        how.custom_flags(0o4000);
        let file = how.open(&self.path).ok()?;
        ours(&file.metadata().ok()?).then_some(file)
    }
}

impl Host {
    /// `app`: the add-on's id, as in `hack.json`.
    pub fn new(app: &'static str) -> Host {
        Host::at(crate::run::manager(), app)
    }

    /// For tests: Push Manager at another address.
    pub fn at(manager: SocketAddr, app: &'static str) -> Host {
        Host(Poster::new(manager, app))
    }

    /// The window of the plugin that is selected in Live. The same one again, at rest: it wakes. Waits until the
    /// window is asked for, which can take half a minute; its picture comes later, see [`Host::tell`].
    pub fn open(&mut self) -> io::Result<Opened> {
        let (status, said) = self.ask("/api/window/open", &json!({}), OPEN)?;
        if status == 409 {
            return Ok(Opened::NotOurs);
        }
        let text = |key: &str| said[key].as_str().unwrap_or_default().to_owned();
        let (window, error) = (text("window"), text("error"));
        Ok(match (status, window.is_empty()) {
            (200, false) => Opened::Window {
                window,
                bundle: text("bundle"),
                over: said["over"] == true,
            },
            (200, true) if !error.is_empty() => Opened::No(error),
            _ => return Err(bad(status)),
        })
    }

    /// Gives the window's program its lines (`at`, `down`, `up`, `wheel`, `strip`: see Push Manager's README), and
    /// says how the window is. Call it with no lines too, about each second: a window that nobody asked about for 10
    /// seconds is put to rest. None: the screen is not ours for a plugin's window any more.
    pub fn tell(&mut self, window: &str, lines: &str) -> io::Result<Option<Said>> {
        let asked = json!({ "window": window, "lines": lines });
        let (status, said) = self.ask("/api/window/tell", &asked, LIMIT)?;
        match status {
            200 => Ok(Some(read(&said))),
            409 => Ok(None),
            _ => Err(bad(status)),
        }
    }

    /// Nobody looks at the window any more: it can let go of the mouse and of a menu, and goes by itself later. Push
    /// Manager says this for us when the screen goes, so this is only for an add-on that keeps the screen.
    pub fn rest(&mut self, window: &str) -> io::Result<()> {
        let (status, _) = self.ask("/api/window/rest", &json!({ "window": window }), LIMIT)?;
        if status == 200 {
            Ok(())
        } else {
            Err(bad(status))
        }
    }

    fn ask(&mut self, path: &str, asked: &Value, limit: Duration) -> io::Result<(u16, Value)> {
        let (status, said) = self.0.ask(path, asked.to_string().as_bytes(), limit)?;
        // an error comes as text
        Ok((status, serde_json::from_slice(&said).unwrap_or_default()))
    }
}

fn bad(status: u16) -> io::Error {
    io::Error::other(format!("status {status}"))
}

fn read(said: &Value) -> Said {
    let number = |v: &Value| v.as_i64().unwrap_or(0).clamp(0, i32::MAX.into());
    let side = |key: &str| number(&said[key]) as u32;
    let look = &said["look"];
    let picture = &said["picture"];
    let file = |key: &str| picture[key].as_u64();
    Said {
        phase: match said["phase"].as_str() {
            Some("starts") => Phase::Starts,
            Some("open") => Phase::Open,
            _ => Phase::Ended,
        },
        rests: said["rests"] == true,
        size: (side("width"), side("height")),
        over: said["over"] == true,
        look: look
            .is_array()
            .then(|| (number(&look[0]) as i32, number(&look[1]) as i32)),
        error: said["error"].as_str().unwrap_or_default().to_owned(),
        picture: match (picture["path"].as_str(), file("device"), file("inode")) {
            (Some(path), Some(device), Some(inode)) => Some(Picture {
                path: path.to_owned(),
                device,
                inode,
            }),
            _ => None,
        },
    }
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
