//! What was there before an install, and the way back to it. All is copied before the first change, and
//! the list is written last. So a list says: a change can have begun and did not end well. Putting back
//! can be done again and again.

use super::place::copy;
use crate::update::swap::{beside, cut, remove_all};
use crate::whole;
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const LIST: &str = "list.json";

pub struct Kept {
    /// Folder of the copies: 0, 1, ...
    dir: PathBuf,
    /// `had`: it was there.
    list: Vec<(PathBuf, bool)>,
}

impl Kept {
    /// None: no change was cut off.
    pub fn load(dir: &Path) -> Result<Option<Kept>, String> {
        let text = match whole::read(&dir.join(LIST), 1 << 20) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            text => text.map_err(|e| e.to_string())?,
        };
        let all: Value = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
        let one = |one: &Value| Some((one["path"].as_str()?.into(), one["had"].as_bool()?));
        let list = all.as_array().and_then(|all| all.iter().map(one).collect());
        let list = list.ok_or("the list of what was there cannot be read")?;
        Ok(Some(Kept {
            dir: dir.into(),
            list,
        }))
    }

    /// Folders of ours that can be missing stand before what is in them.
    pub fn save(dir: &Path, paths: &[PathBuf]) -> Result<Kept, String> {
        let mut list: Vec<(PathBuf, bool)> = Vec::new();
        let named = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
        remove_all(dir).map_err(|e| named(dir, e))?;
        fs::create_dir(dir).map_err(|e| named(dir, e))?;
        for path in paths {
            if list
                .iter()
                .any(|(gone, had)| !had && path.starts_with(gone))
            {
                continue;
            }
            let had = fs::symlink_metadata(path).is_ok();
            if had {
                let to = dir.join(list.len().to_string());
                copy(path, &to).map_err(|e| named(path, e))?;
            }
            list.push((path.clone(), had));
        }
        let mut all = Vec::new();
        for (path, had) in &list {
            let path = path.to_str().ok_or("a path is not UTF-8")?;
            all.push(json!({ "path": path, "had": had }));
        }
        let written = whole::sync_folder(dir)
            .and_then(|()| whole::write(&dir.join(LIST), json!(all).to_string().as_bytes()))
            .and_then(|()| whole::sync_folder(dir));
        written.map_err(|e| named(dir, e))?;
        Ok(Kept {
            dir: dir.into(),
            list,
        })
    }

    pub fn had(&self, path: &Path) -> bool {
        self.list.iter().any(|(one, had)| *had && one == path)
    }

    /// Goes on after an error: as much as can be is as before.
    pub fn restore(&self) -> Result<(), String> {
        let mut bad = Vec::new();
        for (n, (path, had)) in self.list.iter().enumerate() {
            let kept = self.dir.join(n.to_string());
            let new = beside(path, ".new");
            let done = remove_all(&new).and_then(|()| match had {
                false => remove_all(path),
                true if kept.is_dir() => remove_all(path).and_then(|()| copy(&kept, path)),
                true => copy(&kept, &new).and_then(|()| fs::rename(&new, path)),
            });
            cut(|| format!("way back of {}", path.display()));
            // its folder never came
            let fine = |e: &io::Error| e.kind() == io::ErrorKind::NotFound && !had;
            if let Err(e) = done.or_else(|e| if fine(&e) { Ok(()) } else { Err(e) }) {
                bad.push(format!("{}: {e}", path.display()));
            }
        }
        match bad.is_empty() {
            true => Ok(()),
            false => Err(bad.join("; ")),
        }
    }

    /// All is well: no way back any more. The list goes first.
    pub fn forget(self) -> Result<(), String> {
        let gone = fs::remove_file(self.dir.join(LIST)).and_then(|()| remove_all(&self.dir));
        gone.map_err(|e| format!("{}: {e}", self.dir.display()))
    }
}
