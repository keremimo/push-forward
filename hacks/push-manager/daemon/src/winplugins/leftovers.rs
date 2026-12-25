//! What an installer that did not finish leaves on the Windows drive: all that was made there since its
//! start. Live's plugins use the same drive, so nothing goes before the user has seen the list.
//!
//! left.json, in windows-plugins/, has the list until the user deletes or keeps it, or until an installer
//! brings a plugin: that one can need the same folders.

use super::host::{Host, PREFIX, count, lock, remove_slowly};
use super::installer::skipped;
use crate::files::place::{Folder, Kind, Moment, temporary};
use crate::log;
use crate::plugins::disk::{enter, fault, top};
use rustix::io::Errno;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;

const FILE: &str = "left.json";
/// Folders inside each other.
const DEEP: usize = 60;

/// A file, or a folder with all in it.
#[derive(Clone, Debug, PartialEq)]
struct Left {
    /// From drive_c.
    path: Vec<String>,
    bytes: u64,
    /// With this it is the same one, and no newer one with its name.
    made: Moment,
    node: u64,
}

impl Left {
    fn json(&self) -> Value {
        json!({ "path": self.path, "bytes": self.bytes, "made": [self.made.0, self.made.1], "node": self.node })
    }

    fn read(from: &Value) -> Option<Left> {
        let path = from["path"].as_array()?.iter();
        let path: Vec<String> = path
            .map(|name| name.as_str().map(String::from))
            .collect::<Option<_>>()?;
        Some(Left {
            path: Some(path).filter(|path| !path.is_empty())?,
            bytes: from["bytes"].as_u64()?,
            made: (
                from["made"][0].as_i64()?,
                from["made"][1].as_u64()?.try_into().ok()?,
            ),
            node: from["node"].as_u64()?,
        })
    }

    /// The folder it is in. None: it is gone, or another one has its name.
    fn home(&self, drive: &Folder) -> Option<Folder> {
        let (name, parents) = self.path.split_last()?;
        let mut at = drive.again().ok()?;
        for parent in parents {
            at = at.open(parent.as_ref()).ok()?; // through no link
        }
        let same = at.born(name.as_ref()) == Ok(Some((self.made, self.node)));
        same.then_some(at)
    }
}

impl Host {
    /// Now, as the disk counts it. None: this disk does not know when a file was made.
    pub(super) fn disk_time(&self) -> Option<Moment> {
        let (dir, name) = (top(&self.dir).ok()?, temporary());
        dir.new_file(&name).ok()?;
        let born = dir.born(&name);
        let _ = dir.unlink(&name);
        born.ok()?.map(|(made, _)| made)
    }

    fn drive_c(&self) -> Result<Folder, String> {
        Ok(enter(&top(&self.dir.join(PREFIX))?, "drive_c")?)
    }

    fn read_left(&self) -> Vec<Left> {
        let data = fs::read(self.dir.join(FILE)).unwrap_or_default();
        let data: Value = serde_json::from_slice(&data).unwrap_or_default();
        let all = data.as_array().into_iter().flatten();
        all.filter_map(Left::read).collect()
    }

    /// The folder is root's: no link can be there.
    fn save_left(&self, all: &[Left]) -> Result<(), String> {
        let path = self.dir.join(FILE);
        let own = |e: std::io::Error| format!("{}: {e}", path.display());
        if all.is_empty() {
            return match fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(own(e)),
                _ => Ok(()),
            };
        }
        let new = path.with_extension("new");
        let text = Value::from(all.iter().map(Left::json).collect::<Vec<_>>()).to_string();
        fs::write(&new, text).map_err(own)?;
        fs::rename(&new, &path).map_err(own)
    }

    /// As Windows sees them, and their bytes.
    pub(super) fn shown_left(&self) -> Vec<(String, u64)> {
        let all = self.read_left().into_iter();
        all.map(|left| (format!("C:\\{}", left.path.join("\\")), left.bytes))
            .collect()
    }

    /// An installer that started at `since` did not finish. Also what is still there of one before.
    pub(super) fn find_left(&self, since: Moment) -> Result<(), String> {
        let _one = lock(&self.work);
        let drive = self.drive_c()?;
        let mut all = self.read_left();
        all.retain(|left| left.home(&drive).is_some());
        let mut new = Vec::new();
        look(&drive, &mut Vec::new(), since, &mut new);
        new.retain(|new| !all.iter().any(|old| new.path.starts_with(&old.path)));
        all.extend(new);
        for left in &mut all {
            let name = left.path.last().map(String::as_str).unwrap_or_default();
            left.bytes = left.home(&drive).map_or(0, |at| size(&at, name));
        }
        self.save_left(&all)
    }

    /// The user keeps it, or a plugin can need it.
    pub(super) fn keep_left(&self) -> Result<(), String> {
        let _one = lock(&self.work);
        self.save_left(&[])
    }

    /// What cannot go stays in the list.
    pub(super) fn delete_left(&self, stop: &dyn Fn() -> bool) -> Result<(), String> {
        let _one = lock(&self.work);
        let drive = self.drive_c()?;
        let (mut stays, mut trouble) = (Vec::new(), Ok(()));
        for left in self.read_left() {
            if stop() {
                stays.push(left);
                continue;
            }
            let Some(at) = left.home(&drive) else {
                continue;
            };
            let name = left.path.last().map(String::as_str).unwrap_or_default();
            let gone = remove_slowly(&at, name.as_ref())
                .and_then(|()| at.remove_tree(name.as_ref()).map_err(|e| e.text));
            if let Err(e) = gone {
                log::line(&format!("wine: leftovers: {e}"));
                trouble = trouble.and(Err(e));
                stays.push(left);
            }
        }
        *lock(&self.counted) = None;
        self.save_left(&stays)?;
        trouble
    }
}

fn size(at: &Folder, name: &str) -> u64 {
    match at.open(name.as_ref()) {
        Ok(folder) => count(&folder).unwrap_or(0),
        Err(_) => at
            .look(name.as_ref())
            .map_or(0, |s| s.st_blocks as u64 * 512),
    }
}

/// The highest names that were made since then: not what is in them. Programs work there meanwhile, so
/// what cannot be read is left out.
fn look(folder: &Folder, at: &mut Vec<OsString>, since: Moment, found: &mut Vec<Left>) {
    let Ok(names) = folder.names() else { return };
    for (name, kind) in names {
        if !matches!(kind, Kind::File | Kind::Folder) || name.to_str().is_none() {
            continue;
        }
        at.push(name);
        let name = &at[at.len() - 1];
        if !skipped(at) {
            match folder.born(name) {
                Ok(Some((made, node))) if made >= since => found.push(Left {
                    path: at
                        .iter()
                        .map(|name| name.to_string_lossy().into())
                        .collect(),
                    bytes: 0,
                    made,
                    node,
                }),
                Ok(_) if kind == Kind::Folder && at.len() < DEEP => {
                    if let Ok(next) = folder.open(name) {
                        look(&next, at, since, found);
                    }
                }
                Ok(_) | Err(Errno::NOENT) => {}
                Err(e) => log::line(&format!("wine: {}", String::from(fault(name, e)))),
            }
        }
        at.pop();
    }
}
