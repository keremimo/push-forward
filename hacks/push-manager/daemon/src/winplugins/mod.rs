//! Windows plugins: Wine and yabridge on the Push, and the installers of plugins.

pub(crate) mod deb;
mod host;
mod installer;
mod leftovers;
mod priority;
mod run;
mod vulkan;
#[cfg(test)]
mod tests;

pub use crate::files::place::Moment;
pub use host::{DOWNLOAD, Host};
pub use installer::{DESKTOP_SIZE, FULL, KIND, is_full};
pub use priority::watch;
pub use run::{DOOR, JOB, Own, Wine, end_dead, memory, new_job, run_beside};

use std::path::{Path, PathBuf};
use std::time::Duration;

/// An installer has run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Brought {
    /// If it brought no VST3 plugin: other plugins, "the VST2 plugin Foo".
    pub others: Vec<String>,
}

/// Why it did not run silently.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// It can work when the user sees it.
    /// Why, and what it brought all the same: a second run may not bring it again.
    Asks(String, Vec<String>),
    Failed(String),
}

impl From<String> for Trouble {
    fn from(text: String) -> Trouble {
        Trouble::Failed(text)
    }
}

/// Of the user, for an installer that they see.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    Go,
    /// End it, and take what it brought.
    Done,
    Cancel,
}

pub trait Windows: Send + Sync {
    /// Version file is ours, link is ours, loader and Windows drive are there.
    fn ready(&self) -> bool;
    /// All is there, but another build of ours made it. `turn_on` makes it new.
    fn old(&self) -> bool;
    /// runtime/ or prefix/ exists.
    fn installed(&self) -> bool;
    /// Space that both use, as counted at the end of `turn_on`.
    fn bytes(&self) -> u64;
    /// Also repairs. `report`: step, done, total. 0: not known.
    fn turn_on(
        &self,
        stop: &dyn Fn() -> bool,
        report: &dyn Fn(&str, u64, u64),
    ) -> Result<(), String>;
    /// Runtime, prefix, and the link if it is ours. Not while a program uses them.
    fn delete(&self) -> Result<(), String>;
    /// Once, at the start: what a cut `turn_on` left. Slow, on a thread of its own.
    fn clean_up(&self);
    /// Runs `exe`, or a .msi, silently. What it added: out/vst3/<Name>.vst3, out/files/<path under drive_c>.
    fn install(&self, exe: &Path, out: &Path, stop: &dyn Fn() -> bool) -> Result<Brought, Trouble>;
    /// The same, and the user clicks through it on this screen. Until it ends, or `wish` says so.
    fn show(
        &self,
        exe: &Path,
        out: &Path,
        on: &Own,
        wish: &(dyn Fn() -> Wish + Sync),
    ) -> Result<Brought, String>;
    /// The time of the disk, for `leaves`. None: it cannot tell what is new.
    fn now(&self) -> Option<Moment>;
    /// An installer that started then did not finish, or brought no plugin: remembers what is new.
    fn leaves(&self, since: Moment) -> Result<(), String>;
    /// What such installers left: name in Windows, bytes. Fast.
    fn left(&self) -> Vec<(String, u64)>;
    /// Forgets the list, the files stay.
    fn keep(&self) -> Result<(), String>;
    /// Deletes all in the list. Slow.
    fn sweep(&self, stop: &dyn Fn() -> bool) -> Result<(), String>;
    /// Puts this .reg file into the registry of the Windows drive. Live is stopped.
    fn import(&self, data: &[u8], limit: Duration) -> Result<(), String>;
    /// The bridge lets this bundle (X.vst3) sleep while it is silent. The user can say no.
    fn sleeps(&self, bundle: &str) -> bool;
    /// Counts when the plugin loads the next time.
    fn set_sleep(&self, bundle: &str, on: bool) -> Result<(), String>;
    /// libyabridge-chainloader-vst3.so
    fn loader(&self) -> PathBuf;
}
