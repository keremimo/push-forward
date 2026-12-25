//! While Live is stopped: bundles in and out. And what a cut in the middle of that leaves.

use super::disk::{self, Clock, Done, Fault, below, enter, new_name, path_in, top};
use super::packs::{clean_name, count, free_name};
use super::state::{Pack, Plugin};
use super::state::{READY, REMOVING, RESTART, STAGED, State};
use super::store::{Applied, Homes, Steady, Store};
use crate::files::place::{Folder, Kind};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::mem::take;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// For hashing while Live is stopped, or waits for us.
const HASH_TIME: Duration = Duration::from_secs(20);
/// In tmp/: old bundles. They are deleted when Live is back.
const TRASH: &str = "trash-";
const NOTE: &str = ".json";

/// What `look` has found: path and hash of bundles that have this hash.
type Same = HashSet<(String, String)>;

/// One change of many bundles.
struct Change<'a> {
    store: &'a Store,
    homes: Homes<'a>,
    trash: Trash<'a>,
    /// For hashing.
    clock: Clock,
    /// Live can run: a bundle goes only where none is.
    holes: bool,
    notes: Vec<String>,
    errors: Vec<String>,
    /// A rename had no time any more.
    late: bool,
}

/// Takes bundles out of the way with a rename.
struct Trash<'a> {
    store: &'a Store,
    /// For renames.
    until: Clock,
    /// tmp/trash-..., with its path. Made when it is needed.
    folder: Option<(Folder, PathBuf)>,
    last: u32,
}

/// Written before a bundle leaves its place, beside where it goes: a cut between two renames can need
/// it back.
struct Record {
    from: String,
    /// Its folder, and its name there.
    at: Folder,
    name: OsString,
    /// Name of the folder in tmp/.
    trash: OsString,
    when: (i64, i64, u32),
}

impl Trash<'_> {
    /// Right before each rename of a bundle. Not between old one out and new one in: the place would
    /// stay empty.
    fn late(&self) -> Done {
        #[cfg(test)]
        disk::cut::late()?;
        self.until.late()
    }

    fn folder(&mut self) -> Done<(&Folder, &Path)> {
        if self.folder.is_none() {
            let (tmp, name) = (self.store.tmp()?, new_name(TRASH));
            let folder = self.store.disk.make_new(&tmp, name.as_ref())?;
            self.store.disk.sync(&tmp)?;
            let path = self.store.paths.dir.join("tmp").join(name);
            self.folder = Some((folder, path));
        }
        let (folder, path) = self.folder.as_ref().expect("made");
        Ok((folder, path))
    }

    fn slot(&mut self, name: &OsStr) -> String {
        self.last += 1;
        format!("{}-{}", self.last, name.display())
    }

    /// One that nobody needs again.
    fn take(&mut self, from: &Folder, name: &OsStr) -> Done {
        self.late()?;
        let slot = self.slot(name);
        let disk = &self.store.disk;
        disk.rename(from, name, self.folder()?.0, slot)
    }

    fn record(&mut self, from: &str, at: &Path) -> Done {
        self.last += 1;
        let name = format!("{}{NOTE}", self.last);
        let data = json!({ "from": from, "at": disk::text(at) }).to_string();
        let disk = &self.store.disk;
        disk.write(self.folder()?.0, &name, data.as_bytes())
    }

    /// Nothing in it: it goes.
    fn end(self) {
        if let (Some((_, path)), Ok(tmp)) = (self.folder, self.store.tmp()) {
            let name = path.file_name().unwrap_or_default();
            let _ = self.store.disk.remove_folder(&tmp, name);
        }
    }
}

impl<'a> Change<'a> {
    fn new(store: &'a Store, homes: Homes<'a>, clock: Clock, until: Clock, holes: bool) -> Self {
        Change {
            store,
            homes,
            trash: Trash {
                store,
                until,
                folder: None,
                last: 0,
            },
            clock,
            holes,
            notes: Vec::new(),
            errors: Vec::new(),
            late: false,
        }
    }

    /// false: it went wrong, or there was no time.
    fn went(&mut self, done: Done) -> bool {
        match done {
            Ok(()) => return true,
            Err(Fault::Late) => self.late = true,
            Err(e) => self.errors.push(e.into()),
        }
        false
    }

    /// All the hashing for one plugin, before anything of it moves. `all`: also of one that is in.
    fn look(&self, p: &Plugin, all: bool) -> Done<Same> {
        let mut same = Same::new();
        let mut ask = |path: &str, hash: &str| -> Done<bool> {
            let is = self.homes.same(path, hash, self.clock)?;
            if is {
                same.insert((path.into(), hash.into()));
            }
            Ok(is)
        };
        if !all && (p.phase == RESTART || p.phase == READY) {
            for path in &p.drop {
                ask(path, p.bundles.get(path).map_or("", String::as_str))?;
            }
            return Ok(same);
        }
        for (path, hash) in &p.bundles {
            self.clock.late()?;
            if !ask(path, hash)? && self.homes.is_staged(path) {
                ask(&self.homes.place_of(path), hash)?;
            }
        }
        Ok(same)
    }

    /// Moves the staged bundles of `p` in. One is lost or damaged: `p` goes back to what is there.
    /// Gives false if nothing of `p` is left.
    fn put_in(&mut self, p: &mut Plugin, same: &Same) -> bool {
        let is = |path: &str, hash: &str| same.contains(&(path.into(), hash.into()));
        let mut good = Vec::new();
        let (mut lost, mut moved) = (false, false);
        for (path, hash) in p.bundles.clone() {
            if !self.homes.is_staged(&path) {
                continue;
            }
            let to = self.homes.place_of(&path);
            if is(&path, &hash) {
                good.push(path);
                continue;
            }
            if is(&to, &hash) {
                p.bundles.insert(to, hash); // cut after the rename, before the save
            } else {
                lost = true;
                let back = self.put_back(&to, p.bundles.get(&to).map(String::as_str));
                self.went(back);
            }
            p.bundles.remove(&path);
            let gone = self.take_if_there(&path); // damaged
            self.went(gone);
        }
        for path in good {
            let to = self.homes.place_of(&path);
            let done = match self.homes.there(&to) {
                Err(e) => Err(e),
                Ok(there) if !there || !self.holes && !lost => {
                    let done = self.swap(p, &path, &to, there, same);
                    moved |= done.is_ok();
                    done
                }
                Ok(_) if lost => self.take_if_there(&path).map(|()| {
                    p.bundles.remove(&path);
                }),
                Ok(_) => Ok(()),
            };
            self.went(done);
        }
        if lost {
            self.notes.push(format!(
                "{} could not be replaced: the new files are gone. Install it again.",
                p.name
            ));
            p.version.clear(); // so that Install does it again
            p.drop.clear();
            let homes = &self.homes;
            let there = |path: &str| homes.there(path).unwrap_or(true);
            p.bundles.retain(|path, _| there(path));
            p.classes
                .retain(|_, base| there(&path_in(&homes.store.vst3, base)));
        }
        if !self.waits(p) {
            let new = self.holes && moved; // Live may have started before
            p.phase = if new { RESTART } else { READY }.into();
            if !self.holes && !lost {
                self.drop_old(p, same);
            }
        }
        !p.bundles.is_empty()
    }

    fn waits(&self, p: &Plugin) -> bool {
        self.store.waits(p)
    }

    fn take_if_there(&mut self, path: &str) -> Done {
        match self.homes.at(path) {
            Some((folder, name)) if disk::there(folder, name)? => self.trash.take(folder, name),
            _ => Ok(()),
        }
    }

    /// One staged bundle in, and the one that is there out. After an error that one is back.
    fn swap(&mut self, p: &mut Plugin, path: &str, to: &str, there: bool, same: &Same) -> Done {
        let old_hash = p.bundles.get(to).cloned().unwrap_or_default();
        let ours = same.contains(&(to.into(), old_hash));
        let homes = &self.homes;
        let (Some((from, name)), Some((into, _))) = (homes.at(path), homes.at(to)) else {
            return Err(Fault::Gone(format!("{path}: no such folder")));
        };
        let disk = &self.store.disk;
        if there {
            let (out, slot, at) = self.trash.make_room(into, name, to, ours)?;
            if let Err(e) = disk.rename_too(from, name, into, name) {
                let back = disk.rename_too(&out, slot.as_ref(), into, name);
                return match back {
                    Ok(()) => Err(e),
                    Err(back) => {
                        let both = format!("{}; {}", String::from(e), String::from(back));
                        Err(Fault::Failed(both))
                    }
                };
            }
            if !ours {
                let text = format!(
                    "Your own copy of {} is now {}.",
                    name.display(),
                    at.display()
                );
                self.notes.push(text);
            }
        } else {
            self.trash.late()?;
            disk.rename(from, name, into, name)?;
        }
        if let Some(hash) = p.bundles.remove(path) {
            p.bundles.insert(to.into(), hash);
        }
        Ok(())
    }

    /// Nothing is at `to`, and nothing new can go there: the old one comes back. The one with the hash
    /// of the state, else the one that went last.
    fn put_back(&self, to: &str, hash: Option<&str>) -> Done {
        let Some((into, name)) = self.homes.at(to) else {
            return Ok(());
        };
        if disk::there(into, name)? {
            return Ok(());
        }
        let mut all = self.store.records()?.0;
        all.retain(|r| r.from == to);
        let ours = hash.and_then(|hash| {
            let is = |r: &Record| disk::same_tree(&r.at, &r.name, hash, self.clock);
            all.iter().position(|r| is(r) == Ok(true))
        });
        match all.get(ours.unwrap_or(0)) {
            Some(r) => self.store.disk.rename(&r.at, &r.name, into, name),
            None => Ok(()),
        }
    }

    /// Takes out bundles of ours that the new version does not have. One that stays, by an error or
    /// without time, goes at the next restart.
    fn drop_old(&mut self, p: &mut Plugin, same: &Same) {
        for path in take(&mut p.drop) {
            let hash = p.bundles.get(&path).cloned().unwrap_or_default();
            if same.contains(&(path.clone(), hash)) {
                let done = self.take_if_there(&path);
                if !self.went(done) {
                    p.drop.push(path);
                    continue;
                }
            }
            p.bundles.remove(&path);
        }
    }

    /// It went in, but that was not saved: ours is in its place, whatever the state says of that.
    fn came_in(&self, p: &mut Plugin, same: &Same) {
        for (path, hash) in p.bundles.clone() {
            let (to, homes) = (self.homes.place_of(&path), &self.homes);
            let gone = homes.is_staged(&path) && homes.there(&path) == Ok(false);
            if gone && same.contains(&(to.clone(), hash.clone())) {
                p.bundles.remove(&path);
                p.bundles.insert(to, hash);
            }
        }
    }

    /// Windows plugins are off: the bundles of `p` go to staged/, and come back by `put_in`. The state
    /// is saved first, with both places: a cut leaves one of them full. A changed bundle stays and is
    /// the user's. Gives false if nothing of `p` is left.
    fn take_aside(&mut self, state: &mut State, p: &mut Plugin, same: &Same) -> bool {
        let is = |path: &str, hash: &str| same.contains(&(path.into(), hash.into()));
        self.came_in(p, same);
        self.drop_old(p, same);
        let mut moves = Vec::new();
        for (path, hash) in p.bundles.clone() {
            if self.homes.is_staged(&path) {
                continue;
            }
            let aside = path_in(&self.store.staged, disk::base(&path));
            if self.homes.there(&path) == Ok(false) {
                if p.bundles.contains_key(&aside) {
                    p.bundles.remove(&path); // cut after the rename
                }
                continue;
            }
            if !is(&path, &hash) {
                self.notes.push(stays(&path));
                p.bundles.remove(&path);
                continue;
            }
            let newer = p.bundles.get(&aside).is_some_and(|new| is(&aside, new));
            if newer {
                let gone = self.take_if_there(&path);
                if self.went(gone) {
                    p.bundles.remove(&path);
                }
                continue;
            }
            // left by a cut, or damaged
            match self.homes.there(&aside) {
                Ok(true) => {
                    let gone = self.take_if_there(&aside);
                    if !self.went(gone) {
                        continue;
                    }
                    if p.bundles.contains_key(&aside) {
                        p.version.clear(); // so that Install does it again
                    }
                }
                Ok(false) => {}
                Err(e) => {
                    self.went(Err(e));
                    continue;
                }
            }
            p.bundles.insert(aside, hash);
            moves.push(path);
        }
        if self.waits(p) {
            p.phase = STAGED.into();
        }
        if moves.is_empty() || !self.save(state, p.clone(), true) {
            return !p.bundles.is_empty();
        }
        for path in moves {
            let aside = path_in(&self.store.staged, disk::base(&path));
            let homes = &self.homes;
            let done = self.trash.late().and_then(|()| {
                let (Some((from, name)), Some((to, _))) = (homes.at(&path), homes.at(&aside))
                else {
                    return Err(Fault::Gone(format!("{path}: no such folder")));
                };
                self.store.disk.rename(from, name, to, name)
            });
            if self.went(done) {
                p.bundles.remove(&path);
            }
        }
        true
    }

    /// Takes the bundles of `p` out. A changed one stays and is the user's. Gives false if nothing of
    /// `p` is left.
    fn take_out(&mut self, p: &mut Plugin, same: &Same) -> bool {
        self.came_in(p, same);
        for (path, hash) in p.bundles.clone() {
            let done = match self.homes.there(&path) {
                Ok(true) if self.homes.is_staged(&path) || same.contains(&(path.clone(), hash)) => {
                    self.take_if_there(&path)
                }
                Ok(true) => {
                    self.notes.push(stays(&path));
                    Ok(())
                }
                Ok(false) => Ok(()),
                Err(e) => Err(e),
            };
            if self.went(done) {
                p.bundles.remove(&path);
            }
        }
        !p.bundles.is_empty()
    }

    /// Its bundles have moved: `p` replaces its entry, or that goes. One save for each plugin: an old
    /// bundle is in the trash until the state knows. false: it could not be saved.
    fn save(&mut self, state: &mut State, p: Plugin, stays: bool) -> bool {
        if let Some(i) = state.plugins.iter().position(|q| q.id == p.id) {
            match stays {
                true => state.plugins[i] = p,
                false => _ = state.plugins.remove(i),
            }
        }
        let synced = self.homes.sync();
        self.went(synced);
        let saved = self.store.save(state);
        self.errors.extend(saved.clone().err());
        saved.is_ok()
    }

    fn end(self, newest: Vec<String>) -> Applied {
        self.trash.end();
        Applied {
            notes: self.notes,
            error: self.errors.join("; "),
            newest,
        }
    }
}

impl Trash<'_> {
    /// Makes room at `path`. Ours goes to the trash. The user's goes to replaced/ under a free name:
    /// what is in there is never overwritten or deleted. Gives where it is now.
    fn make_room(
        &mut self,
        folder: &Folder,
        name: &OsStr,
        path: &str,
        ours: bool,
    ) -> Done<(Folder, String, PathBuf)> {
        let store = self.store;
        let (out, slot, at) = if ours {
            let slot = self.slot(name);
            let (folder, at) = self.folder()?;
            let folder = folder.again().map_err(|e| disk::fault(name, e))?;
            (folder, slot, at.to_owned())
        } else {
            let keep = store.disk.make(&top(&store.paths.dir)?, "replaced")?;
            let base = disk::base(path);
            let (stem, end) = base.split_at(base.len().saturating_sub(super::bundles::END.len()));
            let mut trouble = None;
            let taken = |name: &str| {
                let there = disk::there(&keep, format!("{name}{end}"));
                there.unwrap_or_else(|e| {
                    trouble = Some(e);
                    false
                })
            };
            let slot = format!("{}{end}", free_name(stem, taken));
            if let Some(e) = trouble {
                return Err(e);
            }
            (keep, slot, store.paths.dir.join("replaced"))
        };
        let at = at.join(&slot);
        self.record(path, &at)?;
        self.late()?; // after the slow sync of the record
        store.disk.rename(folder, name, &out, &slot)?;
        Ok((out, slot, at))
    }
}

impl Store {
    pub(super) fn waits(&self, p: &Plugin) -> bool {
        let mut paths = p.bundles.keys();
        paths.any(|path| disk::parent(path) == self.staged)
    }

    /// What has left its place and is still where it went, the newest first. And the folders in tmp/
    /// with a record that cannot be read: we do not know if we need them.
    fn records(&self) -> Done<(Vec<Record>, HashSet<OsString>)> {
        let (mut all, mut unknown) = (Vec::new(), HashSet::new());
        let dir = top(&self.paths.dir)?;
        let tmp = match enter(&dir, "tmp") {
            Err(Fault::Gone(_)) => return Ok((all, unknown)),
            tmp => tmp?,
        };
        for trash in trash_in(&tmp)? {
            let folder = enter(&tmp, &trash)?;
            for (note, _) in folder.names().map_err(|e| disk::fault(&trash, e))? {
                let Some(n) = note.to_str().and_then(|n| n.strip_suffix(NOTE)) else {
                    continue;
                };
                match self.read_record(&dir, &folder, &trash, &note, n) {
                    Ok(record) => all.extend(record),
                    Err(Fault::Failed(_)) => _ = unknown.insert(trash.clone()),
                    Err(_) => {} // not one of ours
                }
            }
        }
        all.sort_by_key(|r| std::cmp::Reverse(r.when));
        Ok((all, unknown))
    }

    /// None: what it tells of is not there any more.
    fn read_record(
        &self,
        dir: &Folder,
        folder: &Folder,
        trash: &OsStr,
        note: &OsStr,
        n: &str,
    ) -> Done<Option<Record>> {
        let odd = || Fault::Odd(format!("{} is no record of ours", note.display()));
        let data = disk::read(folder, note)?;
        let data: Value = serde_json::from_slice(&data).map_err(|_| odd())?;
        let text = |key: &str| data[key].as_str().ok_or_else(odd);
        let (from, at) = (text("from")?, Path::new(text("at")?));
        let at = below(&self.paths.dir, at).map_err(Fault::Odd)?;
        let (at, name) = match at[..] {
            [tmp, one, name] if tmp == "tmp" && one == trash => {
                (enter(&enter(dir, tmp)?, one)?, name)
            }
            [keep, name] if keep == "replaced" => (enter(dir, keep)?, name),
            _ => return Err(odd()),
        };
        if !disk::there(&at, name)? {
            return Ok(None);
        }
        let when = folder.look(note).map_err(|e| disk::fault(note, e))?;
        Ok(Some(Record {
            from: from.into(),
            at,
            name: name.into(),
            trash: trash.into(),
            when: (
                when.st_mtime,
                when.st_mtime_nsec as i64,
                n.parse().unwrap_or(0),
            ),
        }))
    }

    /// Keeps a folder whose bundle may be the last copy: its place is empty and the new one is not in
    /// yet.
    fn empty_trash(&self, state: &State) -> Done {
        let tmp = match enter(&top(&self.paths.dir)?, "tmp") {
            Err(Fault::Gone(_)) => return Ok(()),
            tmp => tmp?,
        };
        let homes = Homes::open(self)?;
        let (records, mut keep) = self.records()?;
        for r in records {
            let staged = path_in(&self.staged, disk::base(&r.from));
            let waits = |p: &Plugin| p.phase == STAGED && p.bundles.contains_key(&staged);
            if state.plugins.iter().any(waits) && !homes.there(&r.from)? {
                keep.insert(r.trash);
            }
        }
        let mut done = Ok(());
        for name in trash_in(&tmp)? {
            if !keep.contains(&name) {
                done = done.and(self.delete_trash(&tmp, &name));
            }
        }
        done
    }

    /// What no plugin waits for: nobody would ever put it in.
    fn empty_staged(&self, state: &State) -> Done {
        let staged = match enter(&top(&self.paths.dir)?, "staged") {
            Err(Fault::Gone(_)) => return Ok(()),
            staged => staged?,
        };
        let mut done = Ok(());
        for (name, _) in staged
            .names()
            .map_err(|e| disk::fault("staged".as_ref(), e))?
        {
            let path = name.to_str().map(|name| path_in(&self.staged, name));
            let waits = |p: &Plugin| path.as_ref().is_some_and(|at| p.bundles.contains_key(at));
            if !state.plugins.iter().any(waits) {
                done = done.and(self.disk.remove_tree(&staged, &name));
            }
        }
        done
    }

    /// Records first: after a cut none may tell of a bundle that is half gone.
    fn delete_trash(&self, tmp: &Folder, name: &OsStr) -> Done {
        let folder = enter(tmp, name)?;
        for (note, _) in folder.names().map_err(|e| disk::fault(name, e))? {
            if note.to_string_lossy().ends_with(NOTE) {
                self.disk.remove_tree(&folder, &note)?;
            }
        }
        self.disk.remove_tree(tmp, name)
    }

    /// After a restart, when Live is back: old bundles, sets of plugins that are gone.
    pub fn tidy(&self) -> Applied {
        let _mine = self.take();
        let mut out = Applied::default();
        let done = self.load_finished().and_then(|mut state| {
            let wine = self.wine_goes(&mut state, &mut out.notes);
            let dropped = join(wine, self.drop_packs(&mut state, &mut out.notes));
            join(dropped, self.empty_trash(&state).map_err(String::from))
        });
        let done = join(done, self.tidy_links(true));
        out.error = done.err().unwrap_or_default();
        out
    }

    /// The state for an install: nothing half done is in it. A set that cannot go now stays marked and
    /// does not count. With notes.
    pub fn settled(&self) -> Result<(State, Vec<String>), String> {
        let _mine = self.take();
        let mut state = self.load_finished()?;
        let mut notes = Vec::new();
        if let Err(e) = self.drop_packs(&mut state, &mut notes) {
            crate::log::line(&format!("plugins: {e}"));
        }
        Ok((state, notes))
    }

    /// Deletes the marked sets.
    fn drop_packs(&self, state: &mut State, notes: &mut Vec<String>) -> Result<(), String> {
        let mut done = Ok(());
        for Pack { plugin, name, .. } in state.packs.clone().into_iter().filter(|p| p.removing) {
            let next = state.clone();
            match self.remove_set(state, next, &plugin, &name) {
                Ok(0) => {}
                Ok(kept) => notes.push(format!(
                    "{plugin}: {} from {name} stay, because you changed them.",
                    count(kept, "preset")
                )),
                Err(e) => done = join(done, Err(e)),
            }
        }
        done
    }

    /// Bundles with an empty place, from staged/, else the old one. Limit of 20 s. Changes no presets
    /// and deletes nothing.
    pub fn fill_empty(&self) -> Applied {
        let _mine = self.take();
        let clock = Clock(Some(Instant::now() + HASH_TIME));
        let filled = self.load().and_then(|mut state| {
            let filled = self.fill(&mut state, clock, true);
            Ok(filled?)
        });
        filled.unwrap_or_else(|error| Applied {
            error,
            ..Applied::default()
        })
    }

    /// A cut between two renames left no bundle at all. `only`: not the plugins without such a place.
    fn fill(&self, state: &mut State, clock: Clock, only: bool) -> Done<Applied> {
        let go = self.windows_go();
        let waits = |p: &&Plugin| p.phase == STAGED && self.waits(p) && (go || !self.is_windows(p));
        if !state.plugins.iter().any(|p| waits(&p)) {
            return Ok(Applied::default());
        }
        let homes = Homes::to_put_in(self)?;
        let mut change = Change::new(self, homes, clock, Clock(None), true);
        for old in state.plugins.clone().iter().filter(waits) {
            if only && !change.homes.has_empty(old)? {
                continue;
            }
            let same = match change.look(old, false) {
                Ok(same) => same,
                Err(Fault::Late) => {
                    crate::log::line(&format!("plugins: no time to look at {}", old.name));
                    continue; // `clean_up` comes after us and has time
                }
                Err(e) => {
                    change.unknown(old, e);
                    continue;
                }
            };
            let mut p = old.clone();
            let stays = change.put_in(&mut p, &same);
            if !stays || p != *old {
                change.save(state, p, stays);
            }
        }
        Ok(change.end(Vec::new()))
    }

    /// At the start, after `fill_empty`: all that a cut left. No helper of a job may run any more.
    pub fn clean_up(&self) -> Applied {
        let _mine = self.take();
        let mut out = Applied::default();
        if let Err(error) = self.load() {
            out.error = error;
            return out; // we do not know what is ours
        }
        let done = self.load_finished().and_then(|mut state| {
            let filled = self.forget_lost(&mut state).and_then(|()| {
                let filled = self.fill(&mut state, Clock(None), false)?;
                out.notes = filled.notes;
                match filled.error.is_empty() {
                    true => Ok(()),
                    false => Err(filled.error),
                }
            });
            let good = filled.is_ok();
            let done = join(filled, self.drop_packs(&mut state, &mut out.notes));
            // else the trash may hold the last copy of a bundle
            match good {
                true => {
                    let rest = self.empty_trash(&state);
                    let rest = rest.and_then(|()| self.empty_staged(&state));
                    join(done, rest.map_err(String::from))
                }
                false => done,
            }
        });
        let done = join(done, self.clear_jobs().map_err(String::from));
        let done = join(done, self.tidy_links(false));
        out.error = done.err().unwrap_or_default();
        out
    }

    /// A plugin is saved before it gets its place. A cut between the two: it is not there, so it is
    /// not ours. Its sets stay.
    fn forget_lost(&self, state: &mut State) -> Result<(), String> {
        let homes = Homes::open(self)?;
        let mut left = Vec::new();
        for mut p in state.plugins.clone() {
            if p.phase == RESTART {
                let mut there = BTreeMap::new();
                for (path, hash) in take(&mut p.bundles) {
                    if homes.there(&path)? {
                        there.insert(path, hash);
                    }
                }
                p.bundles = there;
                if p.bundles.is_empty() {
                    continue;
                }
            }
            left.push(p);
        }
        if left == state.plugins {
            return Ok(());
        }
        state.plugins = left;
        self.save(state)
    }

    /// Empties tmp/, but not the trash.
    fn clear_jobs(&self) -> Done {
        let tmp = match enter(&top(&self.paths.dir)?, "tmp") {
            Err(Fault::Gone(_)) => return Ok(()),
            tmp => tmp?,
        };
        let mut done = Ok(());
        for (name, _) in tmp.names().map_err(|e| disk::fault("tmp".as_ref(), e))? {
            if !is_trash(&name) {
                done = done.and(self.disk.remove_tree(&tmp, &name));
            }
        }
        done
    }
}

impl Change<'_> {
    fn all_staged(&self, p: &Plugin) -> bool {
        p.bundles.keys().all(|path| self.homes.is_staged(path))
    }
}

impl Homes<'_> {
    /// A staged bundle has nothing in its place.
    fn has_empty(&self, p: &Plugin) -> Done<bool> {
        for path in p.bundles.keys().filter(|path| self.is_staged(path)) {
            if !self.there(&self.place_of(path))? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Change<'_> {
    /// We could not read it: that says nothing about it, so nothing changes.
    fn unknown(&mut self, p: &Plugin, e: Fault) {
        crate::log::line(&format!("plugins: {}: {}", p.name, String::from(e)));
        self.notes.push(format!(
            "{} could not be read, so it did not change. Press Restart Live again.",
            p.name
        ));
    }
}

impl Steady {
    /// Staged bundles in, removed ones out. Hashing ends after 20 s, and no rename begins after
    /// `until`. A plugin with trouble or without time stays as it is, for the next restart. The slow
    /// rest is for `tidy`.
    pub fn apply(self, until: Instant) -> Applied {
        self.store.disk.at_once.store(true, Ordering::Relaxed);
        let done = match &self.trouble {
            Some(why) => Err(why.clone()),
            None => self.store.apply_all(until),
        };
        done.unwrap_or_else(|error| Applied {
            error,
            ..Applied::default()
        })
    }
}

impl Store {
    /// `apply` sees the makers' bundles in their places, never ours of a link.
    fn apply_all(&self, until: Instant) -> Result<Applied, String> {
        let clock = Clock(Some(until));
        let done = self.links_out(&self.load()?, clock);
        let done = done.map_err(String::from).and_then(|()| self.apply(until));
        let links = self.links_in(clock);
        match (done, links) {
            (Ok(mut done), Err(e)) => {
                let both = join(
                    Err(e),
                    match done.error.is_empty() {
                        true => Ok(()),
                        false => Err(done.error),
                    },
                );
                done.error = both.err().unwrap_or_default();
                Ok(done)
            }
            (done, _) => done,
        }
    }

    fn apply(&self, until: Instant) -> Result<Applied, String> {
        let before = self.load()?;
        let mut state = before.clone();
        let stop = until.min(Instant::now() + HASH_TIME);
        #[cfg(test)]
        let stop = disk::cut::hash_time().map_or(stop, |time| until.min(Instant::now() + time));
        let (on, go) = (self.switch().on, self.windows_go());
        let is_off = |p: &Plugin| p.phase != REMOVING && !go && self.is_windows(p);
        let mut all = before.plugins.iter();
        let homes = if !on && all.any(|p| is_off(p) && self.in_place(p)) {
            Homes::make(self)?
        } else if before.plugins.iter().any(|p| p.phase == STAGED) {
            Homes::to_put_in(self)?
        } else {
            Homes::open(self)?
        };
        let clocks = (Clock(Some(stop)), Clock(Some(until)));
        let mut change = Change::new(self, homes, clocks.0, clocks.1, false);
        let mut late = Vec::new();
        for old in &before.plugins {
            let mut p = old.clone();
            let off = is_off(&p);
            let aside = off && !on && (self.in_place(&p) || !change.all_staged(&p));
            let stays_out = off && !aside && (!on || p.phase == STAGED);
            if stays_out || !aside && p.phase == READY && p.drop.is_empty() {
                continue;
            }
            let same = match change.look(old, aside) {
                Ok(same) => same,
                Err(Fault::Late) => {
                    late.push(p.name);
                    continue;
                }
                Err(e) => {
                    change.unknown(old, e);
                    continue;
                }
            };
            change.late = false;
            let mut stays = true;
            match p.phase.as_str() {
                _ if aside => stays = change.take_aside(&mut state, &mut p, &same),
                RESTART | READY => {
                    p.phase = READY.into();
                    change.drop_old(&mut p, &same);
                }
                STAGED => stays = change.put_in(&mut p, &same),
                REMOVING => {
                    stays = change.take_out(&mut p, &same);
                    if !stays {
                        state.drop_recipe_packs(&p);
                    }
                }
                _ => continue, // of another release
            }
            if change.late {
                late.push(p.name.clone());
            }
            if aside || !stays || p != *old {
                change.save(&mut state, p, stays);
            }
        }
        if !late.is_empty() {
            change.notes.push(format!(
                "There was not enough time for {}. Press Restart Live again.",
                late.join(", ")
            ));
        }
        let mut out = change.end(Vec::new());
        out.set_newest(&before, &state);
        Ok(out)
    }
}

impl Store {
    /// All Windows plugins and their sets of recipes. None is in the plugin folder.
    pub(super) fn drop_windows(
        &self,
        state: &mut State,
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        let homes = Homes::open(self)?;
        let mut change = Change::new(self, homes, Clock(None), Clock(None), false);
        for old in state.plugins.clone().iter().filter(|p| self.is_windows(p)) {
            let mut p = old.clone();
            let stays = change.take_out(&mut p, &Same::new());
            if !stays {
                state.drop_recipe_packs(&p);
            }
            change.save(state, p, stays);
        }
        let done = change.end(Vec::new());
        notes.extend(done.notes);
        match done.error.is_empty() {
            true => Ok(()),
            false => Err(done.error),
        }
    }
}

fn stays(path: &str) -> String {
    let name = disk::base(path);
    format!("{name} was changed, so it stays. Push Manager does not manage it any more.")
}

impl State {
    /// Marks them. In the same save as the plugin: a cut must not leave presets that nobody removes.
    fn drop_recipe_packs(&mut self, p: &Plugin) {
        let plugin = clean_name(p.name.as_ref());
        for pack in &mut self.packs {
            pack.removing |= pack.plugin == plugin && pack.source == "recipe";
        }
    }
}

fn is_trash(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with(TRASH)
}

fn trash_in(tmp: &Folder) -> Done<Vec<OsString>> {
    let all = tmp.names().map_err(|e| disk::fault("tmp".as_ref(), e))?;
    let trash = all
        .into_iter()
        .filter(|(name, kind)| *kind == Kind::Folder && is_trash(name));
    Ok(trash.map(|(name, _)| name).collect())
}

/// Both errors, if there are two.
pub(super) fn join(a: Result<(), String>, b: Result<(), String>) -> Result<(), String> {
    match (a, b) {
        (Err(a), Err(b)) => Err(format!("{a}; {b}")),
        (a, b) => a.and(b),
    }
}
