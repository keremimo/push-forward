//! Bundles on the disk: puts them in place, finds them by class.

use super::disk::{self, Clock, Done, Fault, base, path_in};
use super::job::Job;
use super::recipe::Recipe;
use super::state::{Plugin, READY, REMOVING, RESTART, STAGED, State};
use super::store::{Change, Check, Homes, Store, Target, Undo};
use crate::files::place::Folder;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, symlink_metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, SystemTime};

pub const END: &str = ".vst3";
/// In a bundle: it is a hack's own device.
const DEVICE: [&str; 3] = [
    "livedevice.json",
    "Resources/livedevice.json",
    "Contents/Resources/livedevice.json",
];

#[derive(Clone, Copy, PartialEq)]
enum Spot {
    /// Copied by this job.
    New,
    /// In the folder of the job: goes with it.
    Old,
    Staged,
    Place,
}

/// One bundle from here to there. Hash: of a new one, else "".
#[derive(Clone, PartialEq)]
struct Move {
    name: String,
    from: Spot,
    to: Spot,
    hash: String,
}

/// The two folders in that of the job.
struct Room {
    new: Folder,
    old: Folder,
}

impl Room {
    fn at<'a>(&'a self, homes: &'a Homes, spot: Spot) -> Done<&'a Folder> {
        let folder = match spot {
            Spot::New => Some(&self.new),
            Spot::Old => Some(&self.old),
            Spot::Staged => homes.staged.as_ref(),
            Spot::Place => homes.vst3.as_ref(),
        };
        folder.ok_or_else(|| Fault::Gone("the folder of the plugins: no such file".into()))
    }
}

pub fn is_bundle(name: &str) -> bool {
    let end = name.len().checked_sub(END.len()).filter(|n| *n > 0);
    let end = end.and_then(|at| name.get(at..));
    end.is_some_and(|end| end.eq_ignore_ascii_case(END))
}

/// Without folders and ending.
pub fn bundle_name(path: &str) -> &str {
    let name = base(path);
    let at = name.len().saturating_sub(END.len());
    name.get(..at).unwrap_or(name)
}

pub fn exists(path: impl AsRef<Path>) -> bool {
    symlink_metadata(path).is_ok()
}

pub fn has_live_device(bundle: &Path) -> bool {
    DEVICE.iter().any(|name| bundle.join(name).exists())
}

/// Newest change of the folder and its programs. 0: not known. Of a program also the time that nobody
/// can set: a copy can keep the old one. Not of the folder: each rename changes it.
pub fn changed(bundle: &Path) -> i64 {
    let time = |path: &Path| {
        let m = fs::metadata(path).ok()?;
        let written = m.mtime() * 1_000_000_000 + m.mtime_nsec();
        let here = m.ctime() * 1_000_000_000 + m.ctime_nsec();
        Some(if path == bundle {
            written
        } else {
            written.max(here)
        })
    };
    let programs = fs::read_dir(bundle.join("Contents/x86_64-linux"));
    let programs = programs.into_iter().flatten().flatten().map(|e| e.path());
    let programs = programs.filter(|path| path.extension().is_some_and(|end| end == "so"));
    let all = programs.chain([bundle.to_owned()]);
    all.filter_map(|path| time(&path)).max().unwrap_or(0)
}

impl Store {
    /// Copies checked bundles and puts them in, or into staged/ when something is there already.
    /// `from`: finished folders below tmp/. An error leaves nothing.
    pub fn place(
        self: &Arc<Self>,
        job: &Job,
        mut p: Plugin,
        from: &[PathBuf],
    ) -> Result<Undo, String> {
        job.step(&format!("Installing {}", p.name))?;
        self.room()?;
        let folder = self.in_tmp(&job.dir)?;
        let make = |kind: &str| {
            let name = job.path(&job.dir, kind);
            let name = name.file_name().unwrap_or_default();
            self.disk.make_new(&folder, name)
        };
        let room = Room {
            new: make("new")?,
            old: make("old")?,
        };
        let mut copies = self.disk.copies(job, &room.new);
        let mut hashes = BTreeMap::new();
        for path in from {
            let (Some(at), Some(name)) = (path.parent(), path.file_name().and_then(OsStr::to_str))
            else {
                return Err(format!("{} is not a bundle", path.display()));
            };
            let hash = copies.tree(&self.in_tmp(at)?, name.as_ref())?;
            hashes.insert(name.to_owned(), hash);
        }
        copies.settle()?; // the state must not list half files after a power cut

        let _mine = self.take();
        let mut state = self.load_finished()?;
        let homes = Homes::make(self)?;
        let before = std::mem::take(&mut state.plugins);
        let moves = self.plan(&homes, &before, &mut p, &mut state, &hashes)?;
        state.plugins.push(p);
        let mut done = 0;
        let moved = self.save(&state).and_then(|()| {
            // the state first: see `forget_lost`
            for m in &moves {
                let (from, to) = (room.at(&homes, m.from)?, room.at(&homes, m.to)?);
                self.disk.rename(from, &m.name, to, &m.name)?;
                done += 1;
            }
            Ok(())
        });
        if let Err(e) = moved {
            let back = self.move_back(&room, &moves[..done], &before, state);
            return Err(back.err().map_or(e.clone(), |back| format!("{e}; {back}")));
        }
        if let Err(e) = homes.sync() {
            crate::log::line(&format!("plugins: {}", String::from(e)));
        }
        let store = self.clone();
        Ok(Undo::new(move || {
            let _mine = store.take();
            let state = store.load_finished()?;
            store.move_back(&room, &moves, &before, state)
        }))
    }

    /// Fills in `p` and the other plugins of `state`. What must move for that, in this order.
    fn plan(
        &self,
        homes: &Homes,
        before: &[Plugin],
        p: &mut Plugin,
        state: &mut State,
        hashes: &BTreeMap<String, String>,
    ) -> Done<Vec<Move>> {
        let mut to = Spot::Place;
        for name in hashes.keys() {
            if homes.there(&path_in(&self.vst3, name))? {
                to = Spot::Staged;
            }
        }
        p.bundles.clear();
        let away = |name: &str| Move {
            name: name.into(),
            from: Spot::Staged,
            to: Spot::Old,
            hash: String::new(),
        };
        let (mut moves, mut came) = (Vec::new(), Vec::new());
        for q in before {
            // the last version of this plugin, or another entry with the same bundle
            let mut q = q.clone();
            for (path, hash) in q.bundles.clone() {
                let name = base(&path);
                if q.id != p.id && !hashes.contains_key(name) {
                    continue;
                }
                q.bundles.remove(&path);
                q.classes.retain(|_, bundle| bundle != name);
                if !homes.there(&path)? {
                    // went in, and the save after it failed: the one in its place is ours
                    let place = homes.place_of(&path);
                    if homes.is_staged(&path) && homes.same(&place, &hash, Clock(None))? {
                        came.push((place, hash));
                    }
                    continue;
                }
                if homes.is_staged(&path) {
                    moves.push(away(name));
                    continue;
                }
                if !hashes.contains_key(name) {
                    p.drop.push(path.clone());
                }
                p.bundles.insert(path, hash); // ours until the swap
            }
            if q.id != p.id && !q.bundles.is_empty() {
                state.plugins.push(q);
            }
        }
        for (path, hash) in came {
            if !hashes.contains_key(base(&path)) && !p.drop.contains(&path) {
                p.drop.push(path.clone());
            }
            p.bundles.insert(path, hash);
        }
        let (phase, folder) = match to {
            Spot::Staged => (STAGED, &self.staged),
            _ => (RESTART, &self.vst3),
        };
        p.phase = phase.into();
        for name in hashes.keys().filter(|_| to == Spot::Staged) {
            // left by a cut, in no list
            if homes.there(&path_in(folder, name))? && !moves.contains(&away(name)) {
                moves.push(away(name));
            }
        }
        for (name, hash) in hashes {
            p.bundles.insert(path_in(folder, name), hash.clone());
            moves.push(Move {
                name: name.clone(),
                from: Spot::New,
                to,
                hash: hash.clone(),
            });
        }
        Ok(moves)
    }

    /// Takes these moves back. A new bundle that the user changed is theirs now, and stays. One that
    /// cannot be read: nothing changes.
    fn move_back(
        &self,
        room: &Room,
        moves: &[Move],
        before: &[Plugin],
        mut state: State,
    ) -> Result<(), String> {
        let homes = Homes::open(self)?;
        let (mut back, mut lost) = (Vec::new(), HashSet::new());
        for m in moves.iter().rev() {
            if m.hash.is_empty() {
                back.push(m);
                continue;
            }
            let Ok(folder) = room.at(&homes, m.to) else {
                continue; // gone with its folder
            };
            let name = m.name.as_ref();
            if !disk::there(folder, name)? {
                continue;
            }
            if disk::same_tree(folder, name, &m.hash, Clock(None))? {
                back.push(m);
            } else {
                let home = match m.to {
                    Spot::Staged => &self.staged,
                    _ => &self.vst3,
                };
                lost.insert(path_in(home, &m.name));
            }
        }
        let mut errors = Vec::new();
        for m in back {
            let done = room.at(&homes, m.to).and_then(|to| {
                let from = room.at(&homes, m.from)?;
                self.disk.rename(to, &m.name, from, &m.name)
            });
            errors.extend(done.err().map(String::from));
        }
        state.plugins = without(before, &lost);
        errors.extend(self.save(&state).err());
        match errors.is_empty() {
            true => Ok(()),
            false => Err(errors.join("; ")),
        }
    }

    /// The phase of `p` when it is not to be removed.
    pub(super) fn kept_phase(&self, p: &Plugin) -> String {
        match p.phase.as_str() {
            _ if self.waits(p) => STAGED.into(),
            REMOVING if p.was.is_empty() => READY.into(),
            REMOVING => p.was.clone(),
            phase => phase.into(),
        }
    }

    /// All bundles of `r` are where we put them. Some: the phase, a removal taken back.
    /// `hash`: also unchanged.
    pub fn intact(&self, p: &Plugin, r: &Recipe, hash: bool) -> Option<String> {
        if p.version != r.package.version {
            return None;
        }
        let folder = match self.waits(p) {
            true => &self.staged,
            false => &self.vst3,
        };
        let homes = Homes::open(self).ok()?;
        let good = |bundle: &String| {
            let path = path_in(folder, base(bundle));
            let known = p.bundles.get(&path);
            known.is_some_and(|known| match hash {
                true => homes.same(&path, known, Clock(None)) == Ok(true),
                false => homes.there(&path) == Ok(true),
            })
        };
        let all = r.package.bundles.iter().all(good);
        all.then(|| self.kept_phase(p))
    }

    /// Paths in Live's own list. `live`: when it started. A bundle that got its place before is ready.
    pub fn seen_by_live(&self, paths: &[String], live: SystemTime) -> Result<(), String> {
        // the disk's clock can be a tick behind: the same moment does not count
        let before = |bundle: &str| {
            let m = symlink_metadata(bundle).ok()?;
            let sec = Duration::from_secs(m.ctime().try_into().ok()?);
            let placed = sec + Duration::from_nanos(m.ctime_nsec().try_into().ok()?);
            Some(SystemTime::UNIX_EPOCH + placed < live)
        };
        let seen = |bundle: &String| {
            let below = |path: &String| {
                let rest = path.strip_prefix(bundle.as_str());
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            };
            paths.iter().any(below) && before(bundle) == Some(true)
        };
        self.change(|state| {
            let mut found = false;
            for p in state.plugins.iter_mut().filter(|p| p.phase == RESTART) {
                if p.bundles.keys().any(seen) {
                    p.phase = READY.into();
                    found = true;
                }
            }
            match found {
                true => Change::Save(()),
                false => Change::Same(()),
            }
        })
    }

    /// The plugin of ours with this class. "" as `id`: any.
    pub fn managed(&self, state: &State, id: &str, class: &str) -> Option<Target> {
        let mut all = state.plugins.iter();
        all.find_map(|p| {
            let name = p.classes.get(class)?;
            if p.phase == REMOVING || !id.is_empty() && p.id != id {
                return None;
            }
            let paths = [&self.staged, &self.vst3].map(|folder| path_in(folder, name));
            let mut paths = paths.into_iter();
            let path = paths.find(|path| p.bundles.contains_key(path) && exists(path))?;
            Some(Target {
                name: p.name.clone(),
                bundle: path.into(),
            })
        })
    }

    /// A plugin of the user with this class. Loads bundles: `check` says no when the job was stopped,
    /// and at once for a bundle that did not load before in this job.
    pub fn on_disk(&self, state: &State, class: &str, check: &dyn Check) -> Option<Target> {
        let ours: HashSet<_> = state
            .plugins
            .iter()
            .flat_map(|p| p.bundles.keys())
            .collect();
        for path in self.bundles_on_disk() {
            let bundle = Path::new(&path);
            if ours.contains(&path) || has_live_device(bundle) {
                continue;
            }
            let now = changed(bundle);
            let infos = || self.infos.lock().unwrap_or_else(PoisonError::into_inner);
            let known = infos().get(bundle).cloned();
            let info = match known.filter(|(then, _)| now != 0 && *then == now) {
                Some((_, info)) => info,
                None => {
                    let Ok(info) = check.info(bundle) else {
                        continue; // a busy Push may just be slow
                    };
                    infos().insert(bundle.into(), (now, info.clone()));
                    info
                }
            };
            if info.classes.iter().any(|c| c.uid == class) {
                return Some(Target {
                    name: bundle_name(&path).into(),
                    bundle: path.into(),
                });
            }
        }
        None
    }

    /// In the plugin folder, and one level down (yabridge). A name that is no text is not one.
    pub(super) fn bundles_on_disk(&self) -> Vec<String> {
        let list = |folder: &str| {
            let all = fs::read_dir(folder).into_iter().flatten().flatten();
            let named = all.filter_map(|e| {
                let is_folder = e.file_type().is_ok_and(|kind| kind.is_dir());
                Some((e.file_name().into_string().ok()?, is_folder))
            });
            let mut named: Vec<_> = named.collect();
            named.sort_unstable();
            named
        };
        let mut found = Vec::new();
        for (name, is_folder) in list(&self.vst3) {
            let path = path_in(&self.vst3, &name);
            if is_bundle(&name) {
                found.push(path);
            } else if is_folder {
                let below = list(&path).into_iter().filter(|(name, _)| is_bundle(name));
                found.extend(below.map(|(name, _)| path_in(&path, &name)));
            }
        }
        found
    }
}

/// Drops these bundles, and a plugin that has no other.
fn without(plugins: &[Plugin], paths: &HashSet<String>) -> Vec<Plugin> {
    let mut left = plugins.to_vec();
    left.retain_mut(|p| {
        for path in paths {
            if p.bundles.remove(path).is_some() {
                p.classes.retain(|_, name| name != base(path));
            }
        }
        !p.bundles.is_empty()
    });
    left
}
