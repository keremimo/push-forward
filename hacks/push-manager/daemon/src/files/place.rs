//! the only way to a file of the user. a path is checked as text, then its links are followed, and
//! where it ends is opened without any link. from there on only opened folders and single names: who
//! changes a link meanwhile leads us nowhere.

use super::drives::{self, Names, Opened};
use crate::link::Hello;
use crate::log;
use crate::web::Refused;
use axum::http::StatusCode;
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Gid, Mode, OFlags, RenameFlags, Stat, StatxFlags, Uid, fchmod,
    fchown, fcntl_setfl, fstat, fstatfs, makedev, mkdirat, openat, renameat, renameat_with, stat,
    statat, statx, unlinkat,
};
use rustix::io::Errno;
use rustix::rand::{GetRandomFlags, getrandom};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::vec::IntoIter;

pub const LINK_OUT: &str = "This link leads out of the folders that Push Manager may use.";
pub const NOT_PLAIN: &str = "This is not a plain file.";
const MOUNTED: &str = "Another disk is mounted in this folder. Nothing was deleted.";
const CHANGED: &str = "Somebody changed this folder just now. Try again.";
const TOO_DEEP: &str =
    "There are more than 200 folders inside each other here. Nothing was changed.";
/// Levels of folders that we copy, delete or pack, the first one too.
const DEEP: usize = 200;
/// Disks that give a file another number when they like. Its number says nothing there.
const NO_NUMBERS: [u64; 2] = [0x4d44, 0x2011_bab0]; // FAT, exFAT
const NO_DRIVE: &str = "This drive is not plugged in.";
/// Temporary names in folders of the user, and in files-tmp.
const TEMPORARY: &str = ".push-upload-";
const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Seconds, nanoseconds.
pub type Moment = (i64, u32);

/// Links in one path. As in the kernel.
const LINKS: usize = 40;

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
pub struct Folder(Opened);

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
    pub uid: u32,
    pub gid: u32,
    pub setgid: bool, // new folders get it too, as from the kernel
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

/// Two names that are one on FAT and exFAT.
pub fn twice(name: &OsStr) -> String {
    format!(
        "{}: this disk does not tell small and capital letters apart, and the name is there twice",
        shown(name)
    )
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

/// One of ours. Exactly: a user's file can begin the same.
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

    /// The drive in this path, as far as the text says it. A link can lead to another one.
    pub fn drives(&self, path: &OsStr) -> Names {
        let path = clean(path);
        let mut names = Names::default();
        if let Ok(rest) = path.strip_prefix(&self.media) {
            names.add(rest.iter().next().unwrap_or_default().into());
        }
        names
    }

    /// Without its links.
    fn real_media(&self) -> PathBuf {
        fs::canonicalize(&self.media).unwrap_or_else(|_| self.media.clone())
    }

    /// Goes the way of a path, link by link, and asks `enter` before it touches a drive. Err: where
    /// it had to stop. Nothing else is said: who needs the path looks at it again after this. If
    /// somebody changes a link between the two, that one look has no place on its drive.
    fn way(
        path: &Path,
        last: bool,
        media: &Path,
        mut enter: impl FnMut(&OsStr) -> bool,
    ) -> Result<(), PathBuf> {
        let mut at = PathBuf::from("/");
        let names = |path: &Path| {
            let all = path.components().rev().filter_map(|part| match part {
                Component::Normal(name) => Some(Some(name.to_owned())),
                Component::ParentDir => Some(None),
                _ => None,
            });
            all.collect::<Vec<_>>()
        };
        let mut todo = names(path);
        let mut links = 0;
        while let Some(part) = todo.pop() {
            let Some(name) = part else {
                at.pop();
                continue;
            };
            at.push(&name);
            if at.parent() == Some(media) && !enter(&name) {
                return Err(at);
            }
            if todo.is_empty() && !last {
                return Ok(());
            }
            match fs::read_link(&at) {
                Ok(to) if links < LINKS => {
                    links += 1;
                    at.pop();
                    if to.is_absolute() {
                        at = "/".into();
                    }
                    todo.extend(names(&to));
                }
                Err(e) if e.raw_os_error() == Some(Errno::INVAL.raw_os_error()) => {} // no link
                _ => return Ok(()), // the path ends here, and the next look says why
            }
        }
        if at == media && !enter(OsStr::new("")) {
            return Err(at);
        }
        Ok(())
    }

    /// A root without its links. Err(None): it is not there. Err(a path): it lies there on a drive, or
    /// below, and this work has no place on that. Then nothing that we look for lies in it.
    fn top(root: &Path, media: &Path) -> Result<PathBuf, Option<PathBuf>> {
        let may = |name: &OsStr| name.is_empty() || drives::may_enter(name);
        Roots::way(root, true, media, may).map_err(Some)?;
        fs::canonicalize(root).map_err(|_| None)
    }

    /// Follows links and opens where it ends. `last`: also a link at the last name.
    fn find(&self, path: &Path, last: bool, advanced: bool) -> Result<Place, Refused> {
        let shown = path.file_name().unwrap_or(path.as_os_str());
        let mut refused = None;
        let media = self.real_media();
        let way = Roots::way(path, last, &media, |name| match drives::enter(name) {
            Ok(()) => true,
            Err(e) => {
                refused = Some(e);
                false
            }
        });
        if way.is_err() {
            return Err(refused.unwrap_or_else(changed));
        }
        let (there, mut rest) = real(path, last).map_err(|e| match e {
            Errno::STALE => changed(),
            e => fault(shown, e),
        })?;
        let full = rest.iter().fold(there.clone(), |p, name| p.join(name));
        let mut refused = link_out();
        for root in self.allowed.iter().chain(advanced.then_some(&self.files)) {
            let top = match Roots::top(root, &media) {
                Ok(top) => top,
                Err(Some(_)) => continue,
                // not there: then the path is not either, and no link leads out
                Err(None) => {
                    if real(root, true).is_ok_and(|(there, rest)| {
                        full.starts_with(rest.iter().fold(there, |p, name| p.join(name)))
                    }) {
                        refused = fault(shown, Errno::NOENT);
                    }
                    continue;
                }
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
        let media = self.real_media();
        self.beside_drives(real)
            || self
                .allowed
                .iter()
                .any(|root| match Roots::top(root, &media) {
                    Ok(root) | Err(Some(root)) => root.starts_with(real),
                    Err(None) => false,
                })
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

/// The deepest part that is there, without links, and the names after it. STALE: it changed
/// meanwhile.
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
    let there = fs::canonicalize(at).map_err(|e| match errno(e) {
        Errno::INVAL => Errno::STALE, // glibc: a link that is none any more. musl looks only once
        e => e,
    })?;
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
        .map(Folder::from)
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
        let mut place = self.to_name()?;
        place.protected = self.roots.protects(&place.real);
        Ok(place)
    }

    /// The same for something new. Refused if its drive is not there: it would lie in memory.
    pub fn to_make(&self) -> Result<Place, Refused> {
        let mut place = self.to_name()?;
        place.protected = true; // nobody has looked: `may_go` is not for this one
        self.on_a_drive(place, false)
    }

    /// The name itself, but a root that is a link is its target.
    fn to_name(&self) -> Result<Place, Refused> {
        let root = self.roots.allowed.contains(&self.path);
        self.roots.find(&self.path, root, false)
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

    /// Opens the folder of the name. Those that are missing are made, all or none. `hidden`: ours, on
    /// the same disk, new ones lie there until they are finished.
    pub fn make_folders(&self, hidden: &Folder) -> Result<Made, Refused> {
        let mut made = Made {
            walk: Walk::new(self.folder.again().map_err(|e| fault(&self.name, e))?),
            new: Vec::new(),
        };
        for name in &self.missing {
            match made.next(name, hidden) {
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
    walk: Walk,
    new: Vec<Option<OsString>>, // one for each level. None: it was there
}

impl Made {
    pub fn folder(&self) -> &Folder {
        self.walk.folder()
    }

    fn next(&mut self, name: &OsStr, hidden: &Folder) -> Result<(), Errno> {
        let at = self.walk.folder();
        let (next, new) = match at.open(name) {
            Err(Errno::NOENT) => match at.make_folder(name, 0o755, at.owner()?, hidden) {
                Ok(folder) => (folder, Some(name.to_owned())),
                Err(Errno::EXIST) => (at.open(name)?, None), // somebody was faster
                Err(e) => return Err(e),
            },
            there => (there?, None),
        };
        self.new.push(new);
        self.walk.enter(next)
    }

    /// The file did not come. Only empty ones go: another one can have used them already.
    pub fn take_back(&mut self) {
        while let Some(Some(name)) = self.new.pop() {
            if self.walk.leave().is_err() || self.walk.folder().unlink_folder(&name).is_err() {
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
        Folder(folder.into())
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
        rustix::io::fcntl_dupfd_cloexec(file, 0).map(Folder::from)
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
            folder => folder.map(Folder::from),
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

    /// The same, opened anew. The kernel tells a write error once to each opening, and `again` is no
    /// new one: then only the first who asks would hear of it.
    pub fn anew(&self) -> Result<Folder, Errno> {
        self.open(OsStr::new("."))
    }

    pub fn has_numbers(&self) -> bool {
        fstatfs(&self.0).is_ok_and(|s| !NO_NUMBERS.contains(&(s.f_type as u64)))
    }

    /// Only what is in it. "." is the folder: a root has that name.
    /// When it was made, and its number. None: this disk does not know.
    pub fn born(&self, name: &OsStr) -> Result<Option<(Moment, u64)>, Errno> {
        one_name(name)?;
        let wanted = StatxFlags::BTIME | StatxFlags::INO;
        let s = statx(&self.0, name, AtFlags::SYMLINK_NOFOLLOW, wanted)?;
        let knows = s.stx_mask & StatxFlags::BTIME.bits() != 0;
        Ok(knows.then_some(((s.stx_btime.tv_sec, s.stx_btime.tv_nsec), s.stx_ino)))
    }

    pub fn look(&self, name: &OsStr) -> Result<Stat, Errno> {
        if name != "." {
            one_name(name)?;
        }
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
        self.each(|name, kind| all.push((name.to_owned(), kind)))?;
        all.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(all)
    }

    /// Each name and its kind, as the disk has them in order.
    pub fn each(&self, mut f: impl FnMut(&OsStr, Kind)) -> Result<(), Errno> {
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
            f(name, kind);
        }
        Ok(())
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
        let file = self.open_file(name).map_err(own)?;
        if kind(&fstat(&file).map_err(own)?) != Kind::File {
            return Err(not_plain());
        }
        fcntl_setfl(&file, OFlags::empty()).map_err(own)?; // who gets it may wait
        Ok(file.into())
    }

    /// Not through a link. LOOP: it is one.
    fn open_file(&self, name: &OsStr) -> Result<OwnedFd, Errno> {
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        openat(&self.0, name, flags, Mode::empty())
    }

    /// A new file, only ours until it has its owner.
    pub fn new_file(&self, name: &OsStr) -> Result<File, Errno> {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        openat(&self.0, name, flags, Mode::RUSR | Mode::WUSR).map(File::from)
    }

    /// One that `new_file` has made, to go on with it.
    pub fn same_file(&self, name: &OsStr, number: u64, size: u64) -> Result<File, Errno> {
        let flags = OFlags::RDWR | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = openat(&self.0, name, flags, Mode::empty())?;
        let s = fstat(&file)?;
        let same = s.st_ino == number || !self.has_numbers();
        (same && s.st_size as u64 == size)
            .then(|| file.into())
            .ok_or(Errno::NOENT)
    }

    /// One of ours, to sync it.
    pub fn open_new(&self, name: &OsStr) -> Result<File, Errno> {
        self.open_file(name).map(File::from)
    }

    /// A file or folder below this one that we have made, to sync it. Through no link, and NOENT: another
    /// one has its name now.
    pub fn open_made(&self, path: &Path, disk: u64, number: u64) -> Result<OwnedFd, Errno> {
        let mut at = self.again()?;
        for folder in path.parent().into_iter().flatten() {
            at = at.open(folder)?;
        }
        let made = at.open_file(path.file_name().ok_or(Errno::NOENT)?)?;
        let s = fstat(&made)?;
        let same = (s.st_dev, s.st_ino) == (disk, number);
        same.then_some(made).ok_or(Errno::NOENT)
    }

    /// A new folder. Has its owner and mode when others can see it: until then it lies in `hidden`.
    /// EXIST: there is something.
    pub fn make_folder(
        &self,
        name: &OsStr,
        mode: u32,
        owner: Owner,
        hidden: &Folder,
    ) -> Result<Folder, Errno> {
        free(self.look(name))?;
        let new = temporary();
        let folder = hidden.make_hidden(&new, mode, owner)?;
        match rename_new(hidden, &new, self, name) {
            Ok(()) => Ok(folder),
            Err(e) => {
                let _ = hidden.unlink_folder(&new);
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
    /// stops it, and too many levels. Links go, never their targets.
    pub fn remove_tree(&self, name: &OsStr) -> Result<(), Refused> {
        let own = |e| missed(name, e);
        let mount = self.mount().map_err(own)?;
        self.one_mount(name, mount)?;
        self.remove(name, mount)
            .map_err(|(name, e)| missed(&name, e))
    }

    fn one_mount(&self, name: &OsStr, mount: u64) -> Result<(), Refused> {
        let mounted = || Refused::new(StatusCode::CONFLICT, MOUNTED);
        let own = |e| missed(name, e);
        let (this, kind) = self.mount_of(name).map_err(own)?;
        if this != mount {
            return Err(mounted());
        }
        if kind != Kind::Folder {
            return Ok(());
        }
        walk(self.open(name).map_err(own)?, Wanted::All, |seen| {
            let (name, this) = match seen {
                Seen::Entry(folder, name, _) => (name, folder.mount_of(name).map(|m| m.0)),
                Seen::Into(name, folder) => (name, folder.mount()),
                Seen::Out => return Ok(()),
            };
            match this {
                Ok(this) if this != mount => Err(mounted()),
                Ok(_) | Err(Errno::NOENT) => Ok(()),
                Err(e) => Err(missed(name, e)),
            }
        })
    }

    /// What comes into a folder meanwhile stays, and the folder with it.
    fn remove(&self, name: &OsStr, mount: u64) -> Result<(), (OsString, Errno)> {
        let gone = |name: &OsStr, done: Result<(), Errno>| match done {
            Err(Errno::NOENT) => Ok(()),
            done => done.map_err(|e| (name.to_owned(), e)),
        };
        let mut at = Walk::new(self.again().map_err(|e| (name.to_owned(), e))?);
        let mut open: Vec<(OsString, IntoIter<(OsString, Kind)>)> = Vec::new();
        let mut next = Some(name.to_owned());
        loop {
            if let Some(name) = next.take() {
                let is_folder = at.folder().look(&name).map(|s| kind(&s) == Kind::Folder);
                match is_folder {
                    Ok(true) => {
                        // a disk that came after the look: XDEV
                        let into = at.folder().open_on_mount(&name, mount).and_then(|folder| {
                            let names = folder.names()?;
                            at.enter(folder)?;
                            open.push((name.clone(), names.into_iter()));
                            Ok(())
                        });
                        gone(&name, into)?;
                    }
                    Ok(false) => gone(&name, at.folder().unlink(&name))?,
                    Err(e) => gone(&name, Err(e))?,
                }
            }
            let Some((_, names)) = open.last_mut() else {
                return Ok(());
            };
            next = names.next().map(|n| n.0);
            if next.is_none()
                && let Some((name, _)) = open.pop()
            {
                at.leave().map_err(|e| (name.clone(), e))?;
                gone(&name, at.folder().unlink_folder(&name))?;
            }
        }
    }
}

/// Goes into folders and out again. One of them is open, however deep it is.
pub struct Walk {
    at: Folder,
    above: Vec<(u64, u64)>, // disk and number, to know them again
}

impl Walk {
    pub fn new(top: Folder) -> Walk {
        Walk {
            at: top,
            above: Vec::new(),
        }
    }

    pub fn folder(&self) -> &Folder {
        &self.at
    }

    pub fn is_top(&self) -> bool {
        self.above.is_empty()
    }

    /// `next`: opened in this one.
    pub fn enter(&mut self, next: Folder) -> Result<(), Errno> {
        let s = self.at.stat()?;
        self.above.push((s.st_dev, s.st_ino));
        self.at = next;
        Ok(())
    }

    /// LOOP: somebody has moved the folder away.
    pub fn leave(&mut self) -> Result<(), Errno> {
        let above = self.at.open(OsStr::new(".."))?;
        let s = above.stat()?;
        if self.above.pop() != Some((s.st_dev, s.st_ino)) {
            return Err(Errno::LOOP);
        }
        self.at = above;
        Ok(())
    }
}

pub enum Seen<'a> {
    /// Anything but a folder, and the folder that it is in.
    Entry(&'a Folder, &'a OsStr, Kind),
    Into(&'a OsStr, &'a Folder),
    Out,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Wanted {
    /// To delete it: what is gone meanwhile is good.
    All,
    /// To read it: without our temporary files.
    Users,
}

/// Shows all below a folder. More than `DEEP` levels are refused: so it comes before any change.
pub fn walk(
    top: Folder,
    wanted: Wanted,
    mut each: impl FnMut(Seen) -> Result<(), Refused>,
) -> Result<(), Refused> {
    let names = top.names().map_err(|e| missed(OsStr::new("folder"), e))?;
    let mut lists = vec![names.into_iter()];
    let mut at = Walk::new(top);
    while let Some(list) = lists.last_mut() {
        let Some((name, kind)) = list.next() else {
            lists.pop();
            if !lists.is_empty() {
                at.leave().map_err(|e| missed(OsStr::new("folder"), e))?;
                each(Seen::Out)?;
            }
            continue;
        };
        if wanted == Wanted::Users && is_temporary(&name) {
            continue;
        }
        if kind != Kind::Folder {
            each(Seen::Entry(at.folder(), &name, kind))?;
            continue;
        }
        if lists.len() == DEEP {
            return Err(Refused::new(StatusCode::CONFLICT, TOO_DEEP));
        }
        let next = at.folder().open(&name).and_then(|f| Ok((f.names()?, f)));
        let (names, next) = match next {
            Err(Errno::NOENT) if wanted == Wanted::All => continue,
            next => next.map_err(|e| missed(&name, e))?,
        };
        each(Seen::Into(&name, &next))?;
        at.enter(next).map_err(|e| missed(&name, e))?;
        lists.push(names.into_iter());
    }
    Ok(())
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

/// No path, and no way to another folder.
fn one_name(name: &OsStr) -> Result<(), Errno> {
    match name.as_encoded_bytes() {
        b"" | b"." | b".." => Err(Errno::INVAL),
        name if name.contains(&b'/') => Err(Errno::INVAL),
        _ => Ok(()),
    }
}

/// Never replaces: EXIST. Also from one root to another.
pub fn rename_new(from: &Folder, old: &OsStr, to: &Folder, new: &OsStr) -> Result<(), Errno> {
    one_name(old).and(one_name(new))?;
    match renameat_with(from, old, to, new, RenameFlags::NOREPLACE) {
        // this disk cannot
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => look_and_rename(from, old, to, new),
        done => done,
    }
}

fn look_and_rename(from: &Folder, old: &OsStr, to: &Folder, new: &OsStr) -> Result<(), Errno> {
    free(to.look(new))?;
    renameat(from, old, to, new)
}

/// Only "not there" is free. Any other error: we do not know.
fn free(found: Result<Stat, Errno>) -> Result<(), Errno> {
    match found {
        Ok(_) => Err(Errno::EXIST),
        Err(Errno::NOENT) => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn rename_over(from: &Folder, old: &OsStr, to: &Folder, new: &OsStr) -> Result<(), Errno> {
    one_name(old).and(one_name(new))?;
    renameat(from, old, to, new)
}

#[cfg(test)]
mod tests;
