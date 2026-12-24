//! Folders, copies and hashes. All that the store changes on the disk goes through `Disk`, in single
//! steps. It can end before each of them (power, kill, the end of Go), and `clean_up` puts it right.

use super::job::Job;
use crate::files::place::{Folder, NOT_PLAIN, Owner, reason, rename_new, rename_over, temporary};
use crate::files::steps::{Batch, Made, New, Steps};
use crate::link::Link;
use crate::log;
use crate::web::Refused;
use axum::http::StatusCode;
use rustix::fs::{CWD, Mode, OFlags, RenameFlags, fsync, openat, renameat_with};
use rustix::io::Errno;
use rustix::process::{getegid, geteuid};
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{File, Permissions};
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

#[cfg(test)]
pub mod cut;

/// Folders inside each other in one bundle. Each one is open while we are in it.
const DEEP: usize = 100;
const BUFFER: usize = 256 << 10;

/// Why a file or folder could not be read or changed. All but `Failed` say something about it.
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// Not there.
    Gone(String),
    /// There, but we never make such a thing: a link, a pipe, a name that is no text.
    Odd(String),
    /// No time left.
    Late,
    /// We know nothing about it.
    Failed(String),
}

pub type Done<T = ()> = Result<T, Fault>;

impl From<Fault> for String {
    fn from(fault: Fault) -> String {
        match fault {
            Fault::Gone(text) | Fault::Odd(text) | Fault::Failed(text) => text,
            Fault::Late => "no time left".into(),
        }
    }
}

impl From<Refused> for Fault {
    fn from(refused: Refused) -> Fault {
        Fault::Failed(refused.text)
    }
}

/// `e` came from this name.
pub fn fault(name: &OsStr, e: Errno) -> Fault {
    let name = name.display();
    match e {
        Errno::NOENT => Fault::Gone(format!("{name}: no such file")),
        Errno::LOOP | Errno::NOTDIR => Fault::Odd(format!("{name} is not a plain folder")),
        e => Fault::Failed(format!("{name}: {}", reason(e))),
    }
}

/// The end of a time. None: there is none.
#[derive(Clone, Copy)]
pub struct Clock(pub Option<Instant>);

impl Clock {
    pub fn late(&self) -> Done {
        match self.0.is_some_and(|end| Instant::now() >= end) {
            true => Err(Fault::Late),
            false => Ok(()),
        }
    }
}

/// One of the fixed folders.
pub fn top(path: &Path) -> Done<Folder> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let folder = openat(CWD, path, flags, Mode::empty());
    folder
        .map(Folder::from)
        .map_err(|e| fault(path.as_os_str(), e))
}

/// Not through a link.
pub fn enter(folder: &Folder, name: impl AsRef<OsStr>) -> Done<Folder> {
    let name = name.as_ref();
    folder.open(name).map_err(|e| fault(name, e))
}

/// The names from `base` to `path`.
pub fn below<'a>(base: &Path, path: &'a Path) -> Result<Vec<&'a OsStr>, String> {
    let names = path.strip_prefix(base).ok().and_then(|rest| {
        let names = rest.components().map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        });
        names.collect()
    });
    names.ok_or_else(|| format!("{} is outside {}", path.display(), base.display()))
}

/// Something has this name.
pub fn there(folder: &Folder, name: impl AsRef<OsStr>) -> Done<bool> {
    match folder.look(name.as_ref()) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(e) => Err(fault(name.as_ref(), e)),
    }
}

/// To read. No link, no pipe that holds us.
pub fn plain(folder: &Folder, name: &OsStr) -> Done<File> {
    folder.plain(name).map_err(|e| match e.status {
        StatusCode::NOT_FOUND => fault(name, Errno::NOENT),
        StatusCode::CONFLICT => Fault::Odd(e.text),
        _ if e.text == NOT_PLAIN => Fault::Odd(format!("{} is not a plain file", name.display())),
        _ => Fault::Failed(e.text),
    })
}

/// All of a small file.
pub fn read(folder: &Folder, name: &OsStr) -> Done<Vec<u8>> {
    let mut data = Vec::new();
    let read = plain(folder, name)?.read_to_end(&mut data);
    read.map_err(|e| Fault::Failed(format!("{}: {e}", name.display())))?;
    Ok(data)
}

pub fn hex(sum: Sha256) -> String {
    let mut text = String::new();
    for byte in sum.finalize() {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Reads all of it. `each` gets the pieces.
fn pieces(from: &mut File, name: &OsStr, mut each: impl FnMut(&[u8]) -> Done) -> Done<String> {
    let (mut sum, mut buffer) = (Sha256::new(), vec![0; BUFFER]);
    loop {
        let n = match from.read(&mut buffer) {
            Ok(0) => return Ok(hex(sum)),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Fault::Failed(format!("{}: {e}", name.display()))),
        };
        each(&buffer[..n])?;
        sum.update(&buffer[..n]);
    }
}

pub fn hash_file(folder: &Folder, name: &OsStr, clock: Clock) -> Done<String> {
    let mut file = plain(folder, name)?;
    #[cfg(test)]
    cut::read(&file)?;
    pieces(&mut file, name, |_| clock.late())
}

/// One hash over paths and contents of a bundle, the same as in Go.
pub fn hash_tree(folder: &Folder, name: &OsStr, clock: Clock) -> Done<String> {
    hash_but(folder, name, "", clock)
}

/// The same without files of the name `but`.
pub fn hash_but(folder: &Folder, name: &OsStr, but: &str, clock: Clock) -> Done<String> {
    let (tree, mut files) = (enter(folder, name)?, Vec::new());
    #[cfg(test)]
    cut::read(&tree)?;
    each_file(&tree, "", 0, &mut |folder, name, path| {
        if name != but {
            files.push((path.into(), hash_file(folder, name, clock)?));
        }
        Ok(())
    })?;
    Ok(hash_all(files))
}

/// Paths and hashes of files.
pub fn hash_all(mut files: Vec<(String, String)>) -> String {
    files.sort_unstable();
    let mut sum = Sha256::new();
    for (path, hash) in files {
        sum.update(format!("{} {path} {hash}\n", path.len()));
    }
    hex(sum)
}

/// It has this hash. Err: that cannot be known.
pub fn same_tree(folder: &Folder, name: &OsStr, hash: &str, clock: Clock) -> Done<bool> {
    known(hash_tree(folder, name, clock), hash)
}

pub fn same_file(folder: &Folder, name: &OsStr, hash: &str) -> Done<bool> {
    known(hash_file(folder, name, Clock(None)), hash)
}

fn known(got: Done<String>, hash: &str) -> Done<bool> {
    match got {
        Ok(got) => Ok(got == hash),
        Err(Fault::Gone(_) | Fault::Odd(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

type Each<'a> = dyn FnMut(&Folder, &OsStr, &str) -> Done + 'a;

/// All plain files below a folder: the folder it is in, its name, its path from the top.
fn each_file(folder: &Folder, at: &str, deep: usize, each: &mut Each) -> Done {
    let odd = |what: &OsStr, why: &str| Err(Fault::Odd(format!("{} {why}", what.display())));
    if deep > DEEP {
        return odd(at.as_ref(), "has too many folders inside each other");
    }
    for (name, kind) in folder.names().map_err(|e| fault(at.as_ref(), e))? {
        use crate::files::place::Kind;
        let Some(text) = name.to_str() else {
            return odd(&name, "is not a name in UTF-8");
        };
        let path = match at {
            "" => text.into(),
            at => format!("{at}/{text}"),
        };
        match kind {
            Kind::File => each(folder, &name, &path)?,
            Kind::Folder => each_file(&enter(folder, &name)?, &path, deep + 1, each)?,
            _ => return odd(path.as_ref(), "is a link or special file"),
        }
    }
    Ok(())
}

pub struct Disk {
    link: Link,
    steps: Arc<Steps>,
    /// ableton, for all that Live and the user see
    pub user: Owner,
    /// root
    ours: Owner,
    /// Live is stopped: a sync waits for nothing that others of us write.
    pub at_once: AtomicBool,
}

impl Disk {
    pub fn new(link: &Link, steps: Arc<Steps>, user: Owner) -> Disk {
        Disk {
            link: link.clone(),
            steps,
            user,
            ours: Owner {
                uid: geteuid().as_raw(),
                gid: getegid().as_raw(),
                setgid: false,
            },
            at_once: AtomicBool::new(false),
        }
    }

    /// For files of a job that nobody needs after a cut.
    pub fn steps(&self) -> &Steps {
        &self.steps
    }

    /// Before each change. Err: Go has ended, another owner can come.
    #[cfg_attr(not(test), allow(unused_variables))]
    fn begin(&self, what: &str, folder: &Folder, name: &OsStr) -> Done {
        #[cfg(test)]
        cut::step(what, folder, name, true)?;
        match self.link.open() {
            true => Ok(()),
            false => Err(Fault::Failed("Push Manager has ended".into())),
        }
    }

    /// Never replaces anything.
    pub fn rename(
        &self,
        from: &Folder,
        old: impl AsRef<OsStr>,
        to: &Folder,
        new: impl AsRef<OsStr>,
    ) -> Done {
        self.begin("rename", from, old.as_ref())?;
        rename_new(from, old.as_ref(), to, new.as_ref()).map_err(|e| fault(new.as_ref(), e))
    }

    /// The second half of a step: also when Go has ended. Never replaces anything.
    pub fn rename_too(&self, from: &Folder, old: &OsStr, to: &Folder, new: &OsStr) -> Done {
        #[cfg(test)]
        cut::step("rename too", from, old, false)?;
        rename_new(from, old, to, new).map_err(|e| fault(new, e))
    }

    /// Both are there, and change places in one step. An error: nothing has changed.
    pub fn exchange(&self, a: &Folder, name: &str, b: &Folder, other: &str) -> Done {
        self.begin("exchange", a, name.as_ref())?;
        renameat_with(a, name, b, other, RenameFlags::EXCHANGE)
            .map_err(|e| fault(other.as_ref(), e))
    }

    pub fn remove(&self, folder: &Folder, name: &OsStr) -> Done {
        self.begin("remove", folder, name)?;
        folder.unlink(name).map_err(|e| fault(name, e))
    }

    /// Only an empty one.
    pub fn remove_folder(&self, folder: &Folder, name: &OsStr) -> Done {
        self.begin("remove folder", folder, name)?;
        folder.unlink_folder(name).map_err(|e| fault(name, e))
    }

    pub fn remove_tree(&self, folder: &Folder, name: impl AsRef<OsStr>) -> Done {
        self.begin("remove tree", folder, name.as_ref())?;
        match folder.remove_tree(name.as_ref()) {
            Err(e) if e.status == StatusCode::NOT_FOUND => Ok(()),
            done => Ok(done?),
        }
    }

    /// A folder of ours. There already: that one.
    pub fn make(&self, folder: &Folder, name: impl AsRef<OsStr>) -> Done<Folder> {
        let name = name.as_ref();
        if there(folder, name)? {
            return enter(folder, name);
        }
        self.make_new(folder, name)
    }

    pub fn make_new(&self, folder: &Folder, name: &OsStr) -> Done<Folder> {
        self.begin("make", folder, name)?;
        let made = folder.make_hidden(name, 0o755, self.ours);
        made.map_err(|e| fault(name, e))
    }

    /// The same for the user, and if it is new. It has its owner when it gets its name: until then it
    /// lies in `hidden`, a folder of ours on the same disk.
    pub fn make_for_user(
        &self,
        folder: &Folder,
        name: &OsStr,
        hidden: &Folder,
    ) -> Done<(Folder, bool)> {
        if there(folder, name)? {
            return Ok((enter(folder, name)?, false));
        }
        self.begin("make", folder, name)?;
        let made = folder.make_folder(name, 0o755, self.user, hidden);
        Ok((made.map_err(|e| fault(name, e))?, true))
    }

    /// Renames in this folder are on the disk after it.
    pub fn sync(&self, folder: &Folder) -> Done {
        self.begin("sync", folder, ".".as_ref())?;
        let file = folder.as_fd().try_clone_to_owned();
        let file = file.map_err(|e| Fault::Failed(e.to_string()))?;
        self.sync_now(folder, &file.into())
    }

    fn sync_now(&self, folder: &Folder, file: &File) -> Done {
        match self.at_once.load(Ordering::Relaxed) {
            true => fsync(file).map_err(|e| fault("disk".as_ref(), e))?,
            false => self
                .steps
                .settle(&self.steps.batch(), folder, New::One(file))?,
        }
        #[cfg(test)]
        cut::synced(&[file.metadata().unwrap().ino()]);
        Ok(())
    }

    /// Replaces a small file of ours. After a cut it is the old or the new one.
    pub fn write(&self, folder: &Folder, name: &str, data: &[u8]) -> Done {
        self.write_as(folder, name, data, 0o644)
    }

    pub fn write_as(&self, folder: &Folder, name: &str, data: &[u8], mode: u32) -> Done {
        let new = OsString::from(format!("{name}.tmp"));
        let own = |e| fault(&new, e);
        self.begin("write", folder, &new)?;
        match folder.unlink(&new) {
            Err(Errno::NOENT) | Ok(()) => {}
            Err(e) => return Err(own(e)),
        }
        let written = (|| {
            let mut file = folder.new_file(&new).map_err(own)?;
            #[cfg(test)]
            cut::wrote(&file);
            let done = file.write_all(data);
            let done = done.and_then(|()| file.set_permissions(Permissions::from_mode(mode)));
            done.map_err(|e| own(Errno::from_io_error(&e).unwrap_or(Errno::IO)))?;
            self.begin("sync", folder, &new)?;
            self.sync_now(folder, &file)?;
            self.begin("rename over", folder, &new)?;
            rename_over(folder, &new, folder, name.as_ref()).map_err(own)
        })();
        if written.is_err() {
            let _ = self.remove(folder, &new);
            return written;
        }
        let Err(e) = self.sync(folder) else {
            return Ok(());
        };
        // who hears an error takes the change back. But it is there
        if read(folder, name.as_ref()).is_ok_and(|now| now == data) {
            log::line(&format!("plugins: {name}: {}", String::from(e)));
            return Ok(());
        }
        Err(e)
    }

    /// For all that one job copies into `on`: `settle` ends it.
    pub fn copies<'a>(&'a self, job: &'a Job, on: &'a Folder) -> Copies<'a> {
        Copies {
            disk: self,
            job,
            on,
            batch: self.steps.batch(),
            made: Made::default(),
        }
    }
}

/// The only way that much data takes to the disk.
pub struct Copies<'a> {
    disk: &'a Disk,
    job: &'a Job,
    on: &'a Folder,
    batch: Batch,
    /// Whole, and not synced yet.
    made: Made,
}

impl Copies<'_> {
    /// To a new file for the user. Gives the hash of what was written. A copy and no rename: the source
    /// can have a second name, or be open for writing.
    pub fn file(&mut self, from: &Folder, name: &OsStr) -> Done<String> {
        self.one(from, self.on, name, name.as_ref())
    }

    /// `path`: the new one's, from `on`.
    fn one(&mut self, from: &Folder, to: &Folder, name: &OsStr, path: &Path) -> Done<String> {
        let Disk { steps, user, .. } = self.disk;
        let mut old = plain(from, name)?;
        self.disk.begin("copy", to, name)?;
        let new = to.new_file(name).map_err(|e| fault(name, e))?;
        #[cfg(test)]
        cut::wrote(&new);
        steps.one_more(name, &new)?;
        let hash = pieces(&mut old, name, |piece| {
            self.job.stopped().map_err(Fault::Failed)?;
            Ok(steps.write(&self.batch, name, &new, piece)?)
        })?;
        steps.whole(&self.batch, name, &new)?;
        let runs = old.metadata().is_ok_and(|m| m.mode() & 0o100 != 0);
        user.give(&new, if runs { 0o755 } else { 0o644 });
        let number = new.metadata().map_err(|e| Fault::Failed(e.to_string()))?;
        self.made.file(path, number.ino());
        self.sync_some()?;
        Ok(hash)
    }

    /// The bundle `name` in `from`, to a new one, for the user. Gives its hash.
    pub fn tree(&mut self, from: &Folder, name: &OsStr) -> Done<String> {
        Ok(hash_all(self.files(from, name)?))
    }

    /// The same for any folder. Gives the path in it and the hash of each file.
    pub fn files(&mut self, from: &Folder, name: &OsStr) -> Done<Vec<(String, String)>> {
        let (from, mut files) = (enter(from, name)?, Vec::new());
        self.level(&from, self.on, name.as_ref(), "", 0, &mut files)?;
        Ok(files)
    }

    /// `at`: the path in the bundle, "" for all of `top`.
    fn level(
        &mut self,
        from: &Folder,
        to: &Folder,
        top: &Path,
        at: &str,
        deep: usize,
        files: &mut Vec<(String, String)>,
    ) -> Done {
        use crate::files::place::Kind;
        if deep > DEEP {
            let text = format!("{at} has too many folders inside each other");
            return Err(Fault::Odd(text));
        }
        let whole = top.join(at);
        let name = whole.file_name().unwrap_or_default();
        let new = self.disk.make_new(to, name)?;
        self.disk.steps.one_more(name, &new)?;
        for (name, kind) in from.names().map_err(|e| fault(name, e))? {
            let Some(text) = name.to_str() else {
                let text = format!("{} is not a name in UTF-8", name.display());
                return Err(Fault::Odd(text));
            };
            let path = match at {
                "" => text.into(),
                at => format!("{at}/{text}"),
            };
            match kind {
                Kind::File => {
                    let hash = self.one(from, &new, &name, &top.join(&path))?;
                    files.push((path, hash));
                }
                Kind::Folder => {
                    let from = enter(from, &name)?;
                    self.level(&from, &new, top, &path, deep + 1, files)?;
                }
                _ => return Err(Fault::Odd(format!("{path} is a link or special file"))),
            }
        }
        // last: until here nobody else could change a name in it
        self.disk.user.give(&new, 0o755);
        let number = new.stat().map_err(|e| fault(name, e))?.st_ino;
        self.made.folder(&whole, number);
        self.sync_some()
    }

    /// Many: some at a time, and others have their turn.
    fn sync_some(&mut self) -> Done {
        match self.made.is_group() {
            true => self.sync_made(),
            false => Ok(()),
        }
    }

    /// Only what is new. A sync of the whole disk would write what others left waiting there, and
    /// Live waits for that.
    fn sync_made(&mut self) -> Done {
        let made = std::mem::take(&mut self.made);
        self.disk.begin("settle", self.on, ".".as_ref())?;
        let steps = &self.disk.steps;
        steps.settle(&self.batch, self.on, New::Each(&made))?;
        #[cfg(test)]
        cut::synced(&made.numbers());
        Ok(())
    }

    /// All of it is on the disk after this, with its names: before the state tells of it.
    pub fn settle(mut self) -> Done {
        self.sync_made()?;
        self.disk.sync(self.on)
    }
}

/// A new name that begins with `kind`.
pub fn new_name(kind: &str) -> String {
    let random = temporary();
    let random = random.to_string_lossy();
    format!("{kind}{}", random.rsplit('-').next().unwrap_or_default())
}

/// As text. All paths of ours are.
pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn path_in(folder: &str, name: &str) -> String {
    format!("{folder}/{name}")
}

/// Last part of a path.
pub fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// All before it.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}
