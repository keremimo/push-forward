//! The makers' own preset files, where the browser in a plugin's window looks. Live needs none of them:
//! it has the .vstpreset files, and these are made from those. `originals.json` lists what we put
//! there; only that goes again, and only while it did not change.

use super::disk::{self, Clock, Done, Fault, below, enter, top};
use super::helper::{each, text};
use super::job::{Order, Work, run};
use super::packs::clean_name;
use super::state::{Pack, State};
use super::store::{Store, Undo};
use crate::files::place::Folder;
use crate::log;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// In the folder of the state file.
const FILE: &str = "originals.json";
const SURGE: &str = "ABCDEF019182FAEB566D624153675854";
/// Is in the folder with all data of Surge XT.
const FACTORY: &str = "patches_factory";
/// Folders above that one in a package.
const DEEP: usize = 6;

/// One changes the file, and what it lists, at a time.
static ONE: Mutex<()> = Mutex::new(());

/// Where one plugin looks. Each set gets a folder of its own there.
struct Place {
    class: &'static str,
    /// Below the home of Live's user, or below /data/push-hack.
    in_home: bool,
    way: &'static [&'static str],
    /// So many of `way` must be there already.
    must: usize,
    /// Of `way`: what is below it already needs no second file. It can be the maker's.
    also: Option<&'static [&'static str]>,
}

const PLACES: [Place; 3] = [
    // Vital
    Place {
        class: "56535456697461766974616C00000000",
        in_home: true,
        way: &[".local", "share", "vital"],
        must: 0,
        also: None,
    },
    Place {
        class: SURGE,
        in_home: true,
        way: &["Documents", "Surge XT", "Patches"],
        must: 0,
        also: Some(DATA.way),
    },
    // Valhalla Supermassive
    Place {
        class: "565354734D617376616C68616C6C6173",
        in_home: false,
        way: &[
            "windows-plugins",
            "prefix",
            "drive_c",
            "ProgramData",
            "Valhalla DSP, LLC",
            "ValhallaSupermassive",
            "Presets",
            "User",
        ],
        must: 4,
        also: Some(&[
            "windows-plugins",
            "prefix",
            "drive_c",
            "ProgramData",
            "Valhalla DSP, LLC",
            "ValhallaSupermassive",
            "Presets",
        ]),
    },
];

/// All data of Surge XT, when its package brings it: patches, wavetables, skins.
const DATA: Place = Place {
    class: "",
    in_home: true,
    way: &[".local", "share", "surge-xt"],
    must: 0,
    also: None,
};

/// What we put there for one set, or for a plugin itself: then `pack` is "".
#[derive(Clone, Debug, Default, PartialEq)]
struct Set {
    plugin: String,
    pack: String,
    /// The plugin is one of ours: goes with it.
    with: bool,
    /// It went with its plugin. The set is still in the User Library.
    away: bool,
    /// path -> SHA-256
    files: BTreeMap<String, String>,
}

impl Set {
    fn read(from: &Value) -> Option<Set> {
        let text = |key: &str| Some(from[key].as_str()?.to_owned());
        let files = from["files"].as_object()?.iter();
        let files = files.map(|(path, hash)| Some((path.clone(), hash.as_str()?.to_owned())));
        Some(Set {
            plugin: text("plugin")?,
            pack: text("pack")?,
            with: from["with"].as_bool()?,
            away: from["away"].as_bool()?,
            files: files.collect::<Option<_>>()?,
        })
    }

    fn json(&self) -> Value {
        json!({ "plugin": self.plugin, "pack": self.pack, "with": self.with, "away": self.away,
            "files": self.files })
    }

    fn is(&self, plugin: &str, pack: &str) -> bool {
        self.plugin == plugin && self.pack == pack
    }

    /// What it belongs to is still there.
    fn is_wanted(&self, state: &State) -> bool {
        let there = |i: usize| !state.packs[i].removing;
        match self.pack.as_str() {
            "" => state.has_plugin(&self.plugin),
            pack => state.pack(&self.plugin, pack).is_some_and(there),
        }
    }
}

impl State {
    /// One of ours, by the name that its sets have.
    fn has_plugin(&self, plugin: &str) -> bool {
        let mut all = self.plugins.iter();
        all.any(|p| clean_name(p.name.as_bytes()) == plugin)
    }
}

/// A file for the plugin, ready in a folder of ours.
struct New {
    from: PathBuf,
    /// below the folder of the set
    to: String,
    hash: String,
}

fn place_of(class: &str) -> Option<&'static Place> {
    PLACES.iter().find(|place| place.class == class)
}

/// A path from the helper: some plain names, none hidden.
fn is_plain(path: &str) -> bool {
    let good = |name: &str| !name.is_empty() && !name.starts_with('.') && name.len() < 256;
    path.split('/').all(good) && path.split('/').count() < 5 && !path.contains('\0')
}

impl Store {
    fn base(&self, place: &Place) -> PathBuf {
        let own = match place.in_home {
            true => &self.paths.vst3,
            false => &self.paths.dir,
        };
        own.parent().unwrap_or(own).into()
    }

    /// None: the plugin's drive is not there.
    fn folder_of(&self, place: &Place) -> Option<PathBuf> {
        let base = self.base(place);
        let must = base.join(place.way[..place.must].iter().collect::<PathBuf>());
        let whole = base.join(place.way.iter().collect::<PathBuf>());
        (place.must == 0 || must.is_dir()).then_some(whole)
    }

    /// The names of a path of the record below its base, and how many of them always stay. None: we
    /// never put a file there.
    fn way_to<'a>(&self, path: &'a str) -> Option<(PathBuf, Vec<&'a OsStr>, usize)> {
        PLACES.iter().chain([&DATA]).find_map(|place| {
            let base = self.base(place);
            let names = below(&base, path.as_ref()).ok()?;
            let long = place.way.len();
            let is = names.len() > long && names.iter().zip(place.way).all(|(a, b)| a == b);
            // the data of a plugin is all ours, a folder with sets is not
            let stay = if place.class.is_empty() {
                long - 1
            } else {
                long
            };
            is.then_some((base, names, stay))
        })
    }

    /// Through no link.
    fn enter_all(base: &Path, names: &[&OsStr]) -> Done<Folder> {
        let mut folder = top(base)?;
        for name in names {
            folder = enter(&folder, name)?;
        }
        Ok(folder)
    }

    /// The same, and makes those that are not there, for the user.
    fn make_all(&self, base: &Path, names: &[&OsStr]) -> Done<Folder> {
        let (mut folder, hidden) = (top(base)?, self.tmp()?);
        for name in names {
            folder = self.disk.make_for_user(&folder, name, &hidden)?.0;
        }
        Ok(folder)
    }

    /// No file: none. One that we cannot read is an error: then nothing changes.
    fn load_sets(&self) -> Result<Vec<Set>, String> {
        let data = match top(&self.paths.dir).and_then(|dir| disk::read(&dir, FILE.as_ref())) {
            Err(Fault::Gone(_)) => return Ok(Vec::new()),
            data => data?,
        };
        let all: Option<Value> = serde_json::from_slice(&data).ok();
        let all = all.filter(|all| all["version"] == 1);
        let sets = all.and_then(|all| all["sets"].as_array()?.iter().map(Set::read).collect());
        sets.ok_or_else(|| format!("{FILE} cannot be read"))
    }

    fn save_sets(&self, all: &[Set]) -> Result<(), String> {
        let sets: Vec<_> = all.iter().map(Set::json).collect();
        let text = json!({ "version": 1, "sets": sets }).to_string();
        Ok(self
            .disk
            .write(&top(&self.paths.dir)?, FILE, text.as_bytes())?)
    }

    /// Sets of ours that have a place and are not in the record yet.
    pub(super) fn without_originals(&self) -> Vec<Pack> {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let (state, sets) = match (self.load(), self.load_sets()) {
            (Ok(state), Ok(sets)) => (state, sets),
            (Err(e), _) | (_, Err(e)) => {
                log::line(&format!("plugins: {e}"));
                return Vec::new();
            }
        };
        let missing = |p: &Pack| {
            let has = sets.iter().any(|set| set.is(&p.plugin, &p.name));
            let place = place_of(&p.class_id).and_then(|place| self.folder_of(place));
            !p.removing && !p.files.is_empty() && !has && place.is_some()
        };
        state.packs.into_iter().filter(missing).collect()
    }

    /// Gives the files their names in `to`, never over another one. The record has them first: a cut
    /// leaves no file that nobody knows. `adopt`: are there already, and ours from now on.
    fn land(
        &self,
        hold: &Folder,
        to: &Path,
        mut set: Set,
        new: Vec<New>,
        adopt: BTreeMap<String, String>,
    ) -> Result<(), String> {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let state = self.load()?;
        if !set.is_wanted(&state) {
            return Ok(()); // the user was faster
        }
        set.with = state.has_plugin(&set.plugin);
        let mut all = self.load_sets()?;
        if let Some(i) = all.iter().position(|s| s.is(&set.plugin, &set.pack)) {
            set.files = all.swap_remove(i).files;
        }
        set.files.extend(adopt);
        let (mut folders, mut moves) = (HashMap::new(), Vec::new());
        for file in new {
            let path = disk::text(&to.join(&file.to));
            let Some((base, names, _)) = self.way_to(&path) else {
                continue;
            };
            let Some((name, above)) = names.split_last() else {
                continue;
            };
            let parent = disk::parent(&path).to_owned();
            if !folders.contains_key(&parent) {
                let folder = self.make_all(&base, above);
                if let Err(Fault::Odd(why)) = &folder {
                    log::line(&format!("plugins: {parent}: {why}")); // a link of the user
                }
                let folder = match folder {
                    Err(Fault::Odd(_)) => None,
                    folder => Some(folder?),
                };
                folders.insert(parent.clone(), folder);
            }
            let Some(Some(folder)) = folders.get(&parent) else {
                continue;
            };
            if !disk::there(folder, name)? {
                set.files.insert(path.clone(), file.hash);
                moves.push((file.from, parent, name.to_os_string(), path));
            }
        }
        all.push(set);
        self.save_sets(&all)?;
        let (mut lost, mut trouble) = (Vec::new(), None);
        for (from, parent, name, path) in moves {
            let done = (|| {
                let Some(Some(folder)) = folders.get(&parent) else {
                    return Err(Fault::Late);
                };
                let mut source = hold.again().map_err(|e| disk::fault(&name, e))?;
                for part in from.parent().into_iter().flatten() {
                    source = enter(&source, part)?;
                }
                let old = from.file_name().unwrap_or_default();
                self.disk.rename(&source, old, folder, &name)
            })();
            if let Err(e) = done {
                trouble = Some(String::from(e));
                lost.push(path);
            }
        }
        for folder in folders.values().flatten() {
            self.disk.sync(folder)?;
        }
        if let Some(why) = trouble {
            log::line(&format!("plugins: {} originals: {why}", lost.len()));
            let set = all.last_mut().ok_or("no set")?;
            set.files.retain(|path, _| !lost.contains(path));
            self.save_sets(&all)?;
        }
        Ok(())
    }

    /// Takes away what belongs to a set or a plugin that is gone. Trouble is for the log, the next
    /// call tries again.
    pub(super) fn tidy_originals(&self) {
        let done = self.tidy_sets(|set, state| set.is_wanted(state));
        if let Err(e) = done {
            log::line(&format!("plugins: originals: {e}"));
        }
    }

    /// An add is taken back.
    fn drop_originals(&self, plugin: &str, pack: &str) -> Result<(), String> {
        self.tidy_sets(|set, _| !set.is(plugin, pack))
    }

    fn tidy_sets(&self, wanted: impl Fn(&Set, &State) -> bool) -> Result<(), String> {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.load_sets()?;
        if old.is_empty() {
            return Ok(());
        }
        let (state, mut left, mut done) = (self.load()?, Vec::new(), Ok(()));
        for mut set in old.clone() {
            let ours = state.has_plugin(&set.plugin);
            let wants = wanted(&set, &state);
            if wants && (ours || !set.with) {
                if !set.away {
                    left.push(set);
                } // its plugin is back: `without_originals` finds it
                continue;
            }
            if let Err(e) = self.take_away(&set.files) {
                done = Err(e);
                left.push(set); // all of it again
            } else if wants {
                set.files.clear();
                set.away = true;
                left.push(set);
            }
        }
        if left != old {
            self.save_sets(&left)?;
        }
        done
    }

    /// Only files that have our hash, then empty folders. What is not there, or behind a link, is not
    /// ours any more.
    fn take_away(&self, files: &BTreeMap<String, String>) -> Result<(), String> {
        let mut folders = BTreeSet::new();
        for (path, hash) in files {
            let Some((base, names, stay)) = self.way_to(path) else {
                continue;
            };
            let Some((name, above)) = names.split_last() else {
                continue;
            };
            let folder = match Self::enter_all(&base, above) {
                Err(Fault::Gone(_) | Fault::Odd(_)) => continue,
                folder => folder?,
            };
            if disk::same_file(&folder, name, hash)? {
                self.disk.remove(&folder, name)?;
            }
            for long in stay + 1..=above.len() {
                let way: Vec<_> = above[..long].iter().map(|n| n.to_os_string()).collect();
                folders.insert((std::cmp::Reverse(long), base.clone(), way));
            }
        }
        for (_, base, way) in folders {
            let way: Vec<&OsStr> = way.iter().map(AsRef::as_ref).collect();
            if let Some((name, above)) = way.split_last()
                && let Ok(folder) = Self::enter_all(&base, above)
                && enter(&folder, name).is_ok_and(|f| f.names().is_ok_and(|all| all.is_empty()))
            {
                let _ = self.disk.remove_folder(&folder, name);
            }
        }
        Ok(())
    }

    /// The hash of a file that the helper has found in `folder`. None: it is not there.
    fn hash_in(&self, folder: &Path, path: &str) -> Option<String> {
        below(folder, path.as_ref()).ok()?;
        let (base, names, _) = self.way_to(path)?;
        let (name, above) = names.split_last()?;
        let folder = Self::enter_all(&base, above).ok()?;
        disk::hash_file(&folder, name, Clock(None)).ok()
    }
}

/// A set that an older release brought in: makes its originals, and takes those that are there with the
/// same content as ours.
pub fn old_pack(order: Order, p: &Pack) -> Result<(), String> {
    run(order, None, |work| work.originals(p, true)).map(drop)
}

impl Work<'_> {
    pub fn not_in_window(&self, plugin: &str, e: &str) {
        self.job.note(&format!(
            "{plugin} has the new presets in Live, but not in the browser of its own window: {e}"
        ));
    }

    /// Puts the originals of a set of ours where its plugin looks. A format that we do not know: nothing.
    pub fn originals(&mut self, p: &Pack, adopt: bool) -> Result<(), String> {
        let place = place_of(&p.class_id);
        let Some((place, to)) = place.and_then(|place| Some((place, self.store.folder_of(place)?)))
        else {
            return Ok(());
        };
        self.job.step(&format!("Adding presets to {}", p.plugin))?;
        self.store.room()?;
        let (from, to) = (
            self.store.preset_root().join(&p.plugin).join(&p.name),
            to.join(&p.name),
        );
        let out = self.job.path(&self.job.work, "originals");
        let mut beside = vec![to.clone()];
        let also = place.also.map(|way| way.iter().collect::<PathBuf>());
        beside.extend(also.map(|way| self.store.base(place).join(way)));
        let beside = beside.iter().filter(|dir| dir.is_dir());
        let beside: Vec<_> = beside
            .map(|dir| format!("--beside={}", dir.display()))
            .collect();
        let mut args: Vec<&OsStr> = vec!["originals".as_ref(), from.as_ref(), out.as_ref()];
        args.extend(beside.iter().map(OsStr::new));
        let said = self.ask(&args)?;

        let ours = |file: &str| p.files.contains_key(&disk::text(&from.join(file)));
        let mut there = BTreeMap::new();
        for file in each(&said, "there")?.iter().filter(|_| adopt) {
            let path = text(file, "path")?;
            if ours(&text(file, "file")?)
                && let Some(hash) = self.store.hash_in(&to, &path)
            {
                there.insert(path, hash);
            }
        }
        let hold = self.hold()?;
        let (mut new, mut copies) = (Vec::new(), self.store.disk.copies(&self.job, &hold));
        for made in each(&said, "made")? {
            let (name, to) = (text(made, "name")?, text(made, "to")?);
            let good = name.bytes().all(|b| b.is_ascii_digit()) && !name.is_empty();
            if !good || !is_plain(&to) {
                return Err(format!("bad helper output: file {to:?}"));
            }
            if ours(&text(made, "file")?) {
                let hash = copies.file(&self.store.in_tmp(&out)?, name.as_ref())?;
                let from = name.into();
                new.push(New { from, to, hash });
            }
        }
        copies.settle()?;
        self.land(&hold, &to, (&p.plugin, &p.name), new, there, !adopt)
    }

    /// A new folder of the job for what is on its way.
    fn hold(&self) -> Result<Folder, String> {
        let hold = self.job.path(&self.job.dir, "hold");
        let dir = self.store.in_tmp(&self.job.dir)?;
        let name = hold.file_name().unwrap_or_default();
        Ok(self.store.disk.make_new(&dir, name)?)
    }

    fn land(
        &mut self,
        hold: &Folder,
        to: &Path,
        (plugin, pack): (&str, &str),
        new: Vec<New>,
        there: BTreeMap<String, String>,
        undo: bool,
    ) -> Result<(), String> {
        self.job.stopped()?;
        if undo {
            let (store, plugin, pack) = (self.store.clone(), plugin.to_owned(), pack.to_owned());
            let back = move || store.drop_originals(&plugin, &pack);
            self.undos.push(Undo::new(back));
        }
        let set = Set {
            plugin: plugin.into(),
            pack: pack.into(),
            ..Set::default()
        };
        self.store.land(hold, to, set, new, there)
    }

    /// All data of Surge XT from its package, once. Without it the plugin has no wavetables. Trouble is
    /// a note.
    pub fn factory_data(&mut self, from: &Path, plugin: &str, class: &str) -> Result<(), String> {
        let plugin = clean_name(plugin.as_bytes());
        if class != SURGE || !self.store.load()?.has_plugin(&plugin) {
            return Ok(());
        }
        let Some(data) = data_in(from, DEEP) else {
            return Ok(());
        };
        let done = self.put_data(&data, &plugin);
        self.job.stopped()?;
        if let Err(e) = done {
            self.job.note(&format!(
                "The wavetables and patches of {plugin} could not be added: {e}"
            ));
        }
        Ok(())
    }

    fn put_data(&mut self, data: &Path, plugin: &str) -> Result<(), String> {
        let to = self.store.folder_of(&DATA).ok_or("no folder")?;
        if to.is_dir() && self.store.load_sets()?.iter().any(|s| s.is(plugin, "")) {
            return Ok(());
        }
        self.job.step(&format!("Adding the data of {plugin}"))?;
        self.store.room()?;
        let (Some(parent), Some(name)) = (data.parent(), data.file_name()) else {
            return Err("no folder".into());
        };
        let hold = self.hold()?;
        let mut copies = self.store.disk.copies(&self.job, &hold);
        let files = copies.files(&self.store.in_tmp(parent)?, name)?;
        copies.settle()?;
        let one = |(path, hash): (String, String)| New {
            from: Path::new(name).join(&path),
            to: path,
            hash,
        };
        let new = files.into_iter().map(one).collect();
        self.land(&hold, &to, (plugin, ""), new, BTreeMap::new(), true)
    }
}

/// The folder that holds `FACTORY`.
fn data_in(dir: &Path, deep: usize) -> Option<PathBuf> {
    let plain = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    if plain(&dir.join(FACTORY)) {
        return Some(dir.into());
    }
    let all = fs::read_dir(dir).ok().filter(|_| deep > 0)?;
    let mut all = all.flatten().map(|e| e.path()).filter(|path| plain(path));
    all.find_map(|path| data_in(&path, deep - 1))
}

#[cfg(test)]
mod tests;
