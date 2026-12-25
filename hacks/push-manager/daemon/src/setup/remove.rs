//! Uninstall. The screen goes first, with the one restart of Live: Cancel there, and all stays as it is.
//! Then the user's plugins come back, the services go, and our folder is last. As scripts/uninstall.sh.

use super::Work;
use super::install::gone;
use super::place::service_name;
use crate::brand::NAME;
use crate::log;
use crate::safestart::Hook;
use crate::update::swap;
use std::fs;
use std::path::Path;

const LINKS_OUT: &str = include_str!("../../../../../lib/links-out.sh");
const ORIGINALS_OUT: &str = include_str!("../../../../../lib/originals-out.sh");
const AGAIN: &str = "Turn your Push off and on with its power button, then uninstall again.";

impl Work {
    pub fn uninstall(&mut self, purge: bool) -> Result<(), String> {
        self.step("check");
        if self.push.is_busy() {
            return Err("Push Manager is working on plugins. Try again when it is done.".into());
        }
        self.step("screen");
        self.screen_out()?;
        self.step("plugins");
        self.plugins_back(purge)?;
        self.step("services");
        for id in self.services() {
            self.stop(&id);
            self.links(&id, false)?;
            remove(&self.place.init(&id))?;
            remove(&self.place.hack(&id))?;
        }
        self.copies_of_push3_out();
        self.wifi_as_before();
        remove(&self.place.script())?;
        self.step("files");
        let base = self.place.base();
        if purge {
            self.originals_out()?;
            remove(&base)?;
        } else {
            leave_only_data(&base.join("hacks"));
        }
        match self.push.hook() {
            Hook::Yes | Hook::Unknown => Err(format!(
                "{NAME} is removed, but its screen may still run in the Push app. Do not start an AbletonOS update now. Turn your Push off and on with its power button first."
            )),
            _ => Ok(()),
        }
    }

    /// Our lines out of push3, and the Push app without us.
    fn screen_out(&mut self) -> Result<(), String> {
        let stays = |why: &str| format!("{why} Nothing was removed.");
        let runs = self.push.hook();
        self.display("unpatch").map_err(|why| {
            log::line(&why);
            stays("/etc/init.d/push3 could not be changed.")
        })?;
        if matches!(runs, Hook::No | Hook::Gone) {
            return Ok(());
        }
        if !self.push.can_restart() {
            // Nobody can ask about changes then. The app has told the user to save
            self.display("patch").map_err(|why| stays(&why))?;
            return self.display("stop").map_err(|why| {
                log::line(&why);
                gone()
            });
        }
        let Err(why) = self.restart() else {
            return Ok(());
        };
        log::line(&format!("restart: {why}"));
        if self.push.hook() == Hook::Gone {
            return Err(gone());
        }
        self.display("patch").map_err(|why| stays(&why))?;
        Err(stays(match why.contains("never saved") {
            true => {
                "Live was not restarted: the open Set was never saved. Press the Save button on your Push, then try again."
            }
            false => {
                "Live was not restarted: Cancel was pressed on your Push, or nobody answered there."
            }
        }))
    }

    /// Those that a bundle of ours stands in front of. `purge`: our Windows plugins go.
    fn plugins_back(&mut self, purge: bool) -> Result<(), String> {
        let data = self.place.data();
        let data = data.to_string_lossy().into_owned();
        let with = [("DATA", &*data), ("PURGE", if purge { "1" } else { "" })];
        let said = self.push.sh(LINKS_OUT, &with).map_err(|(how, said)| {
            log::line(&format!("plugins: {how}: {said}"));
            format!("Not all of your plugins could be put back. {AGAIN}")
        })?;
        for line in said.lines() {
            if let Some(name) = line.strip_prefix("kept ") {
                self.note(format!("{name}: this Windows plugin was changed, so it stays. It does not work without {NAME}."));
            } else if let Some(name) = line.strip_prefix("linked ") {
                self.note(format!("{name}: you put another version in its place. It stays. The older one is in /data/.vst3-linked."));
            }
        }
        if !purge {
            return Ok(());
        }
        // Push Manager keeps the user's own plugins that it replaced. Last copy
        self.stop("push-manager");
        let from = self.place.base().join("plugins/replaced");
        if !fs::read_dir(&from).is_ok_and(|mut all| all.next().is_some()) {
            return Ok(());
        }
        let name = |n: u32| match n {
            1 => "push-hack-replaced-plugins".to_owned(),
            n => format!("push-hack-replaced-plugins-{n}"),
        };
        let free = |name: &String| fs::symlink_metadata(self.place.data().join(name)).is_err();
        let name = (1..).map(name).find(free).unwrap_or_default();
        fs::rename(&from, self.place.data().join(&name))
            .map_err(|e| format!("Your own plugins could not be moved: {e}. {AGAIN}"))?;
        self.note(format!(
            "Your own plugins that Push Manager replaced are now in /data/{name}."
        ));
        Ok(())
    }

    /// Ours, and those of hacks from the Catalog.
    fn services(&self) -> Vec<String> {
        let all = fs::read_dir(self.place.0.join("etc/init.d"))
            .into_iter()
            .flatten();
        let names = all
            .flatten()
            .filter_map(|one| one.file_name().into_string().ok());
        let start = service_name("");
        let ids = names.filter_map(|name| Some(name.strip_prefix(&start)?.to_owned()));
        let mut ids: Vec<_> = ids
            .filter(|id| !id.is_empty() && !id.contains('.'))
            .collect();
        ids.sort();
        ids
    }

    /// Of an old deploy.sh, and of a service run that was killed.
    fn copies_of_push3_out(&self) {
        let all = fs::read_dir(self.place.0.join("etc/init.d"))
            .into_iter()
            .flatten();
        for one in all.flatten() {
            let name = one.file_name();
            let name = name.to_string_lossy();
            if name == "push3.push-hack-bak" || name.starts_with("push3.push-hack.") {
                let _ = fs::remove_file(one.path());
            }
        }
    }

    /// It is off while a plugin window is open. The file: Push Manager could not switch it on again.
    fn wifi_as_before(&mut self) {
        let file = self.place.base().join("plugin-window/wifi-power-save");
        let Ok(name) = fs::read_to_string(&file) else {
            return;
        };
        let name = name.trim();
        if name.starts_with("wlan") && name.bytes().all(|b| b.is_ascii_alphanumeric()) {
            let _ = self
                .push
                .sh("iw dev \"$W\" set power_save on", &[("W", name)]);
        }
        let _ = fs::remove_file(file);
    }

    /// Preset files that Push Manager put into the folders of plugins.
    fn originals_out(&mut self) -> Result<(), String> {
        let data = self.place.data();
        let said = self
            .push
            .sh(ORIGINALS_OUT, &[("DATA", &data.to_string_lossy())]);
        let said = said.map_err(|(how, said)| {
            log::line(&format!("presets: {how}: {said}"));
            format!("Not all preset files that {NAME} made could be removed. Uninstall again.")
        })?;
        if let Some(n) = said.trim().strip_prefix("kept ") {
            self.note(format!(
                "Presets in folders of plugins that you changed: {n}. They stay."
            ));
        }
        Ok(())
    }
}

fn remove(path: &Path) -> Result<(), String> {
    swap::cut(|| format!("before {} goes", path.display()));
    swap::remove_all(path).map_err(|e| format!("{}: {e}. Uninstall again.", path.display()))
}

/// Programs go, hack.json and all that hacks have written stay.
fn leave_only_data(hacks: &Path) {
    let files = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
    for one in files(hacks) {
        let inside: Vec<_> = match one.path().is_dir() {
            true => files(&one.path()).collect(),
            false => vec![one],
        };
        for one in inside {
            if one.file_type().is_ok_and(|t| t.is_file()) && one.file_name() != "hack.json" {
                let _ = fs::remove_file(one.path());
            }
        }
    }
}
