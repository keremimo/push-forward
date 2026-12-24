//! Install: the plugin of a recipe, and its presets.

use super::bundles::exists;
use super::disk::{base, below};
use super::fetch::Wanted;
use super::helper::Converted;
use super::job::{Did, Order, Work, run};
use super::packs::count;
use super::recipe::Recipe;
use super::state::{Pack, Plugin, State};
use super::store::{Change, Target};
use super::windows::TURN_ON;
use crate::log;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// U-he's Diva has no recipe, but the helper reads its presets.
const DIVA: &str = "D39D5B69D6AF42FA1234567844695661";

/// Presets by class, and files that could not be read.
pub type Made = (BTreeMap<String, Converted>, Vec<String>);

/// Whose presets they are.
pub enum For<'a> {
    /// The plugin with this ID.
    Recipe(&'a str),
    /// Any plugin that is there, also one that the user copied by hand.
    User,
}

/// What is there and did not change is skipped. A set that fails is a note.
pub fn install(order: Order, r: &Recipe) -> Result<Did, String> {
    run(order, None, |work| work.install(r))
}

impl Work<'_> {
    fn install(&mut self, r: &Recipe) -> Result<(), String> {
        let name = &r.name;
        let (state, notes) = self
            .store
            .settled()
            .map_err(|e| format!("The list of installed plugins cannot be changed: {e}"))?;
        notes.iter().for_each(|note| self.job.note(note));
        let is_windows = r.package.is_windows();
        if is_windows && self.wine().is_none() {
            return Err(TURN_ON.into());
        }
        let mut have = false;
        if let Some(p) = state.plugins.iter().find(|p| p.id == r.id)
            && let Some(phase) = self.store.intact(p, r, true)
        {
            have = true;
            if phase != p.phase {
                self.set_phase(&r.id, &phase)
                    .map_err(|e| format!("{name} could not be installed: {e}"))?;
            }
        }

        let mut only = Vec::new(); // from the package
        if !have {
            only.extend(r.package.bundles.iter().map(|b| format!("{b}/**")));
        }
        let sets = r.presets.iter();
        let sets: Vec<_> = sets
            .filter(|set| !state.has_recipe_pack(name, &set.name))
            .collect();
        let inside = sets.iter().filter(|set| set.url.is_empty());
        only.extend(inside.map(|set| set.from.clone()));
        if have && sets.is_empty() {
            self.job.note(&format!("{name} is already installed."));
            return Ok(());
        }

        let mut package = None;
        if is_windows && !only.is_empty() {
            only = vec!["**/*.exe".into()]; // it holds all the rest
        }
        if !only.is_empty() {
            let file = Wanted {
                url: &r.package.url,
                sha256: &r.package.sha256,
                size: r.package.size,
            };
            let mut got = self.download(name, name, file, &only)?;
            if is_windows {
                got = self.run_package(name, &got)?;
            }
            package = Some(got);
        }
        if !have {
            let package = package.as_deref().unwrap_or(Path::new(""));
            let bundles = r.package.bundles.iter().map(|b| package.join(b));
            let mut bundles: Vec<_> = bundles.collect();
            if let Some(wine) = self.wine().filter(|_| is_windows) {
                for bundle in &mut bundles {
                    if exists(&bundle) {
                        let done = self.wrap(&*wine, bundle);
                        let what = format!("{name} could not be installed");
                        *bundle = done.map_err(|e| self.failed(what, e))?;
                    } // else `check` says it
                }
            }
            let p = Plugin {
                id: r.id.clone(),
                name: name.clone(),
                version: r.package.version.clone(),
                classes: self.check(name, &bundles, &r.package.class_ids)?,
                ..Plugin::default()
            };
            self.place(p, &bundles)
                .map_err(|e| self.failed(format!("{name} could not be installed"), e))?;
        }
        for set in sets {
            let from = match (&package, set.url.is_empty()) {
                (Some(package), true) => package.clone(),
                _ => {
                    let what = format!("The presets from {}", set.name);
                    let file = Wanted {
                        url: &set.url,
                        sha256: &set.sha256,
                        size: set.size,
                    };
                    let shown = format!("presets from {}", set.name);
                    let only = std::slice::from_ref(&set.from);
                    let from = self.download(&what, &shown, file, only);
                    self.job.stopped()?;
                    match from {
                        Ok(from) => from,
                        Err(e) => {
                            self.job.note(&e);
                            continue;
                        }
                    }
                }
            };
            self.presets(&set.name, &from, &set.from, For::Recipe(&r.id))?;
        }
        // the user asked for them: what is still missing now failed
        let asked = self.store.change(|state| {
            let mut all = state.plugins.iter_mut();
            match all.find(|p| p.id == r.id && !p.removed_packs.is_empty()) {
                Some(p) => {
                    p.removed_packs.clear();
                    Change::Save(())
                }
                None => Change::Same(()),
            }
        });
        if let Err(e) = asked {
            log::line(&format!("plugins: {e}")); // no reason to take the plugin back
        }
        Ok(())
    }

    /// Runs the installer that the package holds. Gives what it brought.
    fn run_package(&mut self, name: &str, package: &Path) -> Result<PathBuf, String> {
        let what = format!("{name} could not be installed");
        let wine = self.wine().ok_or(TURN_ON)?;
        let got = self.scan(package).map_err(|e| self.failed(&what, e))?;
        let exe = match &got.installers[..] {
            [exe] if below(package, Path::new(exe)).is_ok() => exe,
            _ => return Err(format!("{what}: the package does not hold one installer")),
        };
        let out = self.run_installer(&*wine, Path::new(exe));
        out.map(|(out, _)| out).map_err(|e| self.failed(what, e))
    }

    fn plugin_for(&self, whose: &For, class: &str) -> Option<Target> {
        let state = self.store.load().ok()?;
        match whose {
            For::Recipe(id) => self.store.managed(&state, id, class),
            For::User => {
                let ours = self.store.managed(&state, "", class);
                ours.or_else(|| self.store.on_disk(&state, class, &self.once()))
            }
        }
    }

    /// Makes, tries and adds what `glob` finds in `from`: one set for each class. Trouble is a note, an
    /// error means stopped. Gives the files that could not be read.
    pub fn presets(
        &mut self,
        name: &str,
        from: &Path,
        glob: &str,
        whose: For,
    ) -> Result<Vec<String>, String> {
        let step = format!("Adding presets from {name}");
        self.job.step(&step)?;
        let made = self.make_presets(from, glob);
        let not_added = |e: String| format!("The presets from {name} could not be added: {e}");
        let (classes, unread) = match made {
            Ok(made) => made,
            Err(e) => {
                self.job.stopped()?;
                self.job.note(&not_added(e));
                return Ok(Vec::new());
            }
        };
        let (mut skipped, mut found) = (0, false);
        for (class, mut c) in classes {
            self.job.step(&step)?;
            if class.is_empty() {
                skipped += c.bad; // could not be read
                continue;
            }
            found = true;
            let target = self.plugin_for(&whose, &class);
            self.job.stopped()?;
            let Some(target) = target else {
                skipped += c.bad;
                self.job.note(&match self.plugin_of(&class) {
                    Some(name) => format!("These presets need {name}, which is not installed."),
                    None => "These presets are for a plugin that is not installed.".into(),
                });
                continue;
            };
            let tried = self.try_in(&target.bundle, &class, &mut c);
            self.job.stopped()?;
            if let Err(e) = tried {
                self.job.note(&not_added(e));
                continue;
            }
            skipped += c.bad;
            if c.files == 0 && c.same == 0 {
                continue;
            }
            self.factory_data(from, &target.name, &class)?;
            let source = match whose {
                For::Recipe(_) => "recipe",
                For::User => "user",
            };
            let p = Pack {
                plugin: target.name,
                class_id: class,
                name: name.into(),
                source: source.into(),
                same: c.same,
                bad: c.bad,
                shares: std::mem::take(&mut c.shares),
                ..Pack::default()
            };
            if let Err(e) = self.add_set(p, &c) {
                self.job.stopped()?;
                self.job.note(&not_added(e));
            }
        }
        if skipped > 0 {
            let some = count(skipped, "preset");
            self.job
                .note(&format!("{some} from {name} could not be used."));
        }
        if !found && skipped == 0 && matches!(whose, For::Recipe(_)) {
            self.job.note(&format!("There are no presets in {name}."));
        }
        Ok(unread)
    }

    fn make_presets(&mut self, from: &Path, glob: &str) -> Result<Made, String> {
        self.store.room()?;
        let have = match self.have.take() {
            Some(have) => have,
            None => self.digests()?,
        };
        let out = self.job.path(&self.job.work, "out");
        let made = self.convert(from, glob, &out, &have);
        self.have = Some(have);
        made
    }

    fn add_set(&mut self, p: Pack, c: &Converted) -> Result<(), String> {
        self.store.room()?;
        let by_user = p.source == "user";
        let (p, undo) = self.store.add_pack(&self.job, p, &c.dir)?;
        self.undos.push(undo);
        for path in p.files.keys() {
            // the next `convert` must know them
            if let (Some(digest), Some(have)) = (c.digests.get(base(path)), &mut self.have) {
                have.insert(digest.clone(), path.clone());
            }
        }
        if by_user && c.files > 0 {
            let some = count(c.files, "preset");
            self.job.note(&format!("{}: {some} added.", p.plugin));
        }
        if c.same > 0 {
            let some = count(c.same, "preset");
            let were = if c.same == 1 { "was" } else { "were" };
            let text = format!("{}: {some} {were} in your library already.", p.plugin);
            self.job.note(&text);
        }
        self.packs.push(p.name.clone());
        if c.files > 0
            && let Err(e) = self.originals(&p, false)
        {
            self.job.stopped()?;
            self.not_in_window(&p.plugin, &e);
        }
        Ok(())
    }

    /// Name of the plugin with this class.
    fn plugin_of(&self, class: &str) -> Option<String> {
        if class == DIVA {
            return Some("Diva".into());
        }
        let mut all = self.store.recipes().iter();
        let r = all.find(|r| r.package.class_ids.iter().any(|id| id == class))?;
        Some(r.name.clone())
    }
}

impl State {
    /// "My Synth 2" -> user-my-synth-2, and one more number when that is used.
    pub fn user_id(&self, name: &str) -> String {
        let safe = |c: char| match c {
            'a'..='z' | '0'..='9' => c,
            _ => '-',
        };
        let id: String = name.to_lowercase().chars().map(safe).collect();
        let id = format!("user-{id}");
        let used = |id: &str| self.plugins.iter().any(|p| p.id == id);
        let mut free = id.clone();
        let mut n = 2;
        while used(&free) {
            free = format!("{id}-{n}");
            n += 1;
        }
        free
    }
}

#[cfg(test)]
mod tests;
