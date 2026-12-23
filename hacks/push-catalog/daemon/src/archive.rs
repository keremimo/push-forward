//! Archives of hacks (.tar.gz): unpack into a new folder, then move that over the old one. Can
//! come from anybody, and root unpacks them. Uses nothing else of this package.

use flate2::read::MultiGzDecoder;
use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, FileTimes, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tar::EntryType;

#[derive(Clone, Copy, Default)]
pub struct Limits {
    pub bytes: u64, // unpacked
    pub entries: usize,
}

#[derive(Debug, PartialEq)]
pub struct Unpacked {
    pub skipped: usize, // entries beside the folder of the hack
    pub bytes: u64,     // in its files
}

/// Between two entries: headers and long names. The tar crate keeps names in memory.
const HEADERS: u64 = 1 << 20;
/// So often it asks if there is space.
const ROOM_BYTES: u64 = 8 << 20;
pub const ROOM_ENTRIES: usize = 256;
/// Folders in folders. Each open one needs a file number.
const DEEP: usize = 40;

/// Counts what comes out of the gzip file.
struct Counted<R> {
    from: R,
    all: Rc<Cell<u64>>,     // left, of everything
    headers: Rc<Cell<u64>>, // left, until the next entry
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(to)?;
        for (left, why) in [
            (&self.all, "it unpacks to too much"),
            (&self.headers, "a header is too big"),
        ] {
            let less = left.get().checked_sub(n as u64);
            left.set(less.ok_or_else(|| io::Error::other(why))?);
        }
        Ok(n)
    }
}

/// Writes the folder `top` of the archive, only below `into`, which is new and empty. Err: why, and
/// a part of it may be there. room: is there still space for more?
pub fn unpack(
    body: impl Read,
    top: &str,
    into: &Path,
    limits: Limits,
    room: &dyn Fn() -> io::Result<()>,
) -> Result<Unpacked, String> {
    let (all, headers) = (
        Rc::new(Cell::new(limits.bytes)),
        Rc::new(Cell::new(HEADERS)),
    );
    let mut archive = tar::Archive::new(Counted {
        from: MultiGzDecoder::new(body),
        all,
        headers: headers.clone(),
    });
    let mut to = Target {
        top,
        into,
        folders: BTreeMap::new(),
        bytes: 0,
        count: 0,
        most: limits,
        room,
    };
    let broken = |e: io::Error| format!("it is broken ({e})");
    let mut skipped = 0;
    let mut entries = archive.entries().map_err(broken)?;
    loop {
        headers.set(HEADERS);
        let Some(entry) = entries.next() else { break };
        let mut entry = entry.map_err(broken)?;
        headers.set(u64::MAX);
        to.one_more()?;
        // text of a whole archive, not a file
        if entry.header().entry_type() != EntryType::XGlobalHeader {
            let name = entry.path_bytes().into_owned();
            let shown = || String::from_utf8_lossy(&name).escape_debug().to_string();
            let taken = to.take(&name, &mut entry);
            skipped += usize::from(!taken.map_err(|why| format!("{}: {why}", shown()))?);
        }
        // more than came out of the gzip file? Files with holes are refused, this is a second guard
        to.bytes(&mut entry, &mut io::sink(), broken)?;
    }
    // to the end of the file: its check runs, and a cut download is seen
    headers.set(u64::MAX);
    io::copy(&mut archive.into_inner(), &mut io::sink()).map_err(broken)?;
    to.finish().map_err(|e| e.to_string())?;
    let bytes = to.bytes;
    Ok(Unpacked { skipped, bytes })
}

struct Target<'a> {
    top: &'a str,
    into: &'a Path,
    folders: BTreeMap<PathBuf, (u32, SystemTime)>, // mode and time go on last
    bytes: u64,                                    // read from all entries
    count: usize,                                  // entries, and folders that none names
    most: Limits,
    room: &'a dyn Fn() -> io::Result<()>,
}

impl Target<'_> {
    fn one_more(&mut self) -> Result<(), String> {
        self.count += 1;
        if self.count > self.most.entries {
            return Err(format!("it has more than {} entries", self.most.entries));
        }
        if self.count.is_multiple_of(ROOM_ENTRIES) {
            (self.room)().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn bytes(
        &mut self,
        from: impl Read,
        to: &mut impl io::Write,
        failed: impl Fn(io::Error) -> String,
    ) -> Result<(), String> {
        let mut from = from.take((self.most.bytes - self.bytes).saturating_add(1));
        loop {
            // to the next round number, so that small files count too
            let part = ROOM_BYTES - self.bytes % ROOM_BYTES;
            let n = io::copy(&mut from.by_ref().take(part), to).map_err(&failed)?;
            self.bytes += n;
            if self.bytes > self.most.bytes {
                return Err("it unpacks to too much".into());
            }
            if n < part {
                return Ok(());
            }
            (self.room)().map_err(|e| e.to_string())?;
        }
    }

    /// Ok(false): beside the folder of the hack, left out.
    fn take(&mut self, name: &[u8], entry: &mut tar::Entry<impl Read>) -> Result<bool, String> {
        let parts = parts(name)?;
        let kind = entry.header().entry_type();
        // old archives: a folder is a file with / at the end
        let folder = kind.is_dir() || kind.is_file() && name.ends_with(b"/");
        let file = kind.is_file() || kind.is_contiguous();
        // few bytes can be a file without end
        if kind.is_gnu_sparse() || pax_sparse(entry) {
            return Err("a file with holes".into());
        }
        if !(folder || file || kind.is_symlink() || kind.is_hard_link()) {
            return Err("not a file, folder or link".into());
        }
        match parts.split_first() {
            None => return Ok(true), // "./"
            Some((first, _)) if *first != self.top => return Ok(false),
            Some((_, [])) if !folder => return Err("not a folder".into()),
            _ => {}
        }
        let at = self.parent(&parts)?.join(parts[parts.len() - 1]);
        let mode = entry.header().mode().unwrap_or(0o644) & 0o777;
        let time = entry.header().mtime().unwrap_or(0);
        let time = UNIX_EPOCH.checked_add(Duration::from_secs(time));
        let time = time.unwrap_or(UNIX_EPOCH);
        let target = entry.link_name_bytes().unwrap_or_default().into_owned();
        let io = |e: io::Error| e.to_string();
        if folder {
            if !real_folder(&at) {
                clear(&at)?;
                new_folder(&at).map_err(io)?;
            }
            self.folders.insert(at, (mode, time));
        } else if kind.is_symlink() {
            stays_inside(&target, parts.len() - 1)?;
            clear(&at)?;
            symlink(OsStr::from_bytes(&target), &at).map_err(io)?;
        } else if kind.is_hard_link() {
            let wrong = "a hard link to something that is no earlier file of the archive";
            let of = self::parts(&target).map_err(|_| wrong)?;
            let old = of
                .iter()
                .fold(self.into.to_path_buf(), |p, part| p.join(part));
            let folders =
                (1..of.len()).map(|n| self.into.join(of[..n].iter().collect::<PathBuf>()));
            let there = fs::symlink_metadata(&old).is_ok_and(|m| m.is_file());
            if of.first() != Some(&OsStr::new(self.top))
                || !folders.into_iter().all(|f| real_folder(&f))
                || !there
            {
                return Err(wrong.into());
            }
            if old != at {
                clear(&at)?;
                fs::hard_link(&old, &at).map_err(io)?;
            }
        } else {
            clear(&at)?;
            let mut open = OpenOptions::new();
            let file = open.write(true).create_new(true).mode(0o600).open(&at);
            let mut file = file.map_err(io)?;
            self.bytes(entry, &mut file, io)?;
            file.set_permissions(Permissions::from_mode(mode))
                .map_err(io)?;
            let _ = file.set_modified(time); // a strange time is no reason to refuse
        }
        Ok(true)
    }

    /// The folder it goes into, made if missing. Never through a link.
    fn parent(&mut self, parts: &[&OsStr]) -> Result<PathBuf, String> {
        let mut at = self.into.to_path_buf();
        for part in &parts[..parts.len() - 1] {
            at.push(part);
            match fs::symlink_metadata(&at) {
                Ok(there) if there.is_dir() => {}
                Ok(there) if there.is_symlink() => {
                    return Err("its path goes through a link".into());
                }
                Ok(_) => return Err("its path goes through a file".into()),
                Err(_) => {
                    self.one_more()?;
                    new_folder(&at).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(at)
    }

    fn finish(&self) -> io::Result<()> {
        // last first: a folder comes before what is in it
        for (at, (mode, time)) in self.folders.iter().rev().filter(|f| real_folder(f.0)) {
            let folder = File::open(at)?;
            let _ = folder.set_times(FileTimes::new().set_modified(*time));
            folder.set_permissions(Permissions::from_mode(*mode))?;
        }
        Ok(())
    }
}

/// The newer kinds of a file with holes: a plain one, a header before it says so.
fn pax_sparse(entry: &mut tar::Entry<impl Read>) -> bool {
    let more = entry.pax_extensions().ok().flatten();
    let mut more = more.into_iter().flatten().flatten();
    more.any(|m| m.key_bytes().starts_with(b"GNU.sparse."))
}

/// a/b/c, without "." and empty ones.
fn parts(name: &[u8]) -> Result<Vec<&OsStr>, String> {
    if name.starts_with(b"/") {
        return Err("starts with /".into());
    }
    let parts = name.split(|b| *b == b'/');
    let parts: Vec<_> = parts.filter(|p| !matches!(*p, b"" | b".")).collect();
    if parts.contains(&&b".."[..]) {
        return Err("has a ..".into());
    }
    if parts.len() > DEEP {
        return Err(format!("more than {DEEP} folders deep"));
    }
    Ok(parts.into_iter().map(OsStr::from_bytes).collect())
}

/// deep: folders above the link, that of the hack is one. ".." only at the start: after a name it
/// starts from where that leads, and that can be a link too.
fn stays_inside(target: &[u8], deep: usize) -> Result<(), String> {
    let mut parts = target
        .split(|b| *b == b'/')
        .filter(|p| !matches!(*p, b"" | b"."))
        .peekable();
    let mut up = 0;
    while parts.next_if(|p| *p == b"..").is_some() {
        up += 1;
    }
    if target.is_empty() || target.starts_with(b"/") || up >= deep || parts.any(|p| p == b"..") {
        return Err("a link to outside".into());
    }
    Ok(())
}

fn real_folder(at: &Path) -> bool {
    fs::symlink_metadata(at).is_ok_and(|m| m.is_dir())
}

fn new_folder(at: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(at)?;
    fs::set_permissions(at, Permissions::from_mode(0o755)) // not cut by the umask
}

/// A name that comes twice: the last one counts.
fn clear(at: &Path) -> Result<(), String> {
    match fs::symlink_metadata(at) {
        Err(_) => Ok(()),
        Ok(there) if there.is_dir() => fs::remove_dir(at)
            .map_err(|_| "comes twice, first as a folder with something in it".into()),
        Ok(_) => fs::remove_file(at).map_err(|e| e.to_string()),
    }
}

// --- over the old version ---

#[derive(Debug, PartialEq)]
pub struct NotPlaced {
    pub why: String,
    pub changed: bool, // something is new already
}

/// Moves the finished tree over the old one, file by file, all on disk at the end. hack.json waits
/// for `finish`: until then the hack says that it is the old version. No folder there yet: all in
/// one step, hack.json too. What is only in the old one stays. A link there is replaced, never
/// followed: folders are open while we work in them, so nobody can swap one. step: called between
/// two changes.
pub fn place(from: &Path, to: &Path, step: &dyn Fn()) -> Result<(), NotPlaced> {
    let mut changed = false;
    place_in(from, to, &mut changed, step).map_err(|why| NotPlaced { why, changed })
}

fn place_in(from: &Path, to: &Path, changed: &mut bool, step: &dyn Fn()) -> Result<(), String> {
    let show = |e: io::Error| format!("{}: {e}", to.display());
    let (dir, name) = above(to).map_err(show)?;
    if let Some(at) = in_the_way(from, &dir, name).map_err(show)? {
        let at = at.to_string_lossy().escape_debug().to_string();
        return Err(format!(
            "{at} is a folder, and a file in the new version. Nothing was changed"
        ));
    }
    if real_folder(from)
        && kind(&dir, name).map_err(|e| show(e.into()))? == Some(FileType::Directory)
    {
        let sub = folder(&dir, name).map_err(|e| show(e.into()))?;
        return merge_into(from, sub, Some(JSON), changed, step).map_err(show);
    }
    merge(from, &dir, name, changed, step)
        .and_then(|()| sync(&dir, step))
        .map_err(show)
}

/// The last step: hack.json. Nothing to do if there was no folder before.
pub fn finish(from: &Path, to: &Path, step: &dyn Fn()) -> io::Result<()> {
    let from = from.join(JSON);
    if !from.exists() {
        return Ok(());
    }
    let (dir, name) = above(to)?;
    let sub = folder(&dir, name)?;
    merge(&from, &sub, OsStr::new(JSON), &mut false, step)?;
    sync(&sub, step)
}

const JSON: &str = "hack.json";

fn above(at: &Path) -> io::Result<(OwnedFd, &OsStr)> {
    let (Some(dir), Some(name)) = (at.parent(), at.file_name()) else {
        return Err(io::Error::other("not a folder"));
    };
    Ok((rustix::fs::open(dir, FOLDER, Mode::empty())?, name))
}

fn sync(dir: &OwnedFd, step: &dyn Fn()) -> io::Result<()> {
    step();
    Ok(rustix::fs::fsync(dir)?)
}

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

fn folder(dir: &OwnedFd, name: &OsStr) -> Result<OwnedFd, Errno> {
    rustix::fs::openat(dir, name, FOLDER | OFlags::NOFOLLOW, Mode::empty())
}

/// None: nothing is there.
fn kind(dir: &OwnedFd, name: &OsStr) -> Result<Option<FileType>, Errno> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(FileType::from_raw_mode(stat.st_mode))),
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A folder where the new version has a file. Can hold anything of the user, so it is not deleted.
fn in_the_way(from: &Path, dir: &OwnedFd, name: &OsStr) -> io::Result<Option<PathBuf>> {
    if kind(dir, name)? != Some(FileType::Directory) {
        return Ok(None);
    }
    if !real_folder(from) {
        return Ok(Some(name.into()));
    }
    let sub = folder(dir, name)?;
    for inner in names(from)? {
        if let Some(at) = in_the_way(&from.join(&inner), &sub, &inner)? {
            return Ok(Some(Path::new(name).join(at)));
        }
    }
    Ok(None)
}

fn merge(
    from: &Path,
    dir: &OwnedFd,
    name: &OsStr,
    changed: &mut bool,
    step: &dyn Fn(),
) -> io::Result<()> {
    let there = kind(dir, name)?;
    if real_folder(from) {
        if there == Some(FileType::Directory) {
            return merge_into(from, folder(dir, name)?, None, changed, step);
        }
        if there.is_some() {
            *changed = true;
            rustix::fs::unlinkat(dir, name, AtFlags::empty())?; // a folder cannot replace a file
        }
    }
    rustix::fs::renameat(CWD, from, dir, name)?;
    *changed = true;
    step();
    Ok(())
}

/// All but one.
fn merge_into(
    from: &Path,
    to: OwnedFd,
    but: Option<&str>,
    changed: &mut bool,
    step: &dyn Fn(),
) -> io::Result<()> {
    for inner in names(from)? {
        if but.is_none_or(|but| inner != but) {
            merge(&from.join(&inner), &to, &inner, changed, step)?;
        }
    }
    let new = fs::metadata(from)?;
    rustix::fs::fchmod(&to, Mode::from_raw_mode(new.permissions().mode() as _))?;
    *changed = true;
    sync(&to, step)
}

fn names(dir: &Path) -> io::Result<Vec<OsString>> {
    let all = fs::read_dir(dir)?.map(|e| e.map(|e| e.file_name()));
    let mut all = all.collect::<io::Result<Vec<_>>>()?;
    all.sort();
    Ok(all)
}

/// Gives a file, or a folder with all in it, to a user. Follows no link.
pub fn give(at: &Path, user: u32, group: u32) -> io::Result<()> {
    let (dir, name) = above(at)?;
    give_in(&dir, name, user, group, 0)
}

fn give_in(dir: &OwnedFd, name: &OsStr, user: u32, group: u32, deep: usize) -> io::Result<()> {
    use rustix::fs::{Gid, Uid};
    let (uid, gid) = (Some(Uid::from_raw(user)), Some(Gid::from_raw(group)));
    rustix::fs::chownat(dir, name, uid, gid, AtFlags::SYMLINK_NOFOLLOW)?;
    if kind(dir, name)? != Some(FileType::Directory) {
        return Ok(());
    }
    if deep > 2 * DEEP {
        return Err(io::Error::other("too many folders in folders"));
    }
    let sub = folder(dir, name)?;
    let mut inner = Vec::new();
    for entry in Dir::read_from(sub.as_fd())? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes()).to_owned();
        if name != "." && name != ".." {
            inner.push(name);
        }
    }
    for name in inner {
        match give_in(&sub, &name, user, group, deep + 1) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {} // the hack runs and may delete it
            done => done?,
        }
    }
    Ok(())
}

#[cfg(test)]
pub mod tests;
