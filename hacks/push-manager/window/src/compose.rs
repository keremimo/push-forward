//! A compositor for our screen: xcompmgr of X.Org, fetched by Push Manager (screen.rs in the daemon).
//! Our screen has no window manager, so nothing blends there: the see-through parts of a window are
//! black, and a toolkit that asks for a compositor finds none.
//!
//! For a second copy of a plugin and for an installer. Not on Live's screen, for the plugin that plays
//! there: its window manager (xfwm4) blends by itself.
//!
//! It ends with us: the kernel kills it when we die. Nothing here is needed for a window. Each error
//! means: no compositor, as before.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// The folder with xcompmgr. Push Manager sets it when it has one.
const FOLDER: &str = "PUSH_HACK_COMPOSITOR";

/// Kept until the window ends.
pub struct Compositor(Child);

impl Compositor {
    /// On the screen in DISPLAY. Gives None when there is no compositor to start.
    pub fn start() -> Option<Compositor> {
        let folder = PathBuf::from(std::env::var_os(FOLDER)?);
        let us = std::env::current_exe().ok()?;
        let mut command = Command::new(us);
        // through --run: our limits, and it dies with us (be_small in window.rs)
        command.arg("--run").arg(folder.join("xcompmgr"));
        // Push Manager shows our last line to the user, and this one talks about each window that closes
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.spawn().ok().map(Compositor)
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
