//! One update, from the download to the helper that restarts us.
//!
//! Signed manifest, then the archive, then hash and unpack, then a trial run of each new program and
//! sh -n for the start check, then the swap (`swap`). Nothing here restarts anything: the end is the
//! start of a helper of its own (`finish`) that restarts the services, and goes back if they do not
//! come up. Every file in the archive must be named in the manifest, and its hash must match.

use super::check::{Checker, Release};
use super::finish::Outcome;
use super::sign::{MANIFEST, NOT_SIGNED};
use super::swap::{self, MANAGER, Manifest, Pending, STAGING, START, not_back};
use super::{ApplyState, HOOK_MISMATCH, NEEDS_INSTALLER, NO_LAYOUT, Setup};
use crate::log;
use crate::semver::Version;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::Duration;

const MOST: i64 = 64 << 20;
const DOWNLOAD: Duration = Duration::from_secs(5 * 60);

/// What the helper's end looks like, if it ends while we still run. Err: how.
pub type End = Receiver<Result<(), String>>;

/// The helper runs, or nothing is changed. Blocks. `told` gets each new state.
pub fn run(
    setup: &Setup,
    checker: Option<&Checker>,
    release: &Release,
    told: &dyn Fn(ApplyState),
) -> Result<(End, Pending), String> {
    let installed = &setup.installed;
    let version = &release.version;
    let Ok(ours) = Version::parse(installed) else {
        return Err(format!(
            "this is a dev build ({installed:?}): it does not update itself"
        ));
    };
    let target = Version::parse(version).ok().filter(|v| *v > ours);
    let target = target.ok_or_else(|| format!("{version} is not newer than {installed}"))?;

    let stage = setup.dir.join(STAGING);
    let text = |e: io::Error| e.to_string();
    swap::remove_all(&stage).map_err(text)?;
    fs::create_dir_all(&stage).map_err(text)?;
    let _gone = Gone(&stage); // the files are moved out or not wanted
    let phase = |phase| {
        told(ApplyState {
            phase,
            version: version.clone(),
            error: String::new(),
        });
    };

    // 1. the manifest says what the release has, and if it may go in. The checker saw it before the bar
    // did, but the answer can be another one now
    phase("downloading");
    let checker = checker.ok_or(NOT_SIGNED)?;
    let manifest = checker.vet(release).map_err(|no| no.text())?;
    fits(setup, &manifest)?;
    let loaded = setup.machine.loaded_hook();
    if loaded.is_some_and(|have| have != manifest.shm_protocol) {
        return Err(HOOK_MISMATCH.into());
    }
    let archive = &manifest.tarball;
    if archive.size <= 0 || archive.size > MOST {
        return Err(format!("tarball size {} is not acceptable", archive.size));
    }
    let free = setup.machine.free(&setup.dir);
    if let Some(free) = free.filter(|free| *free < archive.size as u64 * 3) {
        return Err(format!("not enough free space ({} MB)", free >> 20));
    }

    // 2. the archive, checked against the manifest while it comes
    let url = release.asset(&archive.path);
    let url = url.ok_or_else(|| format!("release has no {}", archive.path))?;
    let bad = |e: String| format!("tarball: {e}");
    let packed = stage.join("release.tar.gz");
    download(checker, url, &packed, archive).map_err(bad)?;

    // 3. unpack, hash every file, and run each new program once
    phase("verifying");
    let files = stage.join("files");
    unpack(&packed, &files, &manifest).map_err(bad)?;
    for path in swap::PROGRAMS {
        let said = setup.machine.version_of(&files.join(path));
        let said = said.map_err(|e| format!("{path} does not run here: {e}"))?;
        if Version::parse(&said).as_ref() != Ok(&target) {
            return Err(format!("{path} reports version {said:?}, not {version}"));
        }
    }
    for (path, mode) in START {
        if mode & 0o111 != 0 {
            check_shell(&files.join(path), path)?;
        }
    }

    // 4. swap in the files that differ
    phase("installing");
    let mut pending = Pending::new(version, installed, setup.machine.now());
    let undo = |pending: &Pending, e: String| match swap::roll_back(&setup.dir, pending) {
        Ok(()) => e,
        Err(back) => e + &not_back(&back),
    };
    if let Err(e) = swap::install(setup, &mut pending, &manifest, &files) {
        return Err(undo(&pending, e));
    }
    if pending.is_empty() {
        let same = "every file is already the one in";
        return Err(format!("{same} {version}: nothing to install"));
    }

    // 5. hand over. The helper is the OLD push-manager, kept as .prev: it is known to work, and it is
    // the code that knows how to put the old files back. The new one only passed "-version"
    phase("restarting");
    let manager = setup.target(MANAGER).ok_or("no helper to start")?;
    let helper = match pending.manager {
        true => swap::beside(manager, ".prev"),
        false => manager.into(),
    };
    match setup.machine.start_helper(&helper) {
        Ok(end) => Ok((end, pending)),
        Err(e) => Err(undo(&pending, format!("helper: {e}"))),
    }
}

struct Gone<'a>(&'a Path);

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        let _ = swap::remove_all(self.0);
    }
}

/// Runs while we are alive. A helper that ends now did not restart us: it failed, or had nothing to
/// restart. Says which, and goes back if it died before it could.
pub fn watch(setup: &Setup, end: &End, pending: &Pending) -> ApplyState {
    let ended = end.recv().unwrap_or(Err("nobody knows how".into()));
    let version = &pending.target;
    if let Some(outcome) = Outcome::load(&setup.dir) {
        // it did its job and wrote how it ended
        return match outcome.ok {
            true => ApplyState::default(),
            false => ApplyState::failed(version, outcome.error),
        };
    }
    let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    let back = match Pending::load(&setup.dir) {
        Err(e) if gone(&e) => Ok(()),
        _ => swap::roll_back(&setup.dir, pending), // it died before it cleaned up
    };
    let mut text = "the update helper stopped before it finished".to_owned();
    if let Err(e) = ended {
        text += &format!(": {e}");
    }
    text += &match back {
        Ok(()) => ". The old version was put back.".into(),
        Err(why) => not_back(&why),
    };
    log::line(&format!("update to {version}: {text}"));
    ApplyState::failed(version, text)
}

/// Can this build install the release on this Push? The signature is checked already. Layout first: a
/// new one can come with files that we do not know, and then install.sh is the answer.
fn fits(setup: &Setup, manifest: &Manifest) -> Result<(), String> {
    if manifest.layout < 1 {
        return Err(NO_LAYOUT.into());
    }
    if setup.machine.layout() < manifest.layout {
        return Err(NEEDS_INSTALLER.into());
    }
    swap::files_fit(manifest, &setup.targets, setup.script.is_some())
}

fn download(checker: &Checker, url: &str, to: &Path, want: &swap::Entry) -> Result<(), String> {
    let answer = checker.open(url, DOWNLOAD)?;
    let text = |e: io::Error| e.to_string();
    let mut file = File::create_new(to).map_err(text)?;
    let from = answer.body.take(want.size as u64 + 1);
    let (size, hash) = copy(from, &mut file).map_err(text)?;
    if size != want.size as u64 {
        return Err(format!("got {size} bytes, the manifest says {}", want.size));
    }
    match hash == want.sha256 {
        true => Ok(()),
        false => Err("SHA-256 does not match the manifest".into()),
    }
}

/// Size and hash of what came.
pub fn copy(mut from: impl Read, to: &mut impl Write) -> io::Result<(u64, String)> {
    let (mut hash, mut size) = (Sha256::new(), 0);
    let mut piece = vec![0; 64 << 10];
    loop {
        let n = match from.read(&mut piece) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n?,
        };
        if n == 0 {
            return Ok((size, swap::hex(hash)));
        }
        to.write_all(&piece[..n])?;
        hash.update(&piece[..n]);
        size += n as u64;
    }
}

/// Only plain files that the manifest names are written, each checked against its hash. The top folder
/// (push-hack-<version>/) is dropped.
pub fn unpack(packed: &Path, to: &Path, manifest: &Manifest) -> Result<(), String> {
    let text = |e: io::Error| e.to_string();
    let mut archive = tar::Archive::new(GzDecoder::new(File::open(packed).map_err(text)?));
    let mut got = BTreeSet::new();
    for entry in archive.entries().map_err(text)? {
        let mut entry = entry.map_err(text)?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        if !kind.is_file() {
            return Err(format!("{name:?} is not a plain file"));
        }
        let path = clean(&name).ok_or_else(|| format!("bad name {name:?}"))?;
        if path == MANIFEST {
            continue; // the loose copy is the one that we read
        }
        let want = manifest.files.iter().find(|f| f.path == path);
        let want = want.ok_or_else(|| format!("{path:?} is not in the manifest"))?;
        if i64::try_from(entry.size()) != Ok(want.size) {
            let (has, says) = (entry.size(), want.size);
            return Err(format!("{path:?} has size {has}, the manifest says {says}"));
        }
        let out = to.join(&path);
        fs::create_dir_all(out.parent().unwrap_or(to)).map_err(text)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o755);
        let mut file = options.open(&out).map_err(text)?;
        let (_, hash) = copy(&mut entry, &mut file).map_err(text)?;
        file.sync_all().map_err(text)?; // power cut after the swap: no empty file
        if hash != want.sha256 {
            return Err(format!("{path:?}: SHA-256 does not match the manifest"));
        }
        got.insert(path);
    }
    match manifest.files.iter().find(|f| !got.contains(&f.path)) {
        Some(file) => Err(format!("{:?} is missing from the tarball", file.path)),
        None => Ok(()),
    }
}

/// Below the top folder. None: a name that could lead out of it.
fn clean(name: &str) -> Option<String> {
    let mut names = Vec::new();
    for part in Path::new(name).components() {
        match part {
            Component::Normal(name) => names.push(name.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let good = names.len() > 1 && !name.contains("..");
    good.then(|| names[1..].join("/"))
}

/// Does sh read this script? A release can come without the start check.
pub fn check_shell(file: &Path, name: &str) -> Result<(), String> {
    if !file.exists() {
        return Ok(());
    }
    let mut command = Command::new("/bin/sh");
    command.arg("-n").arg(file);
    match crate::short::output(command, true, Duration::from_secs(10)) {
        Ok(_) => Ok(()),
        Err((how, said)) => {
            let said = said.replace(&*file.to_string_lossy(), name);
            let said = said.trim().lines().next().unwrap_or_default();
            let what = "is broken in this release, nothing was changed";
            Err(format!("{name} {what} (sh -n: {how}: {said})"))
        }
    }
}

#[cfg(test)]
#[path = "tests/apply.rs"]
pub mod tests;
