//! The release that the app has sent, checked again here: signature, then every hash. Nothing of the
//! Push is changed.

use crate::update::apply::{check_shell, copy, unpack};
use crate::update::sign::{self, Key, MANIFEST};
use crate::update::swap::{self, Manifest, PROGRAMS, START};
use crate::whole;
use sha2::Digest;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const NOT_OURS: &str = "This release is not signed by us. Nothing was changed.";
const DAMAGED: &str = "The files arrived damaged. Nothing was changed. Try again.";

pub struct Release {
    pub manifest: Manifest,
    archive: PathBuf,
}

/// Of this version only: the service scripts are built into this program.
pub fn open(dir: &Path, keys: &[Key], version: &str) -> Result<Release, String> {
    let read = |name: &str| whole::read(&dir.join(name), 1 << 20);
    let text = read(MANIFEST).map_err(|e| format!("{MANIFEST}: {e}. Nothing was changed."))?;
    let signatures: Vec<_> = keys
        .iter()
        .filter_map(|key| read(&key.asset()).ok())
        .collect();
    sign::verify(&text, &signatures, keys).ok_or(NOT_OURS)?;
    let manifest = Manifest::read(&text).map_err(|e| format!("{MANIFEST}: {e}"))?;
    if manifest.version != version {
        let has = &manifest.version;
        return Err(format!(
            "This is version {has}, not {version}. Nothing was changed."
        ));
    }
    let targets = swap::ORDER.map(|path| (path, PathBuf::new()));
    swap::files_fit(&manifest, &targets, true)?;
    let name = &manifest.tarball.path;
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err(format!("{MANIFEST}: bad name {name:?}"));
    }
    let archive = dir.join(name);
    let hash = |file: File| copy(file, &mut io::sink());
    let (size, hash) = File::open(&archive).and_then(hash).map_err(|_| DAMAGED)?;
    if hash != manifest.tarball.sha256 || i64::try_from(size) != Ok(manifest.tarball.size) {
        return Err(DAMAGED.into());
    }
    Ok(Release { manifest, archive })
}

impl Release {
    /// Of all files, unpacked.
    pub fn size(&self) -> u64 {
        self.manifest
            .files
            .iter()
            .map(|f| f.size.max(0) as u64)
            .sum()
    }

    /// And a trial run of each program.
    pub fn unpack(&self, to: &Path) -> Result<(), String> {
        swap::remove_all(to).map_err(|e| e.to_string())?;
        fs::create_dir(to).map_err(|e| e.to_string())?;
        unpack(&self.archive, to, &self.manifest)?;
        for path in PROGRAMS {
            let mut command = Command::new(to.join(path));
            command.arg("-version");
            let said = crate::short::output(command, false, Duration::from_secs(10));
            let said = said.map_err(|(how, _)| format!("{path} does not run here: {how}"))?;
            if said.trim() != self.manifest.version {
                return Err(format!("{path} is of another version: {}", said.trim()));
            }
        }
        for (path, mode) in START {
            if mode & 0o111 != 0 {
                check_shell(&to.join(path), path)?;
            }
        }
        Ok(())
    }

    /// Hash of what an install puts there.
    pub fn hash(&self, path: &str) -> Option<&str> {
        let file = self.manifest.files.iter().find(|f| f.path == path);
        file.map(|f| f.sha256.as_str())
    }
}

/// For tests, and to see what changed.
pub fn sha(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(swap::hex(sha2::Sha256::new_with_prefix(bytes)))
}
