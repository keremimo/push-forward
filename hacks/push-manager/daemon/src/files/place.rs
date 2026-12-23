//! the only way to a file of the user. a path is checked as text, then its links are followed, and
//! where it ends is opened without any link. from there on only opened folders and single names: who
//! changes a link meanwhile leads us nowhere.

use crate::link::Hello;
use crate::log;
use crate::web::Refused;
use axum::http::StatusCode;
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Gid, Mode, OFlags, RenameFlags, Stat, StatxFlags, Uid, fchmod,
    fchown, fcntl_setfl, fstat, makedev, mkdirat, openat, renameat, renameat_with, stat, statat,
    statx, unlinkat,
};
use rustix::io::Errno;
use rustix::rand::{GetRandomFlags, getrandom};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

pub const LINK_OUT: &str = "This link leads out of the folders that Push Manager may use.";
pub const NOT_PLAIN: &str = "This is not a plain file.";
const MOUNTED: &str = "Another disk is mounted in this folder. Nothing was deleted.";
const CHANGED: &str = "Somebody changed this folder just now. Try again.";
const NO_DRIVE: &str = "This drive is not plugged in.";
/// Temporary names in folders of the user, and in files-tmp. Go's code has the same.
const TEMPORARY: &str = ".push-upload-";
const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

const STICKY: u32 = 0o1000;
const SETGID: u32 = 0o2000;

/// Settings: what may be used.
pub struct Roots {
    allowed: Vec<PathBuf>,
    /// Advanced mode can read all of it.
    files: PathBuf,
    /// Each name in it is a drive, and counts as a root.
    media: PathBuf,
}

/// A path that is good as text.
pub struct Asked<'a> {
    roots: &'a Roots,
    path: PathBuf, // cleaned
    advanced: bool,
}

/// A path, found.
pub struct Place {
    /// Deepest folder on the way that is there.
    pub folder: Folder,
    /// Folders between it and the name. Not empty: they are not there.
    pub missing: Vec<OsString>,
    /// ".": the root itself.
    pub name: OsString,
    /// Where it is, without links. Only to compare, and to find links in it.
    pub real: PathBuf,
    protected: bool,
}

/// An opened folder. Names are single ones, never paths.
pub struct Folder(OwnedFd);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Folder,
    File,
    Link,
    Else,
}

/// Of new files and folders: that of the folder they go in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Owner {
    uid: u32,
    gid: u32,
    setgid: bool, // new folders get it too, as from the kernel
}

/// The path as Go's filepath.Clean gives it.
fn clean(path: &OsStr) -> PathBuf {
    let mut out = PathBuf::new();
    for part in Path::new(path).components() {
        match part {
            Component::ParentDir if out.file_name().is_some() && !out.ends_with("..") => {
                out.pop();
            }
            Component::ParentDir if out.has_root() => {}
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// As Go puts paths together: with "/", then cleaned. An absolute second one stays below the first.
fn join(folder: &Path, more: &OsStr) -> PathBuf {
    let mut path = folder.as_os_str().to_owned();
    path.push("/");
    path.push(more);
    clean(&path)
}

/// Name of an uploaded file, without folders. As Go's filepath.Base. None: there is no name in it.
pub fn base(name: &OsStr) -> Option<OsString> {
    let mut parts = name.as_bytes().split(|b| *b == b'/');
    let last = parts.rfind(|p| !p.is_empty())?;
    (last != b".").then(|| OsStr::from_bytes(last).to_owned())
}

/// Field relativePath. None: it says nothing.
pub fn relative(text: &OsStr) -> Result<Option<OsString>, Refused> {
    let path = clean(text);
    if path.is_absolute() || path.starts_with("..") {
        return Err(failed(format!("invalid relative path: {}", path.display())));
    }
    Ok((path != Path::new(".")).then(|| path.into_os_string()))
}

/// Single line, always UTF-8.
pub fn shown(name: &OsStr) -> String {
    name.to_string_lossy()
        .replace(|c: char| c.is_control(), " ")
}

/// An error of the system, with the status that Go gives it.
pub fn fault(name: &OsStr, e: Errno) -> Refused {
    let reason = match e {
        Errno::NOENT => return Refused::new(StatusCode::NOT_FOUND, "not found"),
        Errno::ACCESS | Errno::PERM => return Refused::new(StatusCode::FORBIDDEN, "forbidden"),
        Errno::NOSPC | Errno::DQUOT => {
            let text = "Not enough space: the disk is full.";
            return Refused::new(StatusCode::INSUFFICIENT_STORAGE, text);
        }
        e => reason(e),
    };
    failed(format!("{}: {reason}", shown(name)))
}

/// musl has other words for some than all else on the Push.
pub fn reason(e: Errno) -> String {
    let words = match e {
        Errno::NAMETOOLONG => "File name too long",
        Errno::XDEV => "Invalid cross-device link",
        Errno::LOOP => "Too many levels of symbolic links",
        Errno::BUSY => "Device or resource busy",
        Errno::IO => "Input/output error",
        Errno::MFILE => "Too many open files",
        e => {
            let text = io::Error::from(e).to_string();
            return text.split(" (os error").next().unwrap_or(&text).into();
        }
    };
    words.into()
}

/// The same after an open that follows no link. LOOP: there was none a moment ago.
pub fn missed(name: &OsStr, e: Errno) -> Refused {
    match e {
        Errno::LOOP => changed(),
        e => fault(name, e),
    }
}

pub fn failed(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text)
}

pub fn changed() -> Refused {
    Refused::new(StatusCode::CONFLICT, CHANGED)
}

fn link_out() -> Refused {
    Refused::new(StatusCode::FORBIDDEN, LINK_OUT)
}

fn not_plain() -> Refused {
    Refused::new(StatusCode::FORBIDDEN, NOT_PLAIN)
}

fn errno(e: io::Error) -> Errno {
    Errno::from_io_error(&e).unwrap_or(Errno::INVAL) // a zero byte in the name
}

/// A new temporary name.
pub fn temporary() -> OsString {
    let mut random = [0; 26];
    while getrandom(&mut random, GetRandomFlags::empty()) != Ok(random.len()) {}
    let letters = random.map(|b| LETTERS[usize::from(b % 32)]);
    OsString::from_vec([TEMPORARY.as_bytes(), &letters].concat())
}

/// One of ours, or of Go's code. Exactly: a user's file can begin the same.
pub fn is_temporary(name: &OsStr) -> bool {
    let rest = name.as_bytes().strip_prefix(TEMPORARY.as_bytes());
    rest.is_some_and(|r| r.len() == 26 && r.iter().all(|b| LETTERS.contains(b)))
}

impl Roots {
    pub fn new(hello: &Hello) -> Roots {
        let all = hello.roots.iter();
        Roots {
            allowed: all.map(|r| clean(r.as_os_str())).collect(),
            files: clean(hello.files.as_os_str()),
            media: clean(hello.media.as_os_str()),
        }
    }

    #[cfg(test)]
    pub fn for_tests(allowed: &[&Path]) -> Roots {
        Roots {
            allowed: allowed.iter().map(|p| p.into()).collect(),
            files: "/data".into(),
            media: "/run/media".into(),
        }
    }

    /// Checks the text. `advanced` is for reading only.
    pub fn ask(&self, path: &OsStr, advanced: bool) -> Result<Asked<'_>, Refused> {
        let cleaned = clean(path);
        let advanced = advanced && cleaned.starts_with(&self.files);
        if !advanced && !self.allowed.iter().any(|r| cleaned.starts_with(r)) {
            let path = path.to_string_lossy();
            let text = format!("path not allowed: {path} (must be under an allowed root)");
            return Err(failed(text));
        }
        Ok(Asked {
            roots: self,
            path: cleaned,
            advanced,
        })
    }

    /// Follows links and opens where it ends. `last`: also a link at the last name.
    fn find(&self, path: &Path, last: bool, advanced: bool) -> Result<Place, Refused> {
        let shown = path.file_name().unwrap_or(path.as_os_str());
        let (there, mut rest) = real(path, last).map_err(|e| fault(shown, e))?;
        let full = rest.iter().fold(there.clone(), |p, name| p.join(name));
        let mut refused = link_out();
        for root in self.allowed.iter().chain(advanced.then_some(&self.files)) {
            let Ok(top) = fs::canonicalize(root) else {
                // not there: then the path is not either, and no link leads out
                if real(root, true).is_ok_and(|(there, rest)| {
                    full.starts_with(rest.iter().fold(there, |p, name| p.join(name)))
                }) {
                    refused = fault(shown, Errno::NOENT);
                }
                continue;
            };
            if !full.starts_with(&top) {
                continue;
            }
            let (folder, name) = match rest.pop() {
                _ if full == top => (top.as_path(), ".".into()),
                Some(name) => (there.as_path(), name),
                None => (
                    there.parent().unwrap_or(&there),
                    there.file_name().unwrap_or(OsStr::new(".")).to_owned(),
                ),
            };
            return Ok(Place {
                folder: open_below(&top, folder)?,
                missing: rest,
                name,
                protected: false,
                real: full,
            });
        }
        Err(refused)
    }

    /// A root, a folder with a root in it, or a drive. A plain file beside the drives is none, see
    /// `Place::may_go`.
    fn protects(&self, real: &Path) -> bool {
        self.beside_drives(real)
            || self
                .allowed
                .iter()
                .any(|root| fs::canonicalize(root).is_ok_and(|root| root.starts_with(real)))
    }

    fn beside_drives(&self, real: &Path) -> bool {
        fs::canonicalize(&self.media).is_ok_and(|media| real.parent() == Some(&media))
    }

    /// A link that was found in a folder of the user: the plain file that it means.
    pub fn follow(&self, link: &Path) -> Result<File, Refused> {
        let place = self.find(link, true, false)?;
        place.want_folder()?;
        place.folder.plain(&place.name)
    }
}

/// The deepest part that is there, without links, and the names after it.
fn real(path: &Path, last: bool) -> Result<(PathBuf, Vec<OsString>), Errno> {
    let mut at = path;
    let mut rest = Vec::new();
    let mut up = |at: &mut &Path| match (at.parent(), at.file_name()) {
        (Some(parent), Some(name)) => {
            rest.push(name.to_owned());
            *at = parent;
            true
        }
        _ => false,
    };
    if !last {
        up(&mut at);
    }
    loop {
        match fs::symlink_metadata(at).map_err(errno) {
            Ok(_) => break,
            Err(Errno::NOENT) if up(&mut at) => {}
            Err(e) => return Err(e),
        }
    }
    let there = fs::canonicalize(at).map_err(errno)?;
    rest.reverse();
    Ok((there, rest))
}

/// `folder` is in `top`, and both have no links. One on the way now: somebody was faster. Name by
/// name and not with openat2: the same safety, and it is the same on each kernel and in our tests.
fn open_below(top: &Path, folder: &Path) -> Result<Folder, Refused> {
    if !folder.starts_with(top) {
        return Err(link_out());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut at = openat(CWD, "/", flags, Mode::empty())
        .map(Folder)
        .map_err(|e| fault(OsStr::new("/"), e))?;
    for part in folder.components() {
        if let Component::Normal(name) = part {
            at = at.open(name).map_err(|e| missed(name, e))?;
        }
    }
    Ok(at)
}

impl<'a> Asked<'a> {
    /// For answers: last part of the path, as text it can be anything.
    pub fn name(&self) -> &OsStr {
        self.path.file_name().unwrap_or(OsStr::new("/"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// In the allowed roots, not only in what advanced mode can read.
    pub fn in_roots(&self) -> bool {
        self.roots.allowed.iter().any(|r| self.path.starts_with(r))
    }

    pub fn is_media(&self) -> bool {
        self.path == self.roots.media
    }

    /// What is below it, for a new file. Not checked as text again: `ask` does.
    pub fn below(&self, more: &OsStr) -> Result<Asked<'a>, Refused> {
        self.roots.ask(join(&self.path, more).as_os_str(), false)
    }

    /// To read what is there: a link counts as its target.
    pub fn to_read(&self) -> Result<Place, Refused> {
        self.roots.find(&self.path, true, self.advanced)
    }

    /// The same, but a link may not lead from a root to the rest that advanced mode can read.
    pub fn to_read_in_roots(&self) -> Result<Place, Refused> {
        self.roots.find(&self.path, true, false)
    }

    /// To act on the name itself: a link is only a link. Never with advanced.
    pub fn to_write(&self) -> Result<Place, Refused> {
        let root = self.roots.allowed.contains(&self.path);
        let mut place = self.roots.find(&self.path, root, false)?;
        place.protected = self.roots.protects(&place.real);
        Ok(place)
    }

    /// The same for something new. Refused if its drive is not there: it would lie in memory.
    pub fn to_make(&self) -> Result<Place, Refused> {
        self.on_a_drive(self.to_write()?, false)
    }

    /// The same for a new name of something that is there.
    pub fn to_move(&self) -> Result<Place, Refused> {
        self.on_a_drive(self.to_write()?, true)
    }

    fn on_a_drive(&self, place: Place, beside: bool) -> Result<Place, Refused> {
        let Ok(media) = fs::canonicalize(&self.roots.media) else {
            return Ok(place);
        };
        if !place.real.starts_with(&media) || place.real == media {
            return Ok(place);
        }
        if beside && place.real.parent() == Some(&media) {
            return Ok(place); // from there to there. From another disk is refused by the kernel
        }
        let own = |e| fault(self.name(), e);
        let drives = stat(&media).map_err(own)?.st_dev;
        if place.folder.stat().map_err(own)?.st_dev == drives {
            return Err(Refused::new(StatusCode::CONFLICT, NO_DRIVE));
        }
        Ok(place)
    }
}

impl Place {
    /// The folder of the name must be there.
    pub fn want_folder(&self) -> Result<(), Refused> {
        match self.missing.first() {
            Some(name) => Err(fault(name, Errno::NOENT)),
            None => Ok(()),
        }
    }

    pub fn look(&self) -> Result<Stat, Errno> {
        if !self.missing.is_empty() {
            return Err(Errno::NOENT);
        }
        self.folder.look(&self.name)
    }

    /// Err: a root or a drive, `what` with it is refused.
    pub fn may_go(&self, what: &str) -> Result<(), Refused> {
        let beside = self.protected && self.look().is_ok_and(|s| kind(&s) == Kind::File);
        if self.protected && !beside {
            let text = format!("cannot {what} an allowed root directory or a drive");
            return Err(failed(text));
        }
        Ok(())
    }

    /// Opens the folder of the name. Those that are missing are made, all or none. Gives the names
    /// that are new too.
    pub fn make_folders(&self) -> Result<Made, Refused> {
        let mut made = Made {
            folder: self.folder.again().map_err(|e| fault(&self.name, e))?,
            new: Vec::new(),
        };
        for name in &self.missing {
            match made.next(name) {
                Ok(()) => {}
                Err(e) => {
                    made.take_back();
                    return Err(missed(name, e));
                }
            }
        }
        Ok(made)
    }
}

/// Folders on the way to a new file.
pub struct Made {
    pub folder: Folder,
    new: Vec<(Folder, OsString)>, // the folder above, and its name
}

impl Made {
    fn next(&mut self, name: &OsStr) -> Result<(), Errno> {
        let next = match self.folder.open(name) {
            Err(Errno::NOENT) => {
                let owner = self.folder.owner()?;
                match self.folder.make_folder(name, 0o755, owner) {
                    Ok(folder) => {
                        self.new.push((self.folder.again()?, name.to_owned()));
                        folder
                    }
                    Err(Errno::EXIST) => self.folder.open(name)?, // somebody was faster
                    Err(e) => return Err(e),
                }
            }
            there => there?,
        };
        self.folder = next;
        Ok(())
    }

    /// The file did not come. Only empty ones go: another one can have used them already.
    pub fn take_back(&mut self) {
        while let Some((above, name)) = self.new.pop() {
            if above.unlink_folder(&name).is_err() {
                break;
            }
        }
    }
}

pub fn kind(s: &Stat) -> Kind {
    match FileType::from_raw_mode(s.st_mode) {
        FileType::Directory => Kind::Folder,
        FileType::RegularFile => Kind::File,
        FileType::Symlink => Kind::Link,
        _ => Kind::Else,
    }
}

impl From<OwnedFd> for Folder {
    fn from(folder: OwnedFd) -> Folder {
        Folder(folder)
    }
}

impl AsFd for Folder {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Folder {
    /// The same folder as an opened file.
    pub fn of(file: impl AsFd) -> Result<Folder, Errno> {
        rustix::io::fcntl_dupfd_cloexec(file, 0).map(Folder)
    }

    /// A folder in it, not through a link. LOOP: it is one.
    pub fn open(&self, name: &OsStr) -> Result<Folder, Errno> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        match openat(&self.0, name, flags, Mode::empty()) {
            // a link and DIRECTORY: the kernel says only that it is no folder. a folder now: it was one
            Err(Errno::NOTDIR)
                if self
                    .look(name)
                    .is_ok_and(|s| matches!(kind(&s), Kind::Link | Kind::Folder)) =>
            {
                Err(Errno::LOOP)
            }
            folder => folder.map(Folder),
        }
    }

    /// The same, but XDEV if another disk is mounted there, also the same disk a second time.
    fn open_on_mount(&self, name: &OsStr, mount: u64) -> Result<Folder, Errno> {
        let folder = self.open(name)?;
        (folder.mount()? == mount)
            .then_some(folder)
            .ok_or(Errno::XDEV)
    }

    pub fn again(&self) -> Result<Folder, Errno> {
        Folder::of(&self.0)
    }

    pub fn look(&self, name: &OsStr) -> Result<Stat, Errno> {
        statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)
    }

    pub fn stat(&self) -> Result<Stat, Errno> {
        fstat(&self.0)
    }

    pub fn owner(&self) -> Result<Owner, Errno> {
        let s = self.stat()?;
        Ok(Owner {
            uid: s.st_uid,
            gid: s.st_gid,
            setgid: s.st_mode & SETGID != 0,
        })
    }

    /// Names and kinds, by bytes.
    pub fn names(&self) -> Result<Vec<(OsString, Kind)>, Errno> {
        let mut all = Vec::new();
        for entry in Dir::read_from(&self.0)? {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            let name = OsStr::from_bytes(name);
            let kind = match entry.file_type() {
                FileType::Directory => Kind::Folder,
                FileType::RegularFile => Kind::File,
                FileType::Symlink => Kind::Link,
                FileType::Unknown => match self.look(name) {
                    Ok(s) => kind(&s),
                    Err(Errno::NOENT) => continue,
                    Err(e) => return Err(e),
                },
                _ => Kind::Else,
            };
            all.push((name.to_owned(), kind));
        }
        all.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(all)
    }

    /// Opens a plain file to read. A pipe would hold us, and to open some devices does something.
    pub fn plain(&self, name: &OsStr) -> Result<File, Refused> {
        let own = |e| match e {
            Errno::NXIO => not_plain(), // socket, put there just now
            e => missed(name, e),
        };
        if kind(&self.look(name).map_err(own)?) != Kind::File {
            return Err(not_plain());
        }
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = openat(&self.0, name, flags, Mode::empty()).map_err(own)?;
        if kind(&fstat(&file).map_err(own)?) != Kind::File {
            return Err(not_plain());
        }
        fcntl_setfl(&file, OFlags::empty()).map_err(own)?; // Go gets it
        Ok(file.into())
    }

    /// A new file, only ours until it has its owner.
    pub fn new_file(&self, name: &OsStr) -> Result<File, Errno> {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        openat(&self.0, name, flags, Mode::RUSR | Mode::WUSR).map(File::from)
    }

    /// One that `new_file` has made, to go on with it.
    pub fn same_file(&self, name: &OsStr, number: u64) -> Result<File, Errno> {
        let flags = OFlags::RDWR | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = openat(&self.0, name, flags, Mode::empty())?;
        let same = fstat(&file)?.st_ino == number;
        same.then(|| file.into()).ok_or(Errno::NOENT)
    }

    /// A new folder. Has its owner and mode when others can see it. EXIST: there is something.
    pub fn make_folder(&self, name: &OsStr, mode: u32, owner: Owner) -> Result<Folder, Errno> {
        self.look(name).map_or_else(
            |e| if e == Errno::NOENT { Ok(()) } else { Err(e) },
            |_| Err(Errno::EXIST),
        )?;
        let hidden = temporary();
        let folder = self.make_hidden(&hidden, mode, owner)?;
        match rename_new(self, &hidden, self, name) {
            Ok(()) => Ok(folder),
            Err(e) => {
                let _ = self.unlink_folder(&hidden);
                Err(e)
            }
        }
    }

    /// A new folder where nobody looks: in one of ours, or with a temporary name.
    pub fn make_hidden(&self, name: &OsStr, mode: u32, owner: Owner) -> Result<Folder, Errno> {
        mkdirat(&self.0, name, Mode::RWXU)?;
        let folder = self.open(name)?;
        let setgid = if owner.setgid { SETGID } else { 0 };
        owner.give(&folder, mode & (0o777 | STICKY) | setgid);
        Ok(folder)
    }

    pub fn unlink(&self, name: &OsStr) -> Result<(), Errno> {
        unlinkat(&self.0, name, AtFlags::empty())
    }

    pub fn unlink_folder(&self, name: &OsStr) -> Result<(), Errno> {
        unlinkat(&self.0, name, AtFlags::REMOVEDIR)
    }

    /// Mount that the name is on, "." this folder. A second mount of the same disk has its own
    /// number too. Kernel before 5.8 does not know it: number of the disk instead.
    fn mount_of(&self, name: &OsStr) -> Result<(u64, Kind), Errno> {
        let flags = AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT;
        let s = statx(&self.0, name, flags, StatxFlags::TYPE | StatxFlags::MNT_ID)?;
        let kind = match FileType::from_raw_mode(s.stx_mode.into()) {
            FileType::Directory => Kind::Folder,
            FileType::RegularFile => Kind::File,
            FileType::Symlink => Kind::Link,
            _ => Kind::Else,
        };
        if s.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
            return Ok((makedev(s.stx_dev_major, s.stx_dev_minor), kind));
        }
        Ok((s.stx_mnt_id, kind))
    }

    pub fn mount(&self) -> Result<u64, Errno> {
        Ok(self.mount_of(OsStr::new("."))?.0)
    }

    /// Removes a name and all below it. Before anything goes, it looks at all: another disk in it
    /// stops it. Links go, never their targets.
    pub fn remove_tree(&self, name: &OsStr) -> Result<(), Refused> {
        let mounted = || Refused::new(StatusCode::CONFLICT, MOUNTED);
        let mount = self.mount().map_err(|e| fault(name, e))?;
        match self.one_mount(name, mount) {
            Ok(true) => {}
            Ok(false) => return Err(mounted()),
            Err((name, e)) => return Err(fault(&name, e)),
        }
        self.remove(name, mount)
            .map_err(|(name, e)| fault(&name, e))
    }

    fn one_mount(&self, name: &OsStr, mount: u64) -> Result<bool, (OsString, Errno)> {
        let named = |e| (name.to_owned(), e);
        let (this, kind) = self.mount_of(name).map_err(named)?;
        if this != mount {
            return Ok(false);
        }
        if kind != Kind::Folder {
            return Ok(true);
        }
        let folder = self.open(name).map_err(named)?;
        for (name, _) in folder.names().map_err(named)? {
            match folder.one_mount(&name, mount) {
                Ok(true) | Err((_, Errno::NOENT)) => {}
                other => return other,
            }
        }
        Ok(true)
    }

    /// What comes into a folder meanwhile stays, and the folder with it.
    fn remove(&self, name: &OsStr, mount: u64) -> Result<(), (OsString, Errno)> {
        let named = |e| (name.to_owned(), e);
        let gone = |done: Result<(), Errno>| match done {
            Err(Errno::NOENT) => Ok(()),
            done => done.map_err(named),
        };
        let is_folder = match self.look(name) {
            Ok(s) => kind(&s) == Kind::Folder,
            Err(e) => return gone(Err(e)),
        };
        if !is_folder {
            return gone(self.unlink(name));
        }
        // a disk that came after the look: XDEV
        let folder = match self.open_on_mount(name, mount) {
            Ok(folder) => folder,
            Err(e) => return gone(Err(e)),
        };
        for (name, _) in folder.names().map_err(named)? {
            folder.remove(&name, mount)?;
        }
        gone(self.unlink_folder(name))
    }
}

impl Owner {
    /// Whatever our umask is. FAT keeps no owner: not worth a line each time.
    pub fn give(self, to: impl AsFd, mode: u32) {
        let (uid, gid) = (Uid::from_raw(self.uid), Gid::from_raw(self.gid));
        let owner = fchown(&to, Some(uid), Some(gid));
        let mode = fchmod(&to, Mode::from_raw_mode(mode)); // second: the first takes bits away
        for e in [owner, mode].into_iter().filter_map(Result::err) {
            if e != Errno::PERM && e != Errno::ACCESS {
                log::line(&format!("owner of a new file: {}", reason(e)));
            }
        }
    }
}

/// Never replaces: EXIST. Also from one root to another.
pub fn rename_new(from: &Folder, old: &OsStr, to: &Folder, new: &OsStr) -> Result<(), Errno> {
    match renameat_with(from, old, to, new, RenameFlags::NOREPLACE) {
        // this disk cannot: look, then rename
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => match to.look(new) {
            Ok(_) => Err(Errno::EXIST),
            Err(_) => renameat(from, old, to, new),
        },
        done => done,
    }
}

pub fn rename_over(from: &Folder, old: &OsStr, to: &Folder, new: &OsStr) -> Result<(), Errno> {
    renameat(from, old, to, new)
}

#[cfg(test)]
mod tests;
