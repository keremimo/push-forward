//! where new files lie until they are whole: in files-tmp, or on another disk beside their target,
//! because a rename needs the same disk. what has no place in the end is removed.

use super::drives::Names;
use super::place::{Folder, fault, is_temporary, shown, temporary};
use super::steps::Batch;
use super::{Files, lock};
use crate::log;
use crate::web::{AtEnd, Refused};
use axum::http::StatusCode;
use std::ffi::{OsStr, OsString};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Left there by a power cut, and older: removed.
const OLD: Duration = Duration::from_secs(24 * 3600);
/// `sweep` looks at a folder again after this.
const AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 3600 });
/// Folders that `sweep` remembers.
const SWEPT: usize = 64;

pub struct Shelf {
    /// Opened for this shelf alone: so it hears of each write error since then.
    folder: Arc<Folder>,
    mount: u64,
    disk: u64,
    drives: Names,
    names: Arc<Mutex<Vec<OsString>>>,
    /// What the request writes to it.
    batch: Batch,
    /// files-tmp needs none: the next start empties it.
    at_end: Option<AtEnd>,
}

impl Shelf {
    /// For files that will go to `target`, or somewhere below it. `drives`: on the way to it.
    pub fn for_target(files: &Files, target: &Folder, drives: Names) -> Result<Shelf, Refused> {
        let own = |e| fault(OsStr::new("temporary file"), e);
        let mount = target.mount().map_err(own)?;
        let names = Arc::new(Mutex::new(Vec::new()));
        let batch = files.steps.batch();
        let ours = Folder::of(files.app.tmp()).and_then(|f| f.anew());
        let ours = ours.map_err(own)?;
        let disk = target.stat().map_err(own)?.st_dev;
        if ours.mount().map_err(own)? == mount {
            return Ok(Shelf {
                folder: Arc::new(ours),
                mount,
                disk,
                drives,
                names,
                batch,
                at_end: None,
            });
        }
        let folder = Arc::new(target.anew().map_err(own)?);
        sweep(files, &folder);
        let (at, all, wrote) = (folder.clone(), names.clone(), batch.clone());
        let at_end = files.app.at_end(move || clear(&at, &all, &wrote));
        Ok(Shelf {
            folder,
            mount,
            disk,
            drives,
            names,
            batch,
            at_end: Some(at_end),
        })
    }

    #[cfg(test)]
    pub fn on(folder: Folder) -> Shelf {
        Shelf {
            batch: super::steps::Steps::new(&folder).batch(),
            mount: folder.mount().unwrap(),
            disk: folder.stat().unwrap().st_dev,
            folder: Arc::new(folder),
            drives: Names::default(),
            names: Arc::default(),
            at_end: None,
        }
    }

    pub fn folder(&self) -> &Folder {
        &self.folder
    }

    pub fn batch(&self) -> &Batch {
        &self.batch
    }

    /// Who writes to it takes the turn of this disk.
    pub fn disk(&self) -> u64 {
        self.disk
    }

    /// Who works with it needs a place on these.
    pub fn drives(&self) -> &Names {
        &self.drives
    }

    /// Can go to `target` with a rename.
    pub fn reaches(&self, target: &Folder) -> bool {
        target.mount() == Ok(self.mount)
    }

    /// A name for one more. It is removed in the end if it is not `placed`.
    pub fn name(&self) -> OsString {
        let name = temporary();
        lock(&self.names).push(name.clone());
        name
    }

    pub fn placed(&self, name: &OsStr) {
        lock(&self.names).retain(|n| n != name);
    }

    /// Removes all that has no place. So the space is free again when the user reads the answer.
    pub fn clear(&self) {
        clear(&self.folder, &self.names, &self.batch);
    }
}

impl Drop for Shelf {
    /// The client has gone. This can be the one thread of the server, and a drive can hang.
    fn drop(&mut self) {
        if lock(&self.names).is_empty() {
            return;
        }
        let (folder, names) = (self.folder.clone(), self.names.clone());
        let batch = self.batch.clone();
        let at_end = self.at_end.take();
        let begun = thread::Builder::new().spawn(move || {
            clear(&folder, &names, &batch);
            drop(at_end); // until then the end of the program does it too
        });
        if let Err(e) = begun {
            log::line(&format!("temporary files are left: {e}"));
        }
    }
}

fn clear(folder: &Folder, names: &Mutex<Vec<OsString>>, batch: &Batch) {
    let all = lock(names).clone();
    if all.is_empty() {
        return;
    }
    for name in all {
        if let Err(e) = folder.remove_tree(&name)
            && e.status != StatusCode::NOT_FOUND
        {
            log::line(&format!("temporary file is left: {}", e.text));
        }
        lock(names).retain(|n| *n != name);
    }
    batch.forget();
}

/// Removes what a power cut or a pulled drive has left in a folder. Not each time: it can be a big one.
fn sweep(files: &Files, folder: &Folder) {
    // FAT and exFAT: pulled after a rename, both names can lead to the same data. To remove the
    // one left would break the file of the user
    if !folder.has_numbers() {
        return;
    }
    let Ok(this) = folder.stat().map(|s| (s.st_dev, s.st_ino)) else {
        return;
    };
    {
        let mut swept = lock(&files.swept);
        swept.retain(|(_, when)| when.elapsed() < AGAIN);
        if swept.iter().any(|(folder, _)| *folder == this) {
            return;
        }
        if swept.len() == SWEPT {
            swept.remove(0);
        }
        swept.push((this, Instant::now()));
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let before = now.unwrap_or_default().saturating_sub(OLD).as_secs() as i64;
    for (name, _) in folder.names().unwrap_or_default() {
        if is_temporary(&name) && folder.look(&name).is_ok_and(|s| s.st_mtime < before) {
            let what = shown(&name);
            match folder.remove_tree(&name) {
                Ok(()) => log::line(&format!("removed {what}, left by an earlier upload")),
                Err(e) => log::line(&format!("cannot remove {what}: {}", e.text)),
            }
        }
    }
}
