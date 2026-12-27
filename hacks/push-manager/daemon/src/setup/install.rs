//! Install, over nothing, ours or the original, and repair. Order: look, copy what is there, programs,
//! service scripts, and only when all of them answer the line in push3 with the one restart of Live.
//! Until then every error brings back what was there.

use super::kept::Kept;
use super::place::{self, HACKS, Owner, ROOT, folder, put, service_name};
use super::release::{Release, open, sha};
use super::{Work, place::copy};
use crate::brand::NAME;
use crate::log;
use crate::plugins::FLAG;
use crate::safestart::Hook;
use crate::update::finish;
use crate::update::swap::{self, CATALOG, GUARD, HOOK, KNOWN_OS, WATCH, cut};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

const KEPT: &str = "before";
const FILES: &str = "files";
/// For logs and what else grows.
const ROOM: u64 = 20 << 20;

impl Work {
    pub fn install(&mut self, allow_os: bool) -> Result<(), String> {
        let repair = self.state.verb == "repair";
        self.step("check");
        self.end_of_a_cut()?;
        let release = open(&self.dir, &self.keys, &self.version)?;
        let owner = self.place.owner()?;
        if !self.place.0.join("etc/init.d").is_dir() || !self.place.push3().exists() {
            return Err("This does not look like a Push. Nothing was changed.".into());
        }
        if self.push.is_busy() {
            return Err("Push Manager is working on plugins. Try again when it is done.".into());
        }
        let need = release.size() * 3 + ROOM; // unpacked, copy of the old ones, in place
        if let Some(free) = self.push.free(&self.dir).filter(|free| *free < need) {
            let (free, need) = (free >> 20, need >> 20);
            return Err(format!(
                "There is not enough space on your Push: {free} MB free, {need} MB needed. Nothing was changed."
            ));
        }
        let files = self.dir.join(FILES);
        release.unpack(&files)?;
        let same_hook = {
            let there = self.place.base().join("hacks").join(HOOK);
            sha(&there).as_deref() == release.hash(HOOK)
        };

        self.step("save");
        let kept = Kept::save(&self.dir.join(KEPT), &self.changes())?;
        let done = self.put_files(&release, &files, owner, allow_os);
        let done = done.and_then(|()| self.start_services());
        if let Err(why) = done {
            return Err(why + &self.way_back(&kept));
        }
        cut(|| "before the end of the way back".into());
        kept.forget()?;
        let _ = swap::remove_all(&files);

        if repair {
            self.step("hacks");
            self.bring_hacks_back();
        }
        self.step("screen");
        self.screen(same_hook)
    }

    /// Power went in the middle of the one before: first all back.
    pub(super) fn end_of_a_cut(&mut self) -> Result<(), String> {
        let Some(kept) = Kept::load(&self.dir.join(KEPT))? else {
            return Ok(());
        };
        log::line("an install was cut off");
        let why = self.way_back(&kept);
        match why.is_empty() {
            true => kept.forget(),
            false => Err(why.trim_start_matches(['.', ' ']).into()),
        }
    }

    /// All that is written before the screen's turn. Folders that can be missing first.
    fn changes(&self) -> Vec<PathBuf> {
        let place = &self.place;
        let hacks = place.base().join("hacks");
        let mut all = vec![place.base(), hacks.clone(), place.base().join("logs")];
        all.extend(HACKS.map(|id| place.hack(id)));
        all.retain(|folder| !folder.exists());
        if !place.guard("").exists() {
            all.push(place.hack("push-display/guard"));
        }
        all.extend(swap::ORDER.map(|path| hacks.join(path)));
        all.extend(HACKS.map(|id| place.hack(id).join("hack.json")));
        all.push(place.hack("push-display").join(FLAG));
        all.extend(["allowed-os", "off", "starts"].map(|name| place.guard(name)));
        all.extend(HACKS.map(|id| place.init(id)));
        if let Some(folder) = place.script().parent().filter(|f| !f.exists()) {
            all.push(folder.into());
        }
        all.push(place.script());
        all
    }

    fn put_files(
        &mut self,
        release: &Release,
        files: &Path,
        owner: Owner,
        allow_os: bool,
    ) -> Result<(), String> {
        self.step("files");
        let place = self.place.clone();
        for id in ["push-catalog", "push-manager"] {
            self.stop(id);
        }
        // Record of a self-update that was cut: it would put its old files over ours
        for name in [swap::PENDING, swap::STAGING] {
            let path = place.base().join("update").join(name);
            swap::remove_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        folder(&place.base().join("logs"), owner)?;
        for id in HACKS {
            folder(&place.hack(id), owner)?;
        }
        folder(&place.hack("push-display/guard"), ROOT)?;
        // A start of Live in the middle is fine in this order, see swap::ORDER
        for path in swap::ORDER {
            if release.hash(path).is_none() {
                continue;
            }
            let (mode, owner) = match path {
                KNOWN_OS => (0o644, ROOT),
                HOOK | WATCH | GUARD => (0o755, ROOT),
                _ => (0o755, owner),
            };
            let from = File::open(files.join(path));
            let mut from = from.map_err(|e| format!("{path}: {e}"))?;
            put(
                &mut from,
                &place.base().join("hacks").join(path),
                mode,
                owner,
            )?;
        }
        for id in HACKS {
            let to = place.hack(id).join("hack.json");
            put(&mut place::config(id).as_bytes(), &to, 0o644, owner)?;
        }
        // An uninstall takes it away. The Push app reads it when it starts: before the screen's turn
        let flag = place.hack("push-display").join(FLAG);
        if place.has_plugins() && fs::symlink_metadata(&flag).is_err() {
            put(&mut "".as_bytes(), &flag, 0o644, owner)?;
        }
        if let Some(os) = place.os().filter(|os| allow_os && !place.os_is_known(os)) {
            put(
                &mut format!("{os}\n").as_bytes(),
                &place.guard("allowed-os"),
                0o644,
                ROOT,
            )?;
        }
        // The AbletonOS update is over. Before Push Manager starts: it reads this then
        if place.word("off").as_deref() == Some("update") {
            for name in ["starts", "off"] {
                let _ = swap::remove_all(&place.guard(name));
            }
        }
        self.remote_script(files, owner)
    }

    /// Whole folder at once: a file that a release does not have any more must go.
    fn remote_script(&mut self, files: &Path, owner: Owner) -> Result<(), String> {
        let (from, to) = (files.join(swap::SCRIPT), self.place.script());
        let scripts = to.parent().unwrap_or(Path::new("/"));
        if !from.exists() || !scripts.parent().is_some_and(Path::exists) {
            return Ok(()); // no User Library: not ours to make
        }
        own(&from, owner).map_err(|e| format!("{}: {e}", from.display()))?;
        folder(scripts, owner)?;
        let put = swap::remove_all(&to).and_then(|()| copy(&from, &to));
        cut(|| "after the Remote Script".into());
        put.map_err(|e| format!("{}: {e}", to.display()))
    }

    fn start_services(&mut self) -> Result<(), String> {
        self.step("services");
        for id in HACKS {
            let text = place::service(id);
            put(&mut text.as_bytes(), &self.place.init(id), 0o755, ROOT)?;
            self.links(id, true)?;
        }
        for (id, url, want) in [
            ("push-catalog", finish::CATALOG_URL, String::new()),
            ("push-manager", finish::MANAGER_URL, self.version.clone()),
        ] {
            let name = service_name(id);
            self.push.act(&name, "start")?;
            let up = finish::await_health(&mut *self.push, url, &want, &name);
            up.map_err(|e| format!("{NAME} does not run on this Push ({id}: {e})."))?;
        }
        Ok(())
    }

    /// Gives what to add to the error. "": this Push is again as it was.
    fn way_back(&mut self, kept: &Kept) -> String {
        for id in ["push-catalog", "push-manager"] {
            self.stop(id);
        }
        let back = kept.restore();
        for id in HACKS {
            if !kept.had(&self.place.init(id)) {
                let _ = self.links(id, false);
            } else if id != "push-display"
                && let Err(e) = self.push.act(&service_name(id), "start")
            {
                log::line(&e);
            }
        }
        match back {
            // the list stays: the next one tries again
            Err(why) => format!(" Not all of what was there before could be put back: {why}"),
            Ok(()) => String::new(),
        }
    }

    /// The hacks of the Catalog that ran before an AbletonOS update.
    fn bring_hacks_back(&mut self) {
        let catalog = self.place.base().join("hacks").join(CATALOG);
        let catalog = catalog.to_string_lossy();
        match self
            .push
            .sh("exec \"$CATALOG\" -repair", &[("CATALOG", &catalog)])
        {
            // Push Manager's note "your hacks are off"
            Ok(_) => _ = swap::remove_all(&self.place.guard("suspended")),
            Err((how, said)) => {
                log::line(&format!("hacks: {how}: {said}"));
                self.note(
                    "Not every add-on could be turned on. You can turn them on in the Catalog."
                        .into(),
                );
            }
        }
    }

    /// The line in push3. From here there is no way back, and none is needed: all runs.
    fn screen(&mut self, same_hook: bool) -> Result<(), String> {
        let later = "Turn your Push off and on with its power button to see it.";
        if let Err(why) = self.display("patch") {
            log::line(&format!("push3: {why}"));
            self.note(format!(
                "All is installed, but {NAME}'s screen could not be added to the Push app."
            ));
            return Ok(());
        }
        let os = self.place.os();
        let known = os.as_ref().is_some_and(|os| self.place.os_is_known(os));
        let off = self.place.word("off").is_some();
        if off {
            self.note(format!(
                "Live or the Push app stopped several times, so {NAME}'s screen stays off. To turn it on, use Try again in Push Manager."
            ));
        } else if !known {
            let which = os.map_or("This version of AbletonOS".into(), |os| {
                format!("AbletonOS {os}")
            });
            self.note(format!(
                "{which} is new to {NAME}. Its screen stays off until you turn it on in Push Manager."
            ));
        }
        let (want, now) = (known && !off, self.push.hook());
        let done = match now {
            Hook::Yes => want && same_hook,
            _ => !want,
        };
        if done {
            return Ok(());
        }
        if let Err(why) = self.restart() {
            log::line(&format!("restart: {why}"));
            if self.push.hook() == Hook::Gone {
                return Err(gone());
            }
            self.note(format!(
                "All is installed, but Live was not restarted, so you do not see it yet. {later}"
            ));
            return Ok(());
        }
        match self.push.hook() {
            Hook::Gone => Err(gone()),
            Hook::Yes => Ok(()),
            _ if !want => Ok(()),
            _ => {
                self.note(format!(
                    "All is installed, but {NAME}'s screen is not there yet. {later}"
                ));
                Ok(())
            }
        }
    }
}

pub fn gone() -> String {
    "The Push app does not run. Turn your Push off and on with its power button.".into()
}

/// All in it. The modes too: they come from an archive.
fn own(path: &Path, owner: Owner) -> std::io::Result<()> {
    use std::os::unix::fs::{PermissionsExt, chown};
    let is_folder = path.is_dir();
    chown(path, Some(owner.user), Some(owner.group))?;
    let mode = if is_folder { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    if is_folder {
        for one in fs::read_dir(path)? {
            own(&one?.path(), owner)?;
        }
    }
    Ok(())
}
