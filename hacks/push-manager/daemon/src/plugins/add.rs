//! Add: plugins and presets from files that the user gives us.

use super::bundles::{bundle_name, exists, is_bundle};
use super::disk::{Done, Fault, base, below, enter, fault, plain};
use super::helper::{each, number, text as field};
use super::install::For;
use super::job::{Did, Order, Work, run};
use super::packs::clean_name;
use super::state::{Plugin, REMOVING, State};
use super::store::Store;
use super::windows::TURN_ON;
use crate::files::place::{Folder, Kind};
use crate::winplugins::Windows;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Files that come alone and together.
const LOOSE: &str = "My presets";
/// In the folder of an upload.
pub const FILES: &str = "files";
/// How these begin: zip, empty zip, deb, xz, gz. tar has its word at the end of its head.
const ARCHIVES: [&[u8]; 5] = [
    b"PK\x03\x04",
    b"PK\x05\x06",
    b"!<arch>\n",
    b"\xfd7zXZ\x00",
    b"\x1f\x8b",
];
const TAR: &[u8] = b"ustar";
const TAR_HEAD: usize = 262;

/// Files that make one set. The helper looks into `dir` and takes presets from `from`.
struct Group {
    name: String,
    dir: PathBuf,
    from: PathBuf,
    got: Scanned,
}

#[derive(Default)]
pub struct Scanned {
    /// path, system
    pub bundles: Vec<(String, String)>,
    /// Windows programs that are no plugin
    pub installers: Vec<String>,
    presets: u64,
    unknown: u64,
}

/// A new folder for an upload, and the one for its files in it.
pub fn new_upload(store: &Store) -> Result<(PathBuf, Folder), String> {
    let folder = store.new_folder("upload")?;
    let files = store.in_tmp(&folder).and_then(|top| {
        let files = store.disk.make_new(&top, FILES.as_ref())?;
        Ok(files)
    });
    match files {
        Ok(files) => Ok((folder, files)),
        Err(e) => {
            store.drop_folder(&folder);
            Err(format!(
                "The work folder cannot be made: {}",
                String::from(e)
            ))
        }
    }
}

/// Takes what is in a folder of `new_upload`. The folder goes.
pub fn add(order: Order, folder: PathBuf) -> Result<Did, String> {
    let tmp = order.store.paths().dir.join("tmp");
    if !below(&tmp, &folder).is_ok_and(|names| names.len() == 1) {
        return Err(format!(
            "The uploaded files are not in the work folder: {}",
            folder.display()
        ));
    }
    let files = folder.join(FILES);
    run(order, Some(folder), |work| work.add(&files))
}

impl Work<'_> {
    fn add(&mut self, dir: &Path) -> Result<(), String> {
        let groups = self.sort(dir);
        let mut groups = groups.map_err(|e| self.failed("The uploaded files cannot be read", e))?;
        // all plugins before any presets: they may come in different files
        for group in &mut groups {
            self.job.step(&format!("Looking at {}", group.name))?;
            let got = self.scan(&group.dir);
            self.job.stopped()?;
            match got {
                Ok(got) => group.got = got,
                Err(e) => {
                    let text = format!("{} could not be read: {e}", group.name);
                    self.job.note(&text);
                }
            }
        }
        for group in &groups {
            self.add_bundles(group)?;
        }
        let mut unknown = 0;
        for group in &groups {
            unknown += self.add_presets(group)?;
        }
        if self.plugins.is_empty() && self.packs.is_empty() && !self.job.has_notes() {
            self.job.note("No plugin or known preset in this file.");
        } else if unknown == 1 {
            self.job.note("1 file was not recognised.");
        } else if unknown > 1 {
            self.job
                .note(&format!("{unknown} files were not recognised."));
        }
        Ok(())
    }

    /// Makes the groups: one for each archive, bank and top folder, one for all loose files. Archives
    /// in archives stay.
    fn sort(&mut self, dir: &Path) -> Result<Vec<Group>, String> {
        let from = self.store.in_tmp(dir)?;
        let home = self.store.in_tmp(&self.job.dir)?;
        // archives first, also those in folders
        let mut groups = Vec::new();
        self.archives(&from, &home, &mut groups)?;

        let mut loose = None;
        let mut names = 0;
        for (name, kind) in listed(&from)? {
            let shown = as_text(&name)?;
            if is_junk(shown) {
                continue;
            }
            let is_folder = kind == Kind::Folder;
            let single = is_folder || ending(shown).eq_ignore_ascii_case(".vitalbank");
            let i = match loose.filter(|_| !single) {
                Some(i) => i,
                None => {
                    let whole = is_folder && !is_bundle(shown);
                    let title = if whole { shown } else { stem(shown) };
                    let dir = self.job.path(&self.job.dir, "in");
                    let new = dir.file_name().unwrap_or_default();
                    self.store.disk.make_new(&home, new)?;
                    groups.push(Group {
                        name: title.into(),
                        from: if whole { dir.join(&name) } else { dir.clone() },
                        dir,
                        got: Scanned::default(),
                    });
                    groups.len() - 1
                }
            };
            if !single {
                loose = Some(i);
                names += 1;
            }
            let to = self.store.in_tmp(&groups[i].dir)?;
            self.store.disk.rename(&from, &name, &to, &name)?;
        }
        if let Some(i) = loose.filter(|_| names > 1) {
            groups[i].name = LOOSE.into();
        }
        Ok(groups)
    }

    /// Unpacks each archive in this folder and below it, and takes it out.
    fn archives(
        &mut self,
        folder: &Folder,
        home: &Folder,
        groups: &mut Vec<Group>,
    ) -> Result<(), String> {
        for (name, kind) in listed(folder)? {
            let shown = as_text(&name)?;
            if kind == Kind::Folder {
                if !is_bundle(shown) {
                    self.archives(&enter(folder, &name)?, home, groups)?;
                }
                continue;
            }
            if kind != Kind::File || is_junk(shown) || !is_archive(folder, shown) {
                continue;
            }
            let file = self.job.path(&self.job.dir, "archive");
            let new = file.file_name().unwrap_or_default();
            self.store.disk.rename(folder, &name, home, new)?;
            let unpacked = self.unpack(shown, &file, &[]);
            let _ = home.unlink(new);
            self.job.stopped()?;
            match unpacked {
                Ok(dir) => groups.push(Group {
                    name: stem(shown).into(),
                    from: dir.clone(),
                    dir,
                    got: Scanned::default(),
                }),
                Err(e) => {
                    let text = format!("{shown} could not be unpacked: {e}");
                    self.job.note(&text);
                }
            }
        }
        Ok(())
    }

    pub fn scan(&self, dir: &Path) -> Result<Scanned, String> {
        let said = self.ask(&["scan".as_ref(), dir.as_ref()])?;
        let bundles = each(&said, "bundles")?.iter();
        let bundles = bundles.map(|b| Ok((field(b, "path")?, field(b, "system")?)));
        Ok(Scanned {
            bundles: bundles.collect::<Result<_, String>>()?,
            installers: match said["installers"].as_array() {
                Some(all) => all
                    .iter()
                    .filter_map(|p| p.as_str().map(String::from))
                    .collect(),
                None => Vec::new(),
            },
            presets: number(&said, "presets")?,
            unknown: number(&said, "unknown")?,
        })
    }

    fn add_bundles(&mut self, group: &Group) -> Result<(), String> {
        let linux = |path: &str| {
            let mut all = group.got.bundles.iter();
            all.any(|(p, system)| system == "linux" && bundle_name(p) == bundle_name(path))
        };
        for (path, system) in &group.got.bundles {
            let inside = below(&group.dir, Path::new(path));
            let good = inside.is_ok_and(|names| !names.is_empty()) && is_bundle(base(path));
            let text = match system.as_str() {
                _ if !good => format!("{} could not be read: bad helper output", group.name),
                "linux" => {
                    self.add_bundle(path)?;
                    continue;
                }
                "windows" | "windows32" if linux(path) => continue,
                "windows" => match self.wine() {
                    Some(wine) => {
                        self.add_windows(&*wine, path)?;
                        continue;
                    }
                    None => TURN_ON.into(),
                },
                "windows32" => {
                    let name = bundle_name(path);
                    format!("{name} is a 32-bit plugin. Push needs the 64-bit version.")
                }
                "mac" => "This is a Mac plugin. Push needs the Linux version.".into(),
                _ => format!("{} holds no plugin that Push can use.", base(path)),
            };
            self.job.note(&text);
        }
        // beside a plugin it is a program to take that away, or the same plugin again
        let known = |system: &str| ["linux", "windows", "windows32"].contains(&system);
        if !group.got.bundles.iter().any(|(_, system)| known(system)) {
            for exe in &group.got.installers {
                match self.wine() {
                    Some(wine) => self.add_installer(&*wine, &group.dir, Path::new(exe))?,
                    None => self.job.note(TURN_ON),
                }
            }
        }
        Ok(())
    }

    /// Trouble is a note.
    fn add_windows(&mut self, wine: &dyn Windows, path: &str) -> Result<(), String> {
        let Some((name, state)) = self.new_bundle(path)? else {
            return Ok(());
        };
        let done = self.wrap(wine, Path::new(path));
        self.job.stopped()?;
        match done {
            Ok(bundle) => self.put_bundle(name, &state, bundle),
            Err(e) => {
                let text = format!("{name} could not be installed: {e}");
                self.job.note(&text);
                Ok(())
            }
        }
    }

    /// Its plugins, then its presets.
    fn add_installer(&mut self, wine: &dyn Windows, dir: &Path, exe: &Path) -> Result<(), String> {
        let file = exe.file_name().unwrap_or_default().to_string_lossy();
        if !below(dir, exe).is_ok_and(|names| !names.is_empty()) {
            let text = format!("{file} could not be read: bad helper output");
            self.job.note(&text);
            return Ok(());
        }
        let done = self.run_installer(wine, exe);
        if self.job.stop.stopped() {
            done?; // it says more
            return self.job.stopped();
        }
        let done =
            done.and_then(|(out, brought)| Ok((self.scan(&out.join("vst3"))?, out, brought)));
        self.job.stopped()?;
        let (got, out, brought) = match done {
            Ok(done) => done,
            Err(e) => {
                self.job
                    .note(&format!("{file} could not be installed: {e}"));
                return Ok(());
            }
        };
        let of = |system: &str| {
            let all = got.bundles.iter().filter(|(_, s)| s == system);
            all.map(|(path, _)| path).collect::<Vec<_>>()
        };
        for path in of("windows") {
            self.add_windows(wine, path)?;
        }
        if let Some(path) = of("windows").first() {
            let presets = out.join("files");
            if exists(&presets) {
                self.presets(bundle_name(path), &presets, "", For::User)?;
            }
            return Ok(());
        }
        self.job.note(&match of("windows32").first() {
            Some(path) => format!(
                "{} is a 32-bit plugin. Push needs the 64-bit version.",
                bundle_name(path)
            ),
            None if brought.others.is_empty() => format!("{file} brought no VST3 plugin."),
            None => format!(
                "{file} brought no VST3 plugin, only {}. Push needs a 64-bit VST3 plugin.",
                brought.others.join(", ")
            ),
        });
        Ok(())
    }

    /// Gives the number of files that nobody knows.
    fn add_presets(&mut self, group: &Group) -> Result<u64, String> {
        let unknown = group.got.unknown.saturating_sub(junk_in(&group.dir, true));
        if group.got.presets + unknown == 0 {
            return Ok(0);
        }
        let unread = self.presets(&group.name, &group.from, "", For::User)?;
        // counted as presets that cannot be used. In a bank: the bank is known
        let counted = unread
            .iter()
            .filter(|file| exists(group.from.join(file)))
            .count();
        Ok(unknown.saturating_sub(counted as u64))
    }

    /// Puts in a plugin that has no recipe. Trouble is a note.
    fn add_bundle(&mut self, path: &str) -> Result<(), String> {
        match self.new_bundle(path)? {
            Some((name, state)) => self.put_bundle(name, &state, path.into()),
            None => Ok(()),
        }
    }

    /// Its name, and the state. None: it cannot come in, or is there already. That is a note.
    fn new_bundle<'p>(&mut self, path: &'p str) -> Result<Option<(&'p str, State)>, String> {
        let (file, name) = (base(path), bundle_name(path));
        if clean_name(file.as_bytes()) != file {
            let text = format!("A plugin has a name that cannot be used: {file:?}");
            self.job.note(&text);
            return Ok(None);
        }
        let state = self
            .store
            .load()
            .map_err(|e| format!("The list of installed plugins cannot be read: {e}"))?;
        let same = |other: &str| other.to_lowercase() == file.to_lowercase();
        let mut all = state.plugins.iter();
        let ours = all.find(|p| p.bundles.keys().any(|b| same(base(b)) && exists(b)));
        if let Some(p) = ours.filter(|p| p.phase == REMOVING) {
            let phase = self.store.kept_phase(p);
            self.set_phase(&p.id, &phase)
                .map_err(|e| format!("{} could not be installed: {e}", p.name))?;
            self.job.note(&format!("{} stays installed.", p.name));
            return Ok(None);
        }
        let there = fs::read_dir(&self.store.paths().vst3);
        let mut there = there.into_iter().flatten().flatten();
        if ours.is_some() || there.any(|e| e.file_name().to_str().is_some_and(same)) {
            let text = format!("{name} is already installed. Nothing changed.");
            self.job.note(&text);
            return Ok(None);
        }
        Ok(Some((name, state)))
    }

    fn put_bundle(&mut self, name: &str, state: &State, bundle: PathBuf) -> Result<(), String> {
        let bundle = [bundle];
        let done = self.check(name, &bundle, &[]).and_then(|classes| {
            let p = Plugin {
                id: state.user_id(name),
                name: name.into(),
                classes,
                ..Plugin::default()
            };
            self.place(p, &bundle)
                .map_err(|e| format!("{name} could not be installed: {e}"))
        });
        self.job.stopped()?;
        if let Err(e) = done {
            self.job.note(&e);
        }
        Ok(())
    }
}

fn listed(folder: &Folder) -> Done<Vec<(OsString, Kind)>> {
    folder.names().map_err(|e| fault(".".as_ref(), e))
}

/// All names of an upload are.
fn as_text(name: &OsStr) -> Done<&str> {
    let odd = || Fault::Odd(format!("{} is not a name in UTF-8", name.display()));
    name.to_str().ok_or_else(odd)
}

fn is_junk(name: &str) -> bool {
    name.starts_with("._") || name == ".DS_Store" || name == "__MACOSX"
}

/// With its dot. "": none.
fn ending(name: &str) -> &str {
    name.rfind('.').map_or("", |at| &name[at..])
}

/// Without its ending, and without .tar before that.
fn stem(name: &str) -> &str {
    let stem = &name[..name.len() - ending(name).len()];
    match ending(stem).eq_ignore_ascii_case(".tar") {
        true => &stem[..stem.len() - ".tar".len()],
        false => stem,
    }
}

/// By what is in it. The helper reads the same kinds.
fn is_archive(folder: &Folder, name: &str) -> bool {
    // one preset or plugin, whatever it looks like
    const NOT: [&str; 7] = [
        ".vitalbank",
        ".vital",
        ".fxp",
        ".vstpreset",
        ".vst3",
        ".exe",
        ".msi",
    ];
    if NOT.iter().any(|end| ending(name).eq_ignore_ascii_case(end)) {
        return false;
    }
    let mut head = Vec::new();
    let read = plain(folder, name.as_ref()).is_ok_and(|file| {
        let mut file = file.take(TAR_HEAD as u64);
        file.read_to_end(&mut head).is_ok()
    });
    read && (ARCHIVES.iter().any(|magic| head.starts_with(magic))
        || head.len() == TAR_HEAD && head.ends_with(TAR))
}

/// Files of a Mac that the helper does not know.
fn junk_in(dir: &Path, top: bool) -> u64 {
    if !top
        && dir
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(is_bundle)
    {
        return 0;
    }
    let all = fs::read_dir(dir).into_iter().flatten().flatten();
    all.map(|e| match e.file_type() {
        Ok(kind) if kind.is_dir() => junk_in(&e.path(), false),
        Ok(kind) => u64::from(kind.is_file() && e.file_name() == ".DS_Store"),
        Err(_) => 0,
    })
    .sum()
}

#[cfg(test)]
pub(super) mod tests;
