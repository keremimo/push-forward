//! Windows plugins: the switch, and how a Windows file becomes a bundle that Live on the Push loads.
//!
//!     windows.json                          the switch
//!     X.vst3/Contents/x86_64-win/X.vst3     the maker's plugin
//!     X.vst3/Contents/x86_64-linux/X.so     yabridge's loader, what Live loads
//!     X.vst3/Contents/push-hack-windows     ours by this file: in the store, and in uninstall.sh
//!
//! While they are off, their bundles lie in staged/. They go there and back only while Live is stopped,
//! see `Change::take_aside`. The switch is no field of state.json: an older release would not read that.

use super::bundles::{bundle_name, exists, is_bundle};
use super::disk::{self, Fault, base, enter, path_in, top};
use super::job::Work;
use super::state::{Plugin, READY, REMOVING, RESTART, STAGED, State};
use super::store::Store;
use crate::files::place::{Folder, Kind};
use crate::run::Stop;
use crate::winplugins::{Brought, Trouble, Windows};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard, PoisonError, TryLockError};

const SWITCH: &str = "windows.json";
/// In Contents/.
pub const MARK: &str = "push-hack-windows";
const WIN: &str = "x86_64-win";
const LINUX: &str = "x86_64-linux";

const STAYS: &str = "if it has written files, they stay on the Windows drive";
pub const TURN_ON: &str =
    "This is a Windows plugin. Turn on Windows plugins first, then add it again.";
pub const WINDOW_OPEN: &str = "Close the window of the Windows plugin first.";

/// As in the file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Switch {
    pub on: bool,
    /// Off, and all of it goes: the plugins at the next restart, then Wine.
    pub delete: bool,
}

/// For the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub on: bool,
    pub ready: bool,
    /// Not ready, only because another build of ours made it.
    pub old: bool,
    pub installed: bool,
    pub bytes: u64,
    /// Off, and one is still in the plugin folder: Live must restart.
    pub waits: bool,
    /// What a plugin stored in its window reaches Live at the next restart.
    pub settings: bool,
    /// Of installers that did not finish: name in Windows, bytes.
    pub left: Vec<(String, u64)>,
}

/// We made this bundle, around a Windows plugin.
pub fn is_wrapped(bundle: impl AsRef<Path>) -> bool {
    exists(bundle.as_ref().join("Contents").join(MARK))
}

/// Also one that the user made with yabridge.
pub fn is_windows(bundle: impl AsRef<Path>) -> bool {
    is_wrapped(&bundle) || exists(bundle.as_ref().join("Contents").join(WIN))
}

/// An installer that needs the user, see window/setup.rs.
pub trait Shows: Send + Sync {
    /// Until it has ended. Nothing else waits for it meanwhile.
    fn show(
        &self,
        wine: &dyn Windows,
        exe: &Path,
        out: &Path,
        stop: &Stop,
    ) -> Result<Brought, String>;
    /// Its file name. "": none waits.
    fn waits(&self) -> String;
}

impl Store {
    pub fn set_shows(&self, shows: Arc<dyn Shows>) {
        let _ = self.shows.set(shows);
    }

    /// Once, at the start. Without it no Windows plugin can come in.
    pub fn set_wine(&self, wine: Arc<dyn Windows>) {
        let _ = self.wine.set(wine);
    }

    pub fn wine(&self) -> Option<&Arc<dyn Windows>> {
        self.wine.get()
    }

    /// A window has it until it has ended.
    pub(super) fn use_wine(&self) -> MutexGuard<'_, ()> {
        self.wine_used
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// None: a window has it.
    fn free_wine(&self) -> Option<MutexGuard<'_, ()>> {
        match self.wine_used.try_lock() {
            Err(TryLockError::WouldBlock) => None,
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Ok(free) => Some(free),
        }
    }

    pub fn wine_is_free(&self) -> bool {
        self.free_wine().is_some()
    }

    /// Missing or damaged: off.
    pub fn switch(&self) -> Switch {
        let data = top(&self.paths.dir).and_then(|dir| disk::read(&dir, SWITCH.as_ref()));
        let data = data
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok());
        let data: Value = data.unwrap_or_default();
        let is = |key: &str| data[key] == Value::Bool(true);
        let on = is("windows_on");
        Switch {
            on,
            delete: !on && is("windows_delete"),
        }
    }

    fn save_switch(&self, new: Switch) -> Result<(), String> {
        let data = json!({ "windows_on": new.on, "windows_delete": new.delete }).to_string();
        let dir = top(&self.paths.dir)?;
        Ok(self.disk.write(&dir, SWITCH, data.as_bytes())?)
    }

    /// Works at the next restart of Live.
    pub fn set_switch(&self, new: Switch) -> Result<(), String> {
        let _mine = self.take();
        match self.switch() == new {
            true => Ok(()),
            false => self.save_switch(new),
        }
    }

    /// Windows plugins may go in: on, and Wine is whole.
    pub fn windows_go(&self) -> bool {
        self.switch().on && self.wine().is_some_and(|wine| wine.ready())
    }

    /// One of its bundles is a Windows one, in the plugin folder or in staged/.
    pub fn is_windows(&self, p: &Plugin) -> bool {
        let mut names = p.bundles.keys().map(|path| base(path));
        names.any(|name| {
            let mut at = [&self.vst3, &self.staged].into_iter();
            at.any(|folder| is_wrapped(path_in(folder, name)))
        })
    }

    /// The switches for sleep, for the Windows bundles of these paths: bundle, on.
    pub fn sleepers<'a>(&self, paths: impl IntoIterator<Item = &'a String>) -> Vec<(String, bool)> {
        let Some(wine) = self.wine().filter(|wine| wine.installed()) else {
            return Vec::new();
        };
        let names = paths.into_iter().map(|path| base(path));
        names
            .filter(|name| self.windows_bundle(name))
            .map(|name| (name.to_string(), wine.sleeps(name)))
            .collect()
    }

    fn windows_bundle(&self, name: &str) -> bool {
        let mut at = [&self.vst3, &self.staged].into_iter();
        at.any(|folder| is_windows(path_in(folder, name)))
    }

    /// Works when the plugin loads the next time.
    pub fn set_sleep(&self, bundle: &str, on: bool) -> Result<(), String> {
        let wine = self
            .wine()
            .filter(|_| is_bundle(bundle) && !bundle.contains('/') && self.windows_bundle(bundle));
        let wine = wine.ok_or_else(|| format!("{bundle} is not a Windows plugin"))?;
        wine.set_sleep(bundle, on)
    }

    /// One of its bundles is where Live finds it. The user can have another plugin with this name there.
    pub(super) fn in_place(&self, p: &Plugin) -> bool {
        let mut names = p.bundles.keys().map(|path| base(path));
        names.any(|name| is_wrapped(path_in(&self.vst3, name)))
    }

    /// A restart of Live would change something.
    pub fn needs_restart(&self, state: &State) -> bool {
        let (on, go) = (self.switch().on, self.windows_go());
        let any = state.plugins.iter().any(|p| match self.is_windows(p) {
            true if !on => p.phase == REMOVING || self.in_place(p),
            true if !go && p.phase == STAGED => false,
            _ => p.phase != READY,
        });
        any || self.settings_wait()
    }

    /// Live must look for plugins: one of ours is there, or comes.
    pub fn needs_scan(&self, state: &State) -> bool {
        let (on, go) = (self.switch().on, self.windows_go());
        let mut all = state.plugins.iter();
        all.any(|p| {
            let comes = [RESTART, READY, STAGED].contains(&p.phase.as_str());
            comes && (!self.is_windows(p) || on && (go || p.phase != STAGED))
        })
    }

    pub fn windows_shown(&self, state: &State) -> Shown {
        let on = self.switch().on;
        let mut all = state.plugins.iter();
        let waits = !on && all.any(|p| self.is_windows(p) && self.in_place(p));
        let wine = self.wine();
        Shown {
            on,
            ready: wine.is_some_and(|wine| wine.ready()),
            old: wine.is_some_and(|wine| wine.old()),
            installed: wine.is_some_and(|wine| wine.installed()),
            bytes: wine.map_or(0, |wine| wine.bytes()),
            waits,
            settings: self.settings_wait(),
            left: wine.map(|wine| wine.left()).unwrap_or_default(),
        }
    }

    /// Windows bundles where Live finds them, also those that we do not manage any more.
    fn windows_there(&self) -> Vec<String> {
        let mut all = self.bundles_on_disk();
        all.retain(|path| is_wrapped(path));
        all
    }

    /// Nothing waits for a restart: `tidy` can delete Wine now.
    pub fn can_delete_wine(&self) -> bool {
        self.windows_there().is_empty()
    }

    /// If the user wants all of it gone. Not while a Windows plugin is where Live finds it: it would
    /// hold files of Wine. After a trouble the next restart tries again. Who calls it has the store.
    pub(super) fn wine_goes(
        &self,
        state: &mut State,
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        if !self.switch().delete {
            return Ok(());
        }
        if let Some(path) = self.windows_there().first() {
            notes.push(format!(
                "Wine is still on Push, because {} is still in the plugin folder.",
                base(path)
            ));
            return Ok(());
        }
        let Some(_free) = self.free_wine() else {
            notes.push(format!(
                "Wine is still on Push. {WINDOW_OPEN} Then delete it again."
            ));
            return Ok(());
        };
        self.drop_windows(state, notes)?;
        if let Some(wine) = self.wine() {
            let gone = wine.delete();
            gone.map_err(|e| format!("Wine could not be deleted: {e}"))?;
        }
        self.forget_wine()?;
        self.save_switch(Switch::default())
    }
}

impl Work<'_> {
    /// Wine, if Windows plugins are on and whole.
    pub fn wine(&self) -> Option<Arc<dyn Windows>> {
        let wine = self.store.wine().filter(|_| self.store.windows_go());
        wine.cloned()
    }

    /// Runs an installer. Gives a folder with vst3/ and files/. If no plugin came, the user can delete
    /// what else it made.
    pub fn run_installer(
        &mut self,
        wine: &dyn Windows,
        exe: &Path,
    ) -> Result<(PathBuf, Brought), String> {
        let since = wine.now();
        let done = self.run_to_end(wine, exe);
        let came = done.as_ref().is_ok_and(|(out, _)| {
            let names = top(&out.join("vst3")).map(|folder| folder.names());
            matches!(names, Ok(Ok(names)) if !names.is_empty())
        });
        let noted = match (came, since) {
            (true, _) => wine.keep(),
            (false, Some(since)) => wine.leaves(since),
            (false, None) => Ok(()),
        };
        if let Err(e) = noted {
            crate::log::line(&format!("plugins: leftovers of an installer: {e}"));
        }
        done
    }

    fn run_to_end(&mut self, wine: &dyn Windows, exe: &Path) -> Result<(PathBuf, Brought), String> {
        let file = exe.file_name().unwrap_or_default().to_string_lossy();
        self.job.step(&format!("Running {file}"))?;
        self.store.room()?;
        let out = self.new_out()?;
        let stays = |e: String| match e == crate::winplugins::KIND {
            true => e, // it did not run
            false => format!("{} ({STAYS})", e.trim_end_matches('.')),
        };
        let stopped = || {
            self.job
                .stopped()
                .map_err(|e| format!("{e} {file}: {STAYS}"))
        };
        let done = wine.install(exe, &out, &|| self.job.stop.stopped());
        stopped()?;
        let (why, others) = match done {
            Ok(brought) => return Ok((out, brought)),
            Err(Trouble::Failed(e)) => return Err(stays(e)),
            Err(Trouble::Asks(why, others)) => (why, others),
        };
        let Some(shows) = self.store.shows.get() else {
            return Err(why);
        };
        crate::log::line(&format!("plugins: {file} needs the user: {why}"));
        self.job.step(&format!("{file} needs you"))?;
        let out = self.new_out()?;
        let done = shows.show(wine, exe, &out, &self.job.stop);
        stopped()?;
        self.job.step(&format!("Looking for what {file} brought"))?;
        let mut brought = done.map_err(stays)?;
        if brought.others.is_empty() {
            brought.others = others;
        }
        Ok((out, brought))
    }

    /// A new folder for what an installer brings.
    fn new_out(&self) -> Result<PathBuf, String> {
        let out = self.job.path(&self.job.dir, "setup");
        let home = self.store.in_tmp(&self.job.dir)?;
        let name = out.file_name().unwrap_or_default();
        self.store.disk.make_new(&home, name)?;
        Ok(out)
    }

    /// <Name>.vst3 of a maker, a file or a folder, as a bundle for the Push. In the folder of the job.
    pub fn wrap(&mut self, wine: &dyn Windows, path: &Path) -> Result<PathBuf, String> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(format!("{} is not a plugin", path.display()));
        };
        let Some(shown) = name.to_str() else {
            return Err(format!("{} is not a name in UTF-8", name.display()));
        };
        let from = self.store.in_tmp(parent)?;
        let disk = &self.store.disk;
        let made = self.job.path(&self.job.dir, "wrapped");
        let home = self.store.in_tmp(&self.job.dir)?;
        let on = disk.make_new(&home, made.file_name().unwrap_or_default())?;
        let names = from.names().map_err(|e| disk::fault(name, e))?;
        let kind = names.into_iter().find(|(n, _)| n == name).map(|(_, k)| k);
        // Live and yabridge look for <Name>.so and <Name>.vst3
        let inside = format!("{}.vst3", bundle_name(shown));
        let contents = if kind == Some(Kind::Folder) {
            let mut copies = disk.copies(&self.job, &on);
            copies.tree(&from, name)?;
            copies.settle()?;
            let contents = enter(&enter(&on, shown)?, "Contents")?;
            self.windows_file(&contents, &inside)?;
            contents
        } else {
            let contents = disk.make(&disk.make(&on, shown)?, "Contents")?;
            let win = disk.make(&contents, WIN)?;
            let mut copies = disk.copies(&self.job, &win);
            copies.file(&from, name)?;
            copies.settle()?;
            if shown != inside {
                disk.rename(&win, shown, &win, &inside)?;
            }
            contents
        };
        let loader = fs::read(wine.loader()).map_err(|e| format!("yabridge is damaged: {e}"))?;
        let linux = disk.make(&contents, LINUX)?;
        let so = format!("{}.so", bundle_name(shown));
        disk.write_as(&linux, &so, &loader, 0o755)?;
        disk.write(&contents, MARK, b"")?;
        Ok(made.join(shown))
    }

    /// Windows does not know big and small letters. Opens the folder, with this name from now on.
    fn as_named(&self, at: &Folder, want: &str) -> Result<Folder, String> {
        let names = at.names().map_err(|e| disk::fault(want.as_ref(), e))?;
        let mut like = names.iter().map(|(name, _)| name);
        let like = like.find(|name| name.eq_ignore_ascii_case(want));
        let like = like.ok_or_else(|| Fault::Gone(format!("{want}: no such file")))?;
        if like != want {
            self.store.disk.rename(at, like, at, want)?;
        }
        Ok(enter(at, want)?)
    }

    /// The plugin in a maker's bundle gets the name of the bundle.
    fn windows_file(&self, contents: &Folder, want: &str) -> Result<(), String> {
        let win = self.as_named(contents, WIN)?;
        let names = win.names().map_err(|e| disk::fault(WIN.as_ref(), e))?;
        let files = names.into_iter().filter(|(_, kind)| *kind == Kind::File);
        let files = files.filter_map(|(name, _)| name.into_string().ok());
        let mut files: Vec<_> = files
            .filter(|name| super::bundles::is_bundle(name))
            .collect();
        files.sort();
        let same = files.iter().find(|name| name.eq_ignore_ascii_case(want));
        let Some(name) = same.or(files.first()) else {
            return Err("no plugin inside".into());
        };
        if name != want {
            self.store.disk.rename(&win, name, &win, want)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests;
