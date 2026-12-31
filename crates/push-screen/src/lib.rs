//! The files shared with the screen hook inside Push3, from push-manager's side: `framebuf` (what
//! we draw), `mirror` (what the screen really shows), `midiflt` and `midipass` (which buttons Live
//! gets), `lights` (what Live's own lights are). And the screen over USB while Push3 is stopped. Same bytes as the Go code:
//! tests/recorded.rs replays what it stored.
//!
//! Only one program may draw: `Screen`. Another one that wants to see the picture takes `Watch`, which
//! cannot write.
//!
//! Push3 writes the same memory any time. No reference ever points into a mapping, only copies and
//! atomics go in and out, and no mapping leaves its lock.
//!
//! `ensure` connects, at most one try in 5 s. `recheck`, on a slow timer: Push Display was installed
//! anew, take the new file. Both can wait for the disk; all other calls never wait for them.
//!
//! A file that somebody makes shorter while we have it: its size is looked at before each use, then
//! it counts as not connected. Only a cut in the microseconds between look and use still ends the
//! program (SIGBUS). Nobody cuts these files: the hook and push-manager only make them longer.

mod filter;
mod lights;
mod link;
mod map;
mod mirror;
mod screen;
#[cfg(target_os = "linux")]
mod usb;
#[cfg(target_os = "linux")]
mod usbfs;

pub use filter::{Filter, Pass};
pub use lights::{Lights, Lit, Sends};
pub use mirror::Mirror;
pub use push_shm::{CAN_REGION, Region};
pub use screen::{NoHook, Screen, Watch};
#[cfg(target_os = "linux")]
pub use usb::{PUSH_2, PUSH_3, Usb, usb_device};

/// Folder of the shared files on the Push, for [`Filter::at`].
pub const DIR: &str = "/data/push-hack/hacks/push-display";
/// For [`Screen::at`] and [`Screen::watch`].
pub const FRAMEBUF: &str = "/data/push-hack/hacks/push-display/framebuf";
/// For [`Mirror::at`].
pub const MIRROR: &str = "/data/push-hack/hacks/push-display/mirror";

/// Who writes our lines for the log. Not set: standard error, without a time.
static LOG: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Once, before anything else of this crate.
pub fn log_to(write: fn(&str)) {
    let _ = LOG.set(write);
}

// not eprintln: it panics when nobody reads
fn log(text: std::fmt::Arguments) {
    use std::io::Write;
    match LOG.get() {
        Some(write) => write(&text.to_string()),
        None => _ = std::io::stderr().write_all(format!("{text}\n").as_bytes()),
    }
}

#[cfg(test)]
#[path = "../tests/files.rs"]
mod files;
#[cfg(test)]
#[path = "../tests/recorded.rs"]
mod recorded;
