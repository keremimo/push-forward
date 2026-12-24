//! Windows plugins: Wine and yabridge on the Push, and the installers of plugins.

mod deb;
mod host;
mod installer;
mod priority;
mod run;
#[cfg(test)]
mod tests;

#[allow(unused_imports)] // the switch needs them
pub use host::{DOWNLOAD, Host};
#[allow(unused_imports)]
pub use priority::watch;

use std::path::{Path, PathBuf};

pub trait Windows: Send + Sync {
    /// Version file is ours, link is ours, loader is there.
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
    /// Runtime, prefix, and the link if it is ours.
    fn delete(&self) -> Result<(), String>;
    /// Runs `exe` silently. What it added: out/vst3/<Name>.vst3, out/files/<path under drive_c>.
    fn install(&self, exe: &Path, out: &Path, stop: &dyn Fn() -> bool) -> Result<(), String>;
    /// libyabridge-chainloader-vst3.so
    fn loader(&self) -> PathBuf;
}
