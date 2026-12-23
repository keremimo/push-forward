//! The Remote Script of a hack: a whole new folder, or the old one.

use super::*;
use crate::archive::Disk;
use crate::file::Reserve;
use crate::store::install::Private;
use std::io;
use std::path::PathBuf;

const OLD: &str = ".push-catalog-old";
const NEW: &str = ".push-catalog-new";

pub struct Payload {
    dir: PathBuf, // Remote Scripts
    name: String,
    from: PathBuf,
    _beside: Option<Private>, // from is in it, on the disk of dir
    swapped: bool,
    had: bool, // an old one, it has a hidden name now
}

impl Payload {
    /// The new one, complete. Goes into `work`, or right beside its place if that is another disk:
    /// a rename works only on one. fill: puts it there, it has so many bytes.
    pub fn new(
        p: &Places,
        name: &str,
        work: &Private,
        (reserve, bytes): (Reserve, u64),
        fill: impl FnOnce(&Path, Disk) -> io::Result<()>,
    ) -> io::Result<Payload> {
        use std::os::unix::fs::MetadataExt;
        let dir = p.remote_scripts.clone();
        let disk = |at: &Path| fs::metadata(at).map(|m| m.dev());
        let near = dir.ancestors().find_map(|at| disk(at).ok());
        let mut beside = None;
        if near != Some(disk(&work.path())?) {
            fs::create_dir_all(&dir)?;
            beside = Some(Private::new(&dir.join(format!(".{name}{NEW}")))?);
        }
        let into = beside.as_ref().unwrap_or(work);
        into.room(reserve, bytes)?;
        let from = into.path().join("payload");
        let room = || into.room(reserve, 0);
        let sync = |file: Option<&fs::File>| into.write_out(file);
        fill(
            &from,
            Disk {
                room: &room,
                sync: &sync,
            },
        )?;
        if let Some(beside) = &beside {
            beside.sync()?;
        }
        Ok(Payload {
            dir,
            name: name.into(),
            from,
            _beside: beside,
            swapped: false,
            had: false,
        })
    }

    pub fn to(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    fn old(&self) -> PathBuf {
        self.dir.join(format!(".{}{OLD}", self.name))
    }

    /// The old one gets a hidden name and is there until `done`. Err: it is back.
    pub fn swap(&mut self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        self.had = fs::symlink_metadata(self.to()).is_ok();
        if self.had {
            fs::rename(self.to(), self.old())?;
            file::cut_here();
        }
        self.swapped = true;
        let new = fs::rename(&self.from, self.to());
        new.and_then(|()| file::sync_folder(&self.dir))
            .inspect_err(|_| self.undo())
    }

    /// Back to the old one.
    pub fn undo(&mut self) {
        if std::mem::take(&mut self.swapped) {
            let _ = delete(&self.to(), &mut |_| ());
            if self.had {
                let _ = fs::rename(self.old(), self.to());
            }
            let _ = file::sync_folder(&self.dir);
        }
    }

    pub fn done(&self, say: Say) {
        if self.had {
            let _ = delete(&self.old(), say); // else the next install or remove does it
        }
    }
}

/// After a cut: an old one that has no new one yet goes back, all else that is hidden goes.
pub fn mend(p: &Places, say: Say) {
    let all = fs::read_dir(&p.remote_scripts).into_iter().flatten();
    for hidden in all.flatten() {
        let name = hidden.file_name();
        let Some(name) = name.to_str().and_then(|n| n.strip_prefix('.')) else {
            continue;
        };
        let hidden = hidden.path();
        if let Some(name) = name.strip_suffix(OLD) {
            let to = p.remote_scripts.join(name);
            if own_folder(p, &to).is_none() {
                continue;
            }
            if fs::symlink_metadata(&to).is_ok() {
                let _ = delete(&hidden, say);
                continue;
            }
            let back = fs::rename(&hidden, &to);
            let back = back.and_then(|()| file::sync_folder(&p.remote_scripts));
            if let Err(e) = back {
                say(&format!("error: {}: {e}", to.display()));
            }
        } else if name.ends_with(NEW) {
            let _ = delete(&hidden, say);
        }
    }
}
