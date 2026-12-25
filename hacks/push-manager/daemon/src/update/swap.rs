//! Puts the files of a release in place, and back. Every old file stays as <file>.prev.
//!
//! The record (pending.json) is on disk before each step that it tells about. So after a cut at any
//! point the push-manager that starts then knows what to do: `finish::recover`.

use super::{ApplyState, Setup};
use crate::folders::go_text;
use crate::{clock, log, whole};
use rustix::fs::{AtFlags, CWD, Gid, Uid, chownat};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const CATALOG: &str = "push-catalog/push-catalog";
pub const HOOK: &str = "push-display/push_hook.so";
pub const KNOWN_OS: &str = "push-display/known-os";
pub const WATCH: &str = "push-display/guard-watch";
pub const GUARD: &str = "push-display/start-guard";
pub const MANAGER: &str = "push-manager/push-manager";

/// All files that an update can write, in the order they go in. The way back is the other way round.
///
/// The Push app can start in the middle. start-guard reads known-os, runs guard-watch, then the hook
/// gets loaded. So a reader goes in after what it reads:
///   - hook before known-os: a new list never vouches for an old hook.
///   - guard-watch before start-guard: a new guard never runs an old watcher. An old guard with a new
///     watcher can happen, so a new guard-watch must work with the start-guard of the release before.
///     If it does not: no healthy start, and the guard's own count leaves the hook out.
///
/// push-manager last: it runs after a power cut = all others are in (`finish::recover`).
pub const ORDER: [&str; 6] = [CATALOG, HOOK, KNOWN_OS, WATCH, GUARD, MANAGER];

/// Files of the start check, with their mode. A release has all or none (releases before the check).
pub const START: [(&str, u32); 3] = [(KNOWN_OS, 0o644), (WATCH, 0o755), (GUARD, 0o755)];

/// These must run.
pub const PROGRAMS: [&str; 2] = [CATALOG, MANAGER];

/// Folder in the release for Live's Remote Script. Its files are checked like any other, then the
/// whole folder goes in at once, so a removed file does not stay.
pub const SCRIPT: &str = "remote-script/PushHack";

pub const PENDING: &str = "pending.json";
pub const STAGING: &str = "staging";

const EXDEV: &str = "staging must be on the same disk as the install";

/// Where the power can go. Tests let it go there.
pub fn cut(what: impl FnOnce() -> String) {
    #[cfg(test)]
    super::tests::cut(&what());
    #[cfg(not(test))]
    drop(what);
}

/// manifest.json of a release.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub shm_protocol: u32,
    /// The number that the service scripts must have at least, see `layout`.
    pub layout: i64,
    pub files: Vec<Entry>,
    pub tarball: Entry,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// In the archive, such as "push-manager/push-manager". Of the archive: its name.
    pub path: String,
    pub sha256: String,
    pub size: i64,
}

impl Manifest {
    /// Missing or null is empty, as in Go: the checks after this refuse it.
    pub fn read(text: &[u8]) -> Result<Manifest, String> {
        let all: Value = serde_json::from_slice(text).map_err(|e| e.to_string())?;
        let bad = |key: &str| format!("{key} is of another kind");
        all.as_object().ok_or("not a JSON object")?;
        let text = |from: &Value, key: &str| match &from[key] {
            Value::Null => Ok(String::new()),
            value => value.as_str().map(String::from).ok_or_else(|| bad(key)),
        };
        let number = |from: &Value, key: &str| match &from[key] {
            Value::Null => Ok(0),
            value => value.as_i64().ok_or_else(|| bad(key)),
        };
        let entry = |from: &Value, name: &str| {
            Ok::<_, String>(Entry {
                path: text(from, name)?,
                sha256: text(from, "sha256")?.to_ascii_lowercase(),
                size: number(from, "size")?,
            })
        };
        let files = match &all["files"] {
            Value::Null => &[][..],
            files => files.as_array().ok_or_else(|| bad("files"))?,
        };
        Ok(Manifest {
            version: text(&all, "version")?,
            shm_protocol: u32::try_from(number(&all, "shm_protocol")?)
                .map_err(|_| bad("shm_protocol"))?,
            layout: number(&all, "layout")?,
            files: files
                .iter()
                .map(|f| entry(f, "path"))
                .collect::<Result<_, _>>()?,
            tarball: entry(&all["tarball"], "name")?,
        })
    }

    /// Of the Remote Script: path in its folder, and hash.
    fn script(&self) -> BTreeMap<&str, &str> {
        let all = self.files.iter();
        all.filter_map(|f| Some((in_script(&f.path)?, f.sha256.as_str())))
            .collect()
    }
}

fn in_script(path: &str) -> Option<&str> {
    path.strip_prefix(SCRIPT)?.strip_prefix('/')
}

fn start_mode(path: &str) -> Option<u32> {
    let found = START.iter().find(|(name, _)| *name == path);
    found.map(|(_, mode)| *mode)
}

/// Every file must have a place here, and the ones that we run must be there. A file that we do not
/// know is a release that we do not trust.
/// `script`: this Push takes the Remote Script.
pub fn files_fit(
    manifest: &Manifest,
    targets: &[(&str, PathBuf)],
    script: bool,
) -> Result<(), String> {
    let takes_script = script;
    let (mut seen, mut script) = (BTreeSet::new(), false);
    for file in &manifest.files {
        let path = file.path.as_str();
        if file.size == 0 {
            // sh -n says yes to an empty script
            return Err(format!("{path:?} is empty in this release"));
        }
        if file.sha256.len() != 64 || file.size < 0 || !seen.insert(path) {
            return Err(format!("manifest entry for {path:?} is bad"));
        }
        if takes_script && in_script(path).is_some() {
            script = true;
        } else if !targets.iter().any(|(name, _)| *name == path) {
            return Err(format!(
                "manifest lists {path:?}, which this version does not know"
            ));
        }
    }
    let guard = START.iter().any(|(path, _)| seen.contains(path));
    for (path, _) in targets {
        if (guard || start_mode(path).is_none()) && !seen.contains(path) {
            return Err(format!("manifest has no entry for {path:?}"));
        }
    }
    // a release can come without the script. With it, it must be a whole one: Live needs __init__.py
    let init = format!("{SCRIPT}/__init__.py");
    if script && !seen.contains(init.as_str()) {
        return Err(format!("manifest has no {init}"));
    }
    Ok(())
}

/// The record of a swap. The helper reads it, and any push-manager that starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub target: String,
    pub from: String,
    pub started: Option<SystemTime>,
    pub helper: i32,
    pub manager: bool,
    pub catalog: bool,
    pub hook: bool,
    /// Live loads it at its next start.
    pub script: bool,
    pub swapped: Vec<Swapped>,
    pub folders: Vec<FolderSwap>,
}

/// One file in place. `had`: <dest>.prev is the old one.
#[derive(Clone, Debug, PartialEq)]
pub struct Swapped {
    pub dest: PathBuf,
    pub had: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FolderSwap {
    pub dest: PathBuf,
    pub prev: PathBuf,
    pub had: bool,
}

impl Pending {
    pub fn new(target: &str, from: &str, now: SystemTime) -> Pending {
        Pending {
            target: target.into(),
            from: from.into(),
            started: Some(now),
            helper: 0,
            manager: false,
            catalog: false,
            hook: false,
            script: false,
            swapped: Vec::new(),
            folders: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.swapped.is_empty() && self.folders.is_empty()
    }

    /// Err(NotFound): there is none.
    pub fn load(dir: &Path) -> io::Result<Pending> {
        let text = whole::read(&dir.join(PENDING), 1 << 20)?;
        Pending::read(&text).map_err(io::Error::other)
    }

    fn read(text: &[u8]) -> Result<Pending, String> {
        let all: Value = serde_json::from_slice(text).map_err(|e| e.to_string())?;
        all.as_object().ok_or("not a JSON object")?;
        let bad = |key: &str| format!("{key} is of another kind");
        let text = |from: &Value, key: &str| match &from[key] {
            Value::Null => Ok(String::new()),
            value => value.as_str().map(String::from).ok_or_else(|| bad(key)),
        };
        let yes = |from: &Value, key: &str| match &from[key] {
            Value::Null => Ok(false),
            value => value.as_bool().ok_or_else(|| bad(key)),
        };
        let list = |key: &str| match &all[key] {
            Value::Null => Ok(Vec::new()),
            value => value.as_array().cloned().ok_or_else(|| bad(key)),
        };
        let swapped = |from: &Value| {
            Ok::<_, String>(Swapped {
                dest: text(from, "dest")?.into(),
                had: yes(from, "had_prev")?,
            })
        };
        let folder = |from: &Value| {
            Ok::<_, String>(FolderSwap {
                dest: text(from, "dest")?.into(),
                prev: text(from, "prev")?.into(),
                had: yes(from, "had_prev")?,
            })
        };
        let helper = match &all["helper_pid"] {
            Value::Null => Some(0),
            value => value.as_i64().and_then(|n| n.try_into().ok()),
        };
        Ok(Pending {
            target: text(&all, "target")?,
            from: text(&all, "from")?,
            started: clock::read(&text(&all, "started_at")?),
            helper: helper.ok_or_else(|| bad("helper_pid"))?,
            manager: yes(&all, "manager_changed")?,
            catalog: yes(&all, "catalog_changed")?,
            hook: yes(&all, "hook_changed")?,
            script: yes(&all, "script_changed")?,
            swapped: list("swapped")?
                .iter()
                .map(swapped)
                .collect::<Result<_, _>>()?,
            folders: list("dirs")?.iter().map(folder).collect::<Result<_, _>>()?,
        })
    }

    /// On disk before the swap that it tells about, and its name too.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let text = |path: &Path| {
            let text = path.to_str().ok_or("a path is not UTF-8")?;
            Ok::<_, String>(text.to_owned())
        };
        let mut swapped = Vec::new();
        for s in &self.swapped {
            swapped.push(json!({ "dest": text(&s.dest)?, "had_prev": s.had }));
        }
        let mut folders = Vec::new();
        for f in &self.folders {
            let (dest, prev) = (text(&f.dest)?, text(&f.prev)?);
            folders.push(json!({ "dest": dest, "prev": prev, "had_prev": f.had }));
        }
        let all = json!({
            "target": self.target,
            "from": self.from,
            "started_at": self.started.map_or(clock::NEVER.into(), clock::write),
            "helper_pid": self.helper,
            "manager_changed": self.manager,
            "catalog_changed": self.catalog,
            "hook_changed": self.hook,
            "script_changed": self.script,
            "swapped": swapped,
            "dirs": folders,
        });
        let saved = whole::write(&dir.join(PENDING), go_text(&all, 2).as_bytes());
        let synced = saved.and_then(|()| whole::sync_folder(dir));
        synced.map_err(|e| e.to_string())
    }
}

/// Swaps what differs. Error or power cut in the middle: `pending`, and the file, name all that can
/// be changed. The caller goes back.
pub fn install(
    setup: &Setup,
    pending: &mut Pending,
    manifest: &Manifest,
    files: &Path,
) -> Result<(), String> {
    install_script(setup, pending, manifest, files)?;
    // our order, not that of the manifest
    for name in ORDER {
        if let Some(file) = manifest.files.iter().find(|f| f.path == name) {
            install_file(setup, pending, file, files)?;
        }
    }
    Ok(())
}

pub fn beside(path: &Path, more: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(more);
    name.into()
}

/// The new file gets the name <dest>.new first, the old one gets <dest>.prev as a second name, and a
/// rename then puts the new one over <dest>. At no moment <dest> is missing, and a guard-watch that
/// runs keeps its old file.
fn install_file(
    setup: &Setup,
    pending: &mut Pending,
    file: &Entry,
    files: &Path,
) -> Result<(), String> {
    let path = file.path.as_str();
    let Some(dest) = setup.target(path) else {
        return Ok(());
    };
    if !dest.parent().is_some_and(Path::exists) {
        return Ok(()); // folder is gone, but its service script is there: else it had not fit
    }
    if sha(dest).is_ok_and(|now| now == file.sha256) {
        return Ok(());
    }
    let old = fs::metadata(dest).ok();
    let mut mode = old.as_ref().map_or(0o755, |old| old.mode() & 0o777);
    if PROGRAMS.contains(&path) {
        mode |= 0o111;
    }
    let mode = start_mode(path).unwrap_or(mode);
    let (new, prev) = (beside(dest, ".new"), beside(dest, ".prev"));
    let _ = fs::remove_file(&new);
    let mut put = || -> Result<(), String> {
        fs::rename(files.join(path), &new).map_err(|e| format!("move {path}: {e} ({EXDEV})"))?;
        if let Some(old) = &old {
            own(&new, old); // only root can
        }
        fs::set_permissions(&new, Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
        if old.is_some() {
            let _ = fs::remove_file(&prev);
            fs::hard_link(dest, &prev).map_err(|e| format!("keep old {path}: {e}"))?;
        }
        cut(|| format!("before the record of {path}"));
        pending.swapped.push(Swapped {
            dest: dest.into(),
            had: old.is_some(),
        });
        match path {
            MANAGER => pending.manager = true,
            CATALOG => pending.catalog = true,
            HOOK => pending.hook = true,
            _ => {}
        }
        pending.save(&setup.dir)?;
        cut(|| format!("before the swap of {path}"));
        fs::rename(&new, dest).map_err(|e| format!("replace {path}: {e}"))?;
        cut(|| format!("after the swap of {path}"));
        Ok(())
    };
    let done = put();
    let _ = fs::remove_file(&new); // gone already if all went well
    done
}

fn own(path: &Path, as_: &fs::Metadata) {
    let (uid, gid) = (Uid::from_raw(as_.uid()), Gid::from_raw(as_.gid()));
    let _ = chownat(CWD, path, Some(uid), Some(gid), AtFlags::SYMLINK_NOFOLLOW);
}

/// The old folder goes to <update>/remote-script.prev, not beside the new one: Live lists every folder
/// with an __init__.py in Remote Scripts, so a copy there would show in its menu. Does nothing when
/// this Push has no User Library, or the installed one is the same.
fn install_script(
    setup: &Setup,
    pending: &mut Pending,
    manifest: &Manifest,
    files: &Path,
) -> Result<(), String> {
    let want = manifest.script();
    let Some(dest) = setup.script.as_deref().filter(|_| !want.is_empty()) else {
        return Ok(()); // not in this release: the installed one stays
    };
    let text = |e: io::Error| e.to_string();
    let parent = dest.parent().unwrap_or(Path::new("/"));
    if !parent.exists() {
        if !parent.parent().is_some_and(Path::exists) {
            return Ok(()); // no User Library: not ours to make
        }
        fs::create_dir_all(parent).map_err(text)?;
    }
    if is_same(dest, &want) {
        return Ok(());
    }
    let new = files.join(SCRIPT);
    let owner = fs::metadata(parent).ok();
    walk(&new, &mut |path, folder| {
        let mode = if folder { 0o755 } else { 0o644 };
        fs::set_permissions(path, Permissions::from_mode(mode))?;
        if let Some(owner) = &owner {
            own(path, owner);
        }
        Ok(())
    })
    .map_err(text)?;
    let prev = setup.dir.join("remote-script.prev");
    // an older copy goes before the record: a `prev` that is there is from this swap
    remove_all(&prev).map_err(text)?;
    let had = dest.exists();
    cut(|| format!("before the record of {SCRIPT}"));
    pending.folders.push(FolderSwap {
        dest: dest.into(),
        prev: prev.clone(),
        had,
    });
    pending.script = true;
    pending.save(&setup.dir)?;
    cut(|| format!("before the swap of {SCRIPT}"));
    if had {
        fs::rename(dest, &prev).map_err(|e| format!("keep old {SCRIPT}: {e} ({EXDEV})"))?;
        cut(|| format!("in the swap of {SCRIPT}"));
    }
    fs::rename(&new, dest).map_err(|e| format!("replace {SCRIPT}: {e}"))?;
    cut(|| format!("after the swap of {SCRIPT}"));
    Ok(())
}

/// The folder too, first. Links are not followed.
fn walk(path: &Path, f: &mut dyn FnMut(&Path, bool) -> io::Result<()>) -> io::Result<()> {
    let folder = fs::symlink_metadata(path)?.is_dir();
    f(path, folder)?;
    if folder {
        for one in fs::read_dir(path)? {
            walk(&one?.path(), f)?;
        }
    }
    Ok(())
}

/// The folder has exactly these files with these hashes.
fn is_same(folder: &Path, want: &BTreeMap<&str, &str>) -> bool {
    let (mut found, mut good) = (0, true);
    let walked = walk(folder, &mut |path, is_folder| {
        if !is_folder {
            let name = path.strip_prefix(folder).ok().and_then(Path::to_str);
            let hash = name.and_then(|name| want.get(name));
            good &= hash.is_some_and(|hash| sha(path).is_ok_and(|now| now == **hash));
            found += 1;
        }
        Ok(())
    });
    walked.is_ok() && good && found == want.len()
}

/// Gone before is fine.
pub fn remove_all(path: &Path) -> io::Result<()> {
    let done = match fs::symlink_metadata(path) {
        Ok(is) if is.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    gone_is_fine(done)
}

fn gone_is_fine(done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// Last file in is first out, so push-manager goes back first. Cut before it: the new one runs, all is
/// new. Cut after it: the old one runs, and `finish::recover` does the rest. So what runs is always
/// `target` or `from`. An error is like a cut: stops there, all behind it stays.
///
/// The record can name a swap that did not happen, and a way back that was cut is done again: no
/// .prev = the old one is in place.
pub fn restore(pending: &Pending) -> Result<(), String> {
    let failed = |dest: &Path, e: io::Error| {
        let text = format!("{}: {e}", dest.display()); // names the file
        log::line(&format!("rollback {text}"));
        text
    };
    for s in pending.swapped.iter().rev() {
        let dest = &s.dest;
        cut(|| format!("before the way back of {}", dest.display()));
        let done = match s.had {
            true => fs::rename(beside(dest, ".prev"), dest),
            false => fs::remove_file(dest), // was not there before
        };
        gone_is_fine(done).map_err(|e| failed(dest, e))?;
        cut(|| format!("after the way back of {}", dest.display()));
    }
    for f in &pending.folders {
        let gone = |e: io::Error| e.kind() == io::ErrorKind::NotFound;
        if f.had && fs::metadata(&f.prev).is_err_and(gone) {
            continue;
        }
        remove_all(&f.dest).map_err(|e| failed(&f.dest, e))?;
        cut(|| format!("in the way back of {}", f.dest.display()));
        if f.had {
            fs::rename(&f.prev, &f.dest).map_err(|e| failed(&f.dest, e))?;
        }
        cut(|| format!("after the way back of {}", f.dest.display()));
    }
    Ok(())
}

/// Files back, then the end of the record. Before the helper starts, or when it died: it has its own
/// way (`finish`). Err: the record stays, and the next start of push-manager goes on from it.
pub fn roll_back(dir: &Path, pending: &Pending) -> Result<(), String> {
    restore(pending)?;
    let _ = fs::remove_file(dir.join(PENDING));
    Ok(())
}

pub fn not_back(why: &str) -> String {
    format!(". Not every old file could be put back: {why}")
}

pub fn sha(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hex(hash))
}

pub fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl ApplyState {
    pub fn failed(version: &str, error: String) -> ApplyState {
        ApplyState {
            phase: "failed",
            version: version.into(),
            error,
        }
    }
}
