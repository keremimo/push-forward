//! Sets of presets in the User Library.

use super::disk::{self, Done, Fault, below, enter, top};
use super::job::Job;
use super::state::{Pack, Pending, State};
use super::store::{Change, Store, Undo};
use crate::files::place::{Folder, Kind};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Bytes of a name. Room for `TEMP`.
const LONGEST: usize = 200;
/// Of a folder that is not finished.
const TEMP: &str = ".push-hack-new";
const PRESET: &str = ".vstpreset";
/// In the User Library.
pub const ROOT: &str = "Plugin Presets";

/// "1 preset", "2 presets".
pub fn count(n: u64, what: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {what}{s}")
}

/// One safe name. The same again when it is given one of its own.
pub fn clean_name(name: &[u8]) -> String {
    let mut out = String::new();
    let mut bad = false; // many wrong bytes in a row are one "_"
    for part in name.utf8_chunks() {
        for c in part.valid().chars() {
            bad = false;
            match c {
                '/' | '\\' => out.push('-'),
                c if c.is_control() => {}
                c => out.push(c),
            }
        }
        if !part.invalid().is_empty() && !std::mem::replace(&mut bad, true) {
            out.push('_');
        }
    }
    loop {
        let mut next = cut(out.trim().trim_start_matches('.'), LONGEST);
        let at = next.len().checked_sub(TEMP.len());
        let end = at.and_then(|at| next.get(at..));
        if end.is_some_and(|end| end.eq_ignore_ascii_case(TEMP)) {
            next = &next[..next.len() - TEMP.len()];
        }
        if next == out {
            break;
        }
        out = next.into();
    }
    match out.is_empty() {
        true => "Unnamed".into(),
        false => out,
    }
}

/// To `n` bytes, not inside a letter.
fn cut(text: &str, n: usize) -> &str {
    match text.len() <= n {
        true => text,
        false => text[..text.floor_char_boundary(n)].trim(),
    }
}

/// `name`, or the first of "name (2)", "name (3)" that is not taken.
pub fn free_name(name: &str, mut taken: impl FnMut(&str) -> bool) -> String {
    let mut free = name.to_owned();
    for n in 2.. {
        if !taken(&free) {
            break;
        }
        let number = format!(" ({n})");
        free = format!("{}{number}", cut(name, LONGEST - number.len()));
    }
    free
}

/// `pack` got its name from this name of a recipe.
pub fn is_pack_of(pack: &str, name: &str) -> bool {
    let rest = pack.strip_prefix(&clean_name(name.as_bytes()));
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
}

fn same_letters(a: &str, b: &str) -> bool {
    let fold = |text: &str| text.to_uppercase().to_lowercase();
    fold(a) == fold(b)
}

impl Pending {
    /// Written by us.
    fn is_good(&self) -> bool {
        let same = |name: &str| clean_name(name.as_bytes()) == name;
        self.folder.strip_suffix(TEMP).is_some_and(same) && same(&self.plugin) && same(&self.name)
    }
}

impl State {
    fn taken(&self, plugin: &str, name: &str) -> bool {
        let mut all = self.packs.iter();
        all.any(|p| p.plugin == plugin && same_letters(&p.name, name))
    }

    /// Also when the user had the name, and ours got " (2)".
    pub fn has_recipe_pack(&self, plugin: &str, name: &str) -> bool {
        let plugin = clean_name(plugin.as_bytes());
        let is = |p: &Pack| p.plugin == plugin && p.source == "recipe" && !p.removing;
        self.packs
            .iter()
            .any(|p| is(p) && is_pack_of(&p.name, name))
    }

    /// Those of `paths` that a set of ours has, each once, and not in `own`.
    fn only_shared(&self, paths: &[String], own: &BTreeMap<String, String>) -> Vec<String> {
        if paths.is_empty() {
            return Vec::new();
        }
        let ours = self.packs.iter().flat_map(|p| p.files.keys());
        let mut ours: HashSet<_> = ours.filter(|path| !own.contains_key(*path)).collect();
        let shared = paths.iter().filter(|path| ours.remove(path));
        shared.cloned().collect()
    }

    /// Forgets paths that no other set has any more.
    fn drop_shares(&mut self) {
        for i in 0..self.packs.len() {
            let p = &self.packs[i];
            self.packs[i].shares = self.only_shared(&p.shares, &p.files);
        }
    }

    /// The user took this set of a recipe away: the page does not ask for it again.
    fn remember(&mut self, plugin: &str, name: &str) {
        for p in &mut self.plugins {
            let known = p.removed_packs.iter().any(|pack| pack == name);
            if clean_name(p.name.as_bytes()) == plugin && !known {
                p.removed_packs.push(name.into());
            }
        }
    }
}

impl Store {
    pub(super) fn preset_root(&self) -> PathBuf {
        self.paths.library.join(ROOT)
    }

    /// A folder below the root of the sets. No link on the way.
    fn presets(&self, names: &[&OsStr]) -> Done<Folder> {
        let mut folder = enter(&top(&self.paths.library)?, ROOT)?;
        for name in names {
            folder = enter(&folder, name)?;
        }
        Ok(folder)
    }

    /// The folder of one plugin, and if it is new.
    fn make_presets(&self, plugin: &str) -> Done<(Folder, bool)> {
        let (library, hidden) = (top(&self.paths.library)?, self.tmp()?);
        let (root, _) = self.disk.make_for_user(&library, ROOT.as_ref(), &hidden)?;
        self.disk.make_for_user(&root, plugin.as_ref(), &hidden)
    }

    /// The names of the files. Anything but plain presets is an error: user ableton writes there.
    fn preset_files(from: &Folder) -> Done<Vec<OsString>> {
        let mut names = Vec::new();
        let all = from.names().map_err(|e| disk::fault(".".as_ref(), e))?;
        for (name, kind) in all {
            let good = name.to_str().is_some_and(|name| name.ends_with(PRESET));
            if kind != Kind::File || !good {
                let text = format!("{} is not a plain preset file", name.display());
                return Err(Fault::Odd(text));
            }
            names.push(name);
        }
        Ok(names)
    }

    /// Copies the files of `from` to a new set. "" or no files: all of them are in the User Library.
    /// Then it is still a set, or the one of that name, class and source if there is one. Else a used
    /// name gets " (2)". `p.shares`: paths of `same`, we keep those of ours. An error leaves nothing.
    pub fn add_pack(
        self: &Arc<Self>,
        job: &Job,
        mut p: Pack,
        from: &Path,
    ) -> Result<(Pack, Undo), String> {
        let _mine = self.take();
        let old = self.load_finished()?;
        p.plugin = clean_name(p.plugin.as_bytes());
        p.name = clean_name(p.name.as_bytes());
        p.files.clear();
        p.shares = old.only_shared(&p.shares, &p.files);
        let files = match from.as_os_str().is_empty() {
            true => None,
            false => {
                let from = self.in_tmp(from)?;
                let names = Self::preset_files(&from)?;
                (!names.is_empty()).then_some((from, names))
            }
        };
        let Some((from, names)) = files else {
            return self.add_same(old, p);
        };
        let (folder, new) = self.make_presets(&p.plugin)?;
        let added = self.add_files(job, &old, &mut p, &folder, &from, &names);
        if let Err(e) = added {
            if new {
                self.prune(&[p.plugin.as_ref()]);
            }
            return Err(e);
        }
        let undo = self.undo_new(&p);
        Ok((p, undo))
    }

    /// A set without files of its own.
    fn add_same(self: &Arc<Self>, old: State, mut p: Pack) -> Result<(Pack, Undo), String> {
        if p.same == 0 {
            return Err("there are no presets to add".into());
        }
        let same = |name: &str| {
            // not one that goes: the next `tidy` would take this one too
            let is = |q: &Pack| !q.removing && q.class_id == p.class_id && q.source == p.source;
            old.pack(&p.plugin, name).filter(|i| is(&old.packs[*i]))
        };
        let taken = |name: &str| same(name).is_none() && old.taken(&p.plugin, name);
        let name = free_name(&p.name, taken);
        let there = same(&name);
        p.name = name;
        let mut next = old;
        let Some(i) = there else {
            next.packs.push(p.clone());
            self.save(&next)?;
            let undo = self.undo_new(&p);
            return Ok((p, undo));
        };
        let was = next.packs[i].clone();
        let all = [&was.shares[..], &p.shares].concat();
        let shares = next.only_shared(&all, &was.files);
        if shares.len() == was.shares.len() {
            return Ok((was, Undo::new(|| Ok(()))));
        }
        let now = &mut next.packs[i];
        now.same = now.same.max(shares.len() as u64);
        now.shares = shares;
        let now = now.clone();
        self.save(&next)?;
        let store = self.clone();
        let undo = move || {
            store.change(|state| match state.pack(&was.plugin, &was.name) {
                Some(i) => {
                    state.packs[i] = was;
                    Change::Save(())
                }
                None => Change::Same(()),
            })
        };
        Ok((now, Undo::new(undo)))
    }

    fn undo_new(self: &Arc<Self>, p: &Pack) -> Undo {
        let (store, plugin, name) = (self.clone(), p.plugin.clone(), p.name.clone());
        Undo::new(move || store.take_pack(&plugin, &name, false).map(drop))
    }

    /// Saves what it will do, writes a hidden folder, saves the set, gives the folder its name, clears
    /// the note. `finish_set` does the rest after a cut at any point.
    fn add_files(
        &self,
        job: &Job,
        old: &State,
        p: &mut Pack,
        folder: &Folder,
        from: &Folder,
        names: &[OsString],
    ) -> Result<(), String> {
        p.name = free_in(folder, &p.name, "", |name| old.taken(&p.plugin, name))?;
        // a hidden name in use is the user's: `finish_set` took ours away
        let temp = free_in(folder, &p.name, TEMP, |_| false)? + TEMP;
        let mut noted = old.clone();
        noted.pending = Some(Pending {
            plugin: p.plugin.clone(),
            name: p.name.clone(),
            folder: temp.clone(),
        });
        let mut made = false;
        let added = (|| {
            self.save(&noted)?;
            let to = self.disk.make_new(folder, temp.as_ref())?;
            made = true;
            let mut copies = self.disk.copies(job, &to);
            let home = self.preset_root().join(&p.plugin).join(&p.name);
            for name in names {
                let hash = copies.file(from, name)?;
                p.files.insert(disk::text(&home.join(name)), hash);
            }
            // last: until here nobody else could change a name in it
            self.disk.user.give(&to, 0o755);
            copies.settle()?;
            let mut state = noted.clone();
            state.packs.push(p.clone());
            self.save(&state)?;
            self.name_set(&mut state, old.packs.len(), folder)?;
            *p = state.packs.swap_remove(old.packs.len());
            Ok(state)
        })();
        let state = match added {
            Ok(state) => state,
            Err(e) => {
                let back = self.take_files_back(old, &noted, folder, made);
                return Err(match back {
                    Ok(()) => e,
                    Err(back) => format!("{e}; {back}"),
                });
            }
        };
        // it is there and listed. With the note still there the next `finish_set` does this
        if self.disk.sync(folder).is_ok() {
            let mut done = state;
            done.packs.push(p.clone());
            done.pending = None;
            let _ = self.save(&done);
        }
        Ok(())
    }

    /// Gives the hidden folder the name of set `i`. Somebody has that name by now: the next free one,
    /// saved first.
    fn name_set(&self, state: &mut State, i: usize, folder: &Folder) -> Result<(), String> {
        let mut p = state.pending.clone().ok_or("no set to finish")?;
        if disk::there(folder, &p.name)? {
            let name = free_in(folder, &p.name, "", |name| state.taken(&p.plugin, name))?;
            let home = self.preset_root().join(&p.plugin).join(&name);
            let files = std::mem::take(&mut state.packs[i].files);
            let moved = files.into_iter().map(|(path, hash)| {
                let path = home.join(disk::base(&path));
                (disk::text(&path), hash)
            });
            state.packs[i].files = moved.collect();
            state.packs[i].name.clone_from(&name);
            p.name = name;
            state.pending = Some(p.clone());
            self.save(state)?;
        }
        Ok(self.disk.rename(folder, &p.folder, folder, &p.name)?)
    }

    /// The set out of the state first, then its files, then the note.
    fn take_files_back(
        &self,
        old: &State,
        noted: &State,
        folder: &Folder,
        made: bool,
    ) -> Result<(), String> {
        let temp = noted.pending.as_ref().map(|p| p.folder.as_str());
        if let Some(temp) = temp.filter(|_| made) {
            if let Err(e) = self.save(noted) {
                let now = self.load().map_err(|_| e.clone())?;
                let listed = now.pending.as_ref();
                if listed.is_some_and(|p| now.pack(&p.plugin, &p.name).is_some()) {
                    return Err(e); // `finish_set` takes it from here
                }
            }
            self.disk.remove_tree(folder, temp)?;
        }
        self.save(old)
    }

    /// Ends what a cut left: the hidden folder gets its name if its set is listed, else it goes.
    pub(super) fn finish_set(&self, state: &mut State) -> Result<(), String> {
        let Some(p) = state.pending.clone() else {
            return Ok(());
        };
        if !p.is_good() {
            let file = self.paths.dir.join("state.json");
            return Err(format!("{}: bad pending entry", file.display()));
        }
        let folder = match self.presets(&[p.plugin.as_ref()]) {
            Err(Fault::Gone(_)) => None,
            folder => Some(folder?),
        };
        if let Some(folder) = &folder {
            let is_folder = match folder.open(p.folder.as_ref()) {
                Ok(_) => true,
                // it has its name already, or the user put something else there
                Err(rustix::io::Errno::NOENT) => false,
                Err(e) => match disk::fault(p.folder.as_ref(), e) {
                    Fault::Odd(_) => false,
                    e => return Err(e.into()),
                },
            };
            if is_folder {
                match state.pack(&p.plugin, &p.name) {
                    Some(i) => self.name_set(state, i, folder)?,
                    None => self.disk.remove_tree(folder, &p.folder)?,
                }
            }
            self.disk.sync(folder)?;
        }
        state.pending = None;
        self.save(state)
    }

    /// The user takes a set away. Some: files that they had changed, and that stay. None: no such
    /// set of ours.
    pub fn remove_pack(&self, plugin: &str, name: &str) -> Result<Option<u64>, String> {
        self.take_pack(plugin, name, true)
    }

    fn take_pack(&self, plugin: &str, name: &str, by_user: bool) -> Result<Option<u64>, String> {
        let _mine = self.take();
        let mut state = self.load_finished()?;
        let Some(i) = state.pack(plugin, name) else {
            return Ok(None);
        };
        let mut next = state.clone();
        if by_user && state.packs[i].source == "recipe" {
            next.remember(plugin, name); // saved with the removal
        }
        self.remove_set(&mut state, next, plugin, name).map(Some)
    }

    /// Deletes the files of a set that did not change, then empty folders. `next`: what the first save
    /// brings too. `state` is what is saved, also after an error. Gives how many stay: they are the
    /// user's now. Can run again after a cut.
    pub(super) fn remove_set(
        &self,
        state: &mut State,
        mut next: State,
        plugin: &str,
        name: &str,
    ) -> Result<u64, String> {
        let i = next
            .pack(plugin, name)
            .ok_or_else(|| format!("there is no pack {name} for {plugin}"))?;
        // all folders first: one bad path, and nothing goes
        let root = self.preset_root();
        let mut folders = HashMap::new(); // None: gone
        for path in next.packs[i].files.keys() {
            let names = below(&root, path.as_ref())?;
            let Some((_, names)) = names.split_last().filter(|(_, names)| !names.is_empty()) else {
                return Err(format!("{path} is outside the packs"));
            };
            let folder = disk::parent(path);
            if folders.contains_key(folder) {
                continue;
            }
            let opened = match self.presets(names) {
                Err(Fault::Gone(_)) => None,
                opened => Some(opened?),
            };
            folders.insert(folder.to_owned(), opened);
        }
        let look = |path: &str, hash: &str| -> Done<(bool, bool)> {
            let name = OsStr::new(disk::base(path));
            match folders.get(disk::parent(path)) {
                Some(Some(folder)) if disk::there(folder, name)? => {
                    Ok((true, disk::same_file(folder, name, hash)?))
                }
                _ => Ok((false, false)),
            }
        };
        // marked, and new owners are saved, before anything is deleted
        next.packs[i].removing = true;
        hand_over(&mut next, i, look)?;
        if next != *state {
            self.save(&next)?;
            *state = next.clone();
        }
        let mut kept = 0;
        for (path, hash) in &next.packs[i].files {
            match look(path, hash)? {
                (true, true) => {
                    let folder = folders.get(disk::parent(path)).and_then(Option::as_ref);
                    let folder = folder.ok_or("no such folder")?;
                    self.disk.remove(folder, disk::base(path).as_ref())?;
                }
                (true, false) => kept += 1,
                _ => {}
            }
        }
        for folder in folders.keys() {
            self.prune(&below(&root, folder.as_ref())?);
        }
        next.packs.remove(i);
        next.drop_shares();
        self.save(&next)?;
        *state = next;
        Ok(kept)
    }

    /// Removes this folder below the root and those that it is in, while they are empty.
    fn prune(&self, mut names: &[&OsStr]) {
        while let Some((name, above)) = names.split_last() {
            let gone = match self.presets(above) {
                Err(Fault::Gone(_)) => Ok(()),
                folder => folder.and_then(|folder| {
                    let list = match folder.open(name) {
                        Err(rustix::io::Errno::NOENT) => return Ok(()),
                        opened => opened.and_then(|f| f.names()),
                    };
                    match list.map_err(|e| disk::fault(name, e))?.is_empty() {
                        true => self.disk.remove_folder(&folder, name),
                        false => Err(Fault::Odd("not empty".into())),
                    }
                }),
            };
            if gone.is_err() {
                return;
            }
            names = above;
        }
    }
}

/// Gives files of set `i` to sets that count on them, the first one. A changed file not: it is the
/// user's now. Never to a set that goes too.
fn hand_over(state: &mut State, i: usize, look: impl Fn(&str, &str) -> Done<(bool, bool)>) -> Done {
    let mut heirs = HashMap::new();
    for (n, p) in state.packs.iter().enumerate().rev() {
        if n != i && !p.removing {
            heirs.extend(p.shares.iter().map(|path| (path.clone(), n)));
        }
    }
    let mut given = false;
    for (path, hash) in state.packs[i].files.clone() {
        let Some(n) = heirs.get(&path) else {
            continue;
        };
        if !look(&path, &hash)?.1 {
            continue;
        }
        state.packs[i].files.remove(&path);
        let heir = &mut state.packs[*n];
        heir.same = heir.same.saturating_sub(1);
        heir.files.insert(path, hash);
        given = true;
    }
    if given {
        state.drop_shares();
    }
    Ok(())
}

/// A name that with `end` is not in `folder`, and that is not `taken`.
fn free_in(folder: &Folder, name: &str, end: &str, taken: impl Fn(&str) -> bool) -> Done<String> {
    let mut trouble = None;
    let free = free_name(name, |name| {
        let there = disk::there(folder, format!("{name}{end}"));
        taken(name)
            || there.unwrap_or_else(|e| {
                trouble = Some(e);
                false
            })
    });
    trouble.map_or(Ok(free), Err)
}
