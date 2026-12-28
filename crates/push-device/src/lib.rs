//! Instruments and effects of an add-on as devices in Live: in Push's browser, in the device view, in the Set, with
//! automation. The sound is made in the add-on's own process, one block at a time. If the add-on crashes, Live plays on,
//! and the device is silent.
//!
//! See the README, and `examples/devices.rs` for three whole devices.

mod block;
mod class;
mod files;
mod server;
mod sys;
#[cfg(test)]
mod tests;

pub use block::{Audio, Block, Changed, MAX_EVENTS, MAX_FRAMES, MAX_PARAMS, Midi, MidiOut, Time};
pub use class::{Class, Kind, Param, Range};
pub use server::{Provider, Server, Sound, State};

use std::io;
use std::path::PathBuf;

/// Who the add-on is, and where things are. [`Config::new`] has the places of a Push.
#[derive(Clone, Debug)]
pub struct Config {
    /// As in `hack.json`.
    pub id: String,
    /// Name of the plugin, `live_devices` in `hack.json`. Never change it.
    pub plugin: String,
    /// Shown in Live, and the folder in Push's browser.
    pub vendor: String,
    /// The plugin asks for devices there. At most 107 bytes.
    pub socket: PathBuf,
    /// Where Live looks for plugins.
    pub plugins: PathBuf,
    /// Presets of the User Library.
    pub racks: PathBuf,
    /// For shared memory.
    pub memory: PathBuf,
    /// Of the threads that make sound. Live's own have 70.
    pub priority: i32,
}

impl Config {
    pub fn new(id: &str, plugin: &str, vendor: &str) -> Self {
        Self {
            id: id.into(),
            plugin: plugin.into(),
            vendor: vendor.into(),
            socket: format!("/data/push-hack/data/{id}/devices.sock").into(),
            plugins: "/data/.vst3".into(),
            racks: "/data/Music/Ableton/User Library/Presets".into(),
            memory: "/dev/shm".into(),
            priority: 70,
        }
    }
}

/// Installs the plugin for `classes`, and serves the devices until the answer is dropped. Live looks for new plugins, and
/// for changes in `classes`, only when it starts.
pub fn start(c: &Config, classes: Vec<Class>, provider: impl Provider) -> io::Result<Server> {
    let no = |text: String| io::Error::new(io::ErrorKind::InvalidInput, text);
    for class in &classes {
        class.check().map_err(no)?;
    }
    let plugin = files::Plugin {
        folder: &c.plugins,
        name: &c.plugin,
        vendor: &c.vendor,
        socket: &c.socket,
        racks: &c.racks,
    };
    plugin.check()?;
    // On a full disk the devices of the open Set shall still play
    if let Err(e) = plugin.install(&classes) {
        eprintln!("devices: not installed: {e}");
    }
    server::serve(&c.id, &c.socket, &c.memory, c.priority, classes, provider)
}
