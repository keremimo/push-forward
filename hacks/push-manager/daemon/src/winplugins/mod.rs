//! Windows plugins: Wine and yabridge on the Push, and the installers of plugins.

mod deb;
mod host;
mod installer;
mod priority;
mod run;
#[cfg(test)]
mod tests;

pub use host::{DOWNLOAD, Host};
pub use priority::watch;
pub use run::{JOB, Wine, end_dead, run_beside};

use std::path::{Path, PathBuf};

pub trait Windows: Send + Sync {
    /// Version file is ours, link is ours, loader and Windows drive are there.
    fn ready(&self) -> bool;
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
    /// Runs `exe` silently. What it added: out/vst3/<Name>.vst3, out/files/<path under drive_c>.
    fn install(&self, exe: &Path, out: &Path, stop: &dyn Fn() -> bool) -> Result<(), String>;
    /// libyabridge-chainloader-vst3.so
    fn loader(&self) -> PathBuf;
}
