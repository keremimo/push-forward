//! /api/delete, /api/copy, /api/rename

use super::drives::{Names, Opened, find_on, missed as missed_drive, passed, work_on};
use super::place::{
    Folder, Kind, Owner, Place, Roots, Seen, Walk, Wanted, failed, fault, kind, missed, rename_new,
    shown, twice, walk,
};
use super::shelf::Shelf;
use super::steps::{Made, New};
use super::{Files, Query, done, next, wrong};
use crate::web::Refused;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use rustix::fs::fstat;
use rustix::io::Errno;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::vec::IntoIter;

/// Two paths as JSON.
const BODY: usize = 64 << 10;
/// Of a copy, in one turn. Others can write between two.
const BYTES: u64 = 16 << 20;
const ENTRIES: usize = 256;
/// Of a copy, read before its turn.
const READ: u64 = 2 << 20;
/// Up to here a file is read before the turn too: cheaper than to keep it open.
const SMALL: u64 = 64 << 10;

pub async fn delete(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    files.may_write()?;
    let query = Query::new(request.uri().query());
    let path = query.want_path()?;
    let tree = query.get("recursive") == b"true";
    let answer = done("deleted", path.as_bytes());
    let all = files.clone();
    let mut names = files.roots.drives(&path);
    let from = path.clone();
    let (place, disk) = find_on(&files.drives, &mut names, move || {
        let place = all.roots.ask(&from, false)?.to_write()?;
        let disk = disk(&place)?;
        Ok((place, disk))
    })
    .await?;
    let all = files.clone();
    let gone = move || {
        place.may_go("delete")?;
        let gone = match remove(&place, &path, tree) {
            Err(e) if tree && e.status == StatusCode::NOT_FOUND => Ok(()), // gone is gone
            gone => gone,
        };
        let safe = all.steps.land(&place.folder); // also after an error: a part can be gone
        gone.and(safe)
    };
    files.change(disk, &names, gone).await.map(|()| answer)
}

fn disk(place: &Place) -> Result<u64, Refused> {
    let found = place.folder.stat().map_err(|e| fault(&place.name, e))?;
    Ok(found.st_dev)
}

fn remove(place: &Place, path: &OsStr, tree: bool) -> Result<(), Refused> {
    place.want_folder()?;
    let (folder, name) = (&place.folder, &place.name);
    if tree {
        return folder.remove_tree(name);
    }
    let own = |e| fault(name, e);
    if kind(&folder.look(name).map_err(own)?) != Kind::Folder {
        return folder.unlink(name).map_err(own);
    }
    let inside = folder.open(name).map_err(|e| missed(name, e))?;
    if !inside.names().map_err(own)?.is_empty() {
        let path = path.to_string_lossy();
        return Err(failed(format!("directory not empty: {path}")));
    }
    folder.unlink_folder(name).map_err(own)
}

pub async fn rename(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    files.may_write()?;
    let [old, new] = two_paths(request, ["old", "new"]).await?;
    let answer = done("renamed", new.as_bytes());
    let all = files.clone();
    let mut names = files.roots.drives(OsStr::new(&old));
    names = names.and(&files.roots.drives(OsStr::new(&new)));
    let (from, to, in_use, disks) = find_on(&files.drives, &mut names, move || {
        let asked = all.roots.ask(OsStr::new(&new), false);
        let from = all.roots.ask(OsStr::new(&old), false)?.to_write()?;
        let asked = asked?;
        let to = asked.to_move()?;
        let in_use = format!("name already in use: {}", shown(asked.name()));
        let disks = (disk(&from)?, disk(&to)?);
        Ok((from, to, in_use, disks))
    })
    .await?;
    // from one disk to another the kernel refuses at once and changes nothing. To wait for both
    // would let a drive that hangs stop the other disk too
    let all = files.clone();
    let moves = move || {
        let in_use = || failed(in_use.clone());
        from.may_go("rename")?;
        if to.look().is_ok() {
            return Err(in_use());
        }
        from.want_folder()?;
        to.want_folder()?;
        let moved = rename_new(&from.folder, &from.name, &to.folder, &to.name);
        moved.map_err(|e| match e {
            Errno::EXIST => in_use(),
            e => fault(&from.name, e),
        })?;
        all.steps.land(&to.folder)
    };
    let done = match disks {
        (from, to) if from == to => files.change(to, &names, moves).await,
        _ => work_on(&files.drives, &names, moves).await,
    };
    done.map(|()| answer)
}

/// `{"src": "/a", "dst": "/b"}`
async fn two_paths(request: Request, keys: [&str; 2]) -> Result<[String; 2], Refused> {
    let bad = || wrong("invalid request body");
    let mut body = request.into_body();
    let mut text = Vec::new();
    while let Some(piece) = next(&mut body).await {
        text.extend(piece.map_err(|_| bad())?);
        if text.len() > BODY {
            return Err(bad());
        }
    }
    let all: serde_json::Value = serde_json::from_slice(&text).map_err(|_| bad())?;
    if !all.is_object() && !all.is_null() {
        return Err(bad());
    }
    let get = |key| match &all[key] {
        serde_json::Value::String(path) => Ok(path.clone()),
        serde_json::Value::Null => Ok(String::new()),
        _ => Err(bad()),
    };
    let paths = [get(keys[0])?, get(keys[1])?];
    if paths.iter().any(String::is_empty) {
        return Err(wrong(format!("{} and {} required", keys[0], keys[1])));
    }
    Ok(paths)
}

pub async fn copy(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    files.may_write()?;
    let [src, dst] = two_paths(request, ["src", "dst"]).await?;
    let answer = done("copied", dst.as_bytes());
    // on its own: it goes on when the client has gone
    let copied = tokio::spawn(async move {
        let all = files.clone();
        let mut names = files.roots.drives(OsStr::new(&src));
        names = names.and(&files.roots.drives(OsStr::new(&dst)));
        let new = move || Copy::new(all.clone(), &src, &dst);
        let mut copy = find_on(&files.drives, &mut names, new).await?;
        loop {
            // without the turn: where we read from can be another disk, and hang
            let read;
            let names = copy.reads();
            (copy, read) = work_on(&files.drives, &names, move || {
                let read = copy.read();
                Ok((copy, read))
            })
            .await?;
            // no thread is held while it waits for its turn, and no place on the drive that it reads
            let (disk, names) = (copy.shelf.disk(), copy.shelf.drives().clone());
            match files.change(disk, &names, move || copy.step(read)).await? {
                Some(more) => copy = more,
                None => return Ok(()),
            }
        }
    });
    copied
        .await
        .unwrap_or_else(|e| Err(failed(format!("the copy broke off: {e}"))))?;
    Ok(answer)
}

/// What to do, in order.
enum Item {
    /// Make a folder with this mode, go into it.
    Enter(OsString, u32),
    File(OsString),
    /// A link: the file that it means.
    Link(OsString),
    Leave,
}

/// Read already, and written in the next turn.
enum Ready {
    Enter(OsString, u32),
    File(Source),
    Leave,
}

/// A file that is copied.
struct Source {
    name: OsString,
    /// None: all is in `data`. So a small one is not open while it waits.
    from: Option<Opened>,
    /// On the disk that we write to: the kernel copies it.
    same_disk: bool,
    /// On the way to it.
    drives: Names,
    data: Vec<u8>,
    /// What comes after `data`. What a recording adds from now on is not in it.
    left: u64,
}

/// Grows on the shelf, and gets its name when all is there.
struct Copy {
    files: Arc<Files>,
    to: Place,
    /// Of the deepest folder that was there.
    owner: Owner,
    exists: String,
    items: IntoIter<Item>,
    /// All items are read.
    ended: bool,
    ready: VecDeque<Ready>,
    /// Where it reads, and where it writes.
    from: Walk,
    made: Walk,
    /// The real path of `from`, to follow links.
    real: PathBuf,
    now: Option<(Source, Opened)>,
    /// On the way to what it reads.
    drives: Names,
    /// A link that leads to one more drive: it is read when there is a place on that too.
    waits: Option<(Item, Names)>,
    shelf: Shelf,
    hidden: OsString,
    /// The folders on the way to `made`: path from the shelf, and number.
    open: Vec<(PathBuf, u64)>,
    /// Whole, and not synced yet. Only on the disk of /data.
    new: Made,
}

/// An error in the middle of a folder says where.
fn at(name: &OsStr, e: Refused) -> Refused {
    let text = match e.status {
        StatusCode::NOT_FOUND => {
            return failed(format!("{}: No such file or directory", shown(name)));
        }
        StatusCode::FORBIDDEN | StatusCode::CONFLICT => format!("{}: {}", shown(name), e.text),
        _ => return e, // has a name already
    };
    Refused { text, ..e }
}

fn follow(roots: &Roots, folder: &Path, name: &OsStr) -> Result<File, Refused> {
    roots.follow(&folder.join(name)).map_err(|e| at(name, e))
}

fn size(file: &File) -> u64 {
    file.metadata().map_or(0, |m| m.len())
}

fn shorter(name: &OsStr) -> Refused {
    let text = format!(
        "{}: This file got shorter meanwhile. Try again.",
        shown(name)
    );
    Refused::new(StatusCode::CONFLICT, text)
}

impl Source {
    fn new(name: OsString, from: File, disk: u64) -> Result<Source, Refused> {
        let found = fstat(&from).map_err(|e| fault(&name, e))?;
        Ok(Source {
            left: found.st_size as u64,
            same_disk: found.st_dev == disk,
            from: Some(from.into()),
            drives: Names::default(),
            data: Vec::new(),
            name,
        })
    }

    /// Up to `most` bytes into `data`.
    fn read(&mut self, most: u64) -> Result<(), Refused> {
        self.data.clear();
        if let Some(from) = &self.from {
            let want = self.left.min(most);
            let got = (&**from).take(want).read_to_end(&mut self.data);
            let got =
                got.map_err(|e| fault(&self.name, Errno::from_io_error(&e).unwrap_or(Errno::IO)));
            if got? as u64 != want {
                return Err(shorter(&self.name));
            }
            self.left -= want;
        }
        if self.left == 0 {
            self.from = None;
        }
        Ok(())
    }
}

impl Copy {
    /// Lists all first: a copy into itself must end, and what cannot be copied stops it before
    /// anything is written.
    fn new(files: Arc<Files>, src: &str, dst: &str) -> Result<Copy, Refused> {
        passed();
        let from = files.roots.ask(OsStr::new(src), false)?.to_read()?;
        let drives = passed();
        let asked = files.roots.ask(OsStr::new(dst), false)?;
        let to = asked.to_make()?;
        let exists = format!("destination already exists: {}", shown(asked.name()));
        if to.look().is_ok() {
            return Err(failed(exists));
        }
        let goes = passed();
        let own = |e| fault(&from.name, e);
        let found = from.look().map_err(own)?;
        let mut items = Vec::new();
        let mut bytes = 0;
        match kind(&found) {
            Kind::Folder => {
                let folder = from.folder.open(&from.name);
                let folder = folder.map_err(|e| missed(&from.name, e))?;
                items.push(Item::Enter(from.name.clone(), found.st_mode));
                list(&files.roots, folder, &from.real, &mut items, &mut bytes)?;
            }
            _ => {
                let file = from.folder.plain(&from.name);
                bytes = size(&file.map_err(|e| match e.status {
                    StatusCode::FORBIDDEN => at(&from.name, e),
                    _ => e,
                })?);
                items.push(Item::File(from.name.clone()));
            }
        }
        files.steps.room(&to.folder, bytes)?;
        let shelf = Shelf::for_target(&files, &to.folder, goes)?;
        Ok(Copy {
            drives,
            waits: None,
            owner: to.folder.owner().map_err(own)?,
            made: Walk::new(shelf.folder().again().map_err(own)?),
            from: Walk::new(from.folder),
            hidden: shelf.name(),
            open: Vec::new(),
            new: Made::default(),
            shelf,
            real: from.real,
            to,
            exists,
            items: items.into_iter(),
            ended: false,
            ready: VecDeque::new(),
            now: None,
            files,
        })
    }

    /// In the turn, also after a `read` that failed: to clear up changes the disk too. None: all is
    /// done, and closed before the answer.
    fn step(mut self, read: Result<(), Refused>) -> Result<Option<Copy>, Refused> {
        match read.and_then(|()| self.write()) {
            Ok(more) => Ok(more.then_some(self)),
            Err(e) => {
                self.now = None;
                self.shelf.clear(); // space is free again when the user reads the answer
                Err(e)
            }
        }
    }

    /// Drives that the next `read` touches.
    fn reads(&self) -> Names {
        match (&self.now, &self.waits) {
            (Some((now, _)), _) if now.same_disk => Names::default(), // it does nothing then
            (Some((now, _)), _) => now.drives.clone(),
            _ if !self.ready.is_empty() => Names::default(),
            (_, Some((_, more))) => self.drives.and(more),
            _ => self.drives.clone(),
        }
    }

    /// Opens and reads what comes next. At most one file stays open.
    fn read(&mut self) -> Result<(), Refused> {
        if let Some((now, _)) = &mut self.now {
            return if now.same_disk {
                Ok(())
            } else {
                now.read(READ)
            };
        }
        if !self.ready.is_empty() {
            return Ok(()); // others had their turn in between
        }
        let mut room = READ;
        while room > 0 && self.ready.len() < ENTRIES {
            let (waited, mut more) = self.waits.take().unzip();
            let Some(item) = waited.or_else(|| self.items.next()) else {
                self.ended = true;
                break;
            };
            let from = self.from.folder();
            let (name, file) = match item {
                Item::Leave => {
                    self.from
                        .leave()
                        .map_err(|e| missed(OsStr::new("folder"), e))?;
                    self.real.pop();
                    self.ready.push_back(Ready::Leave);
                    continue;
                }
                Item::Enter(name, mode) => {
                    let own = |e| missed(&name, e);
                    let next = from.open(&name).map_err(own)?;
                    if !self.from.is_top() {
                        self.real.push(&name); // of the first one it is there: a root has the name "."
                    }
                    self.from.enter(next).map_err(own)?;
                    self.ready.push_back(Ready::Enter(name, mode));
                    continue;
                }
                Item::File(name) => {
                    let file = from.plain(&name)?;
                    (name, file)
                }
                Item::Link(name) => match follow(&self.files.roots, &self.real, &name) {
                    Ok(file) => (name, file),
                    Err(e) => {
                        let drive = missed_drive().ok_or(e)?;
                        let mut more = more.take().unwrap_or_default();
                        more.add(drive);
                        self.waits = Some((Item::Link(name), more));
                        break;
                    }
                },
            };
            let mut source = Source::new(name, file, self.shelf.disk())?;
            source.drives = self.drives.and(&more.unwrap_or_default());
            if !source.same_disk || source.left <= SMALL {
                source.read(room)?;
                room -= source.data.len() as u64;
            }
            let open = source.from.is_some();
            self.ready.push_back(Ready::File(source));
            if open {
                break;
            }
        }
        Ok(())
    }

    /// false: all is done.
    fn write(&mut self) -> Result<bool, Refused> {
        let mut bytes = 0;
        loop {
            if let Some((now, to)) = &mut self.now {
                let (steps, batch) = (&self.files.steps, self.shelf.batch());
                steps.write(batch, &now.name, to, &now.data)?;
                now.data.clear();
                while let Some(from) = now.from.as_ref().filter(|_| now.same_disk)
                    && now.left > 0
                    && bytes < BYTES
                {
                    let most = now.left.min(BYTES - bytes);
                    let n = steps.copy(batch, &now.name, from, to, most)?;
                    if n < most {
                        return Err(shorter(&now.name));
                    }
                    bytes += n;
                    now.left -= n;
                }
                if now.left > 0 {
                    return Ok(true);
                }
                steps.whole(batch, &now.name, to)?;
                self.owner.give(&**to, 0o644);
                let number = fstat(&**to).map_err(|e| fault(&now.name, e))?.st_ino;
                let path = match self.open.last() {
                    Some((folder, _)) => folder.join(&now.name),
                    None => PathBuf::from(&self.hidden),
                };
                self.now = None;
                if self.ours() {
                    self.new.file(path, number);
                }
            }
            // no list without an end, and others can write in between
            if self.new.is_group() {
                self.settle()?;
                return Ok(true);
            }
            match self.ready.pop_front() {
                Some(ready) => self.begin(ready)?,
                None if self.ended => return self.place().map(|()| false),
                None => return Ok(true),
            }
        }
    }

    fn begin(&mut self, ready: Ready) -> Result<(), Refused> {
        let to = self.made.folder();
        // the first one has its name in the end only
        let hidden = self.made.is_top().then_some(&*self.hidden);
        let own = |name: &OsStr, e| match e {
            // it would become one file, and the other is lost
            Errno::EXIST => failed(format!("{}. Nothing was copied.", twice(name))),
            e => missed(name, e),
        };
        match ready {
            Ready::Leave => {
                self.leave();
                let left = self.made.leave();
                left.map_err(|e| missed(OsStr::new("folder"), e))
            }
            Ready::Enter(name, mode) => {
                self.files.steps.one_more(&name, to)?;
                let as_name = hidden.unwrap_or(&name);
                let made = to.make_hidden(as_name, mode, self.owner);
                let made = made.map_err(|e| own(&name, e))?;
                let number = made.stat().map_err(|e| own(&name, e))?.st_ino;
                let path = match self.open.last() {
                    Some((folder, _)) => folder.join(as_name),
                    None => as_name.into(),
                };
                self.open.push((path, number));
                self.made.enter(made).map_err(|e| missed(&name, e))
            }
            Ready::File(source) => {
                let name = &source.name;
                self.files.steps.one_more(name, to)?;
                let made = to.new_file(hidden.unwrap_or(name));
                let made = made.map_err(|e| own(name, e))?;
                self.now = Some((source, made.into()));
                Ok(())
            }
        }
    }

    fn ours(&self) -> bool {
        self.files.steps.is_ours(self.shelf.disk())
    }

    /// Nothing more comes into this folder.
    fn leave(&mut self) {
        if let Some((path, number)) = self.open.pop()
            && self.ours()
        {
            self.new.folder(path, number);
        }
    }

    /// What is whole by now, on a drive all.
    fn settle(&mut self) -> Result<(), Refused> {
        let new = std::mem::take(&mut self.new);
        let (steps, shelf) = (&self.files.steps, &self.shelf);
        steps.settle(shelf.batch(), shelf.folder(), New::Each(&new))
    }

    /// Whole, and on the disk: only now it can be seen.
    fn place(&mut self) -> Result<(), Refused> {
        while !self.open.is_empty() {
            self.leave();
        }
        self.settle()?;
        let (steps, hidden) = (&self.files.steps, self.shelf.folder());
        let mut made = self.to.make_folders(hidden)?;
        let done = rename_new(hidden, &self.hidden, made.folder(), &self.to.name);
        if let Err(e) = done {
            made.take_back();
            let _ = steps.land(hidden); // the folders are gone again
            return Err(match e {
                Errno::EXIST => failed(self.exists.clone()),
                e => fault(&self.to.name, e),
            });
        }
        self.shelf.placed(&self.hidden);
        steps.land(hidden)
    }
}

/// All that is below `folder`, without a last `Leave`. Err: something in it cannot be copied.
fn list(
    roots: &Roots,
    folder: Folder,
    real: &Path,
    items: &mut Vec<Item>,
    bytes: &mut u64,
) -> Result<(), Refused> {
    let mut real = real.to_owned();
    walk(folder, Wanted::Users, |seen| {
        items.push(match seen {
            Seen::Into(name, next) => {
                real.push(name);
                let mode = next.stat().map_err(|e| fault(name, e))?.st_mode;
                Item::Enter(name.into(), mode)
            }
            Seen::Out => {
                real.pop();
                Item::Leave
            }
            Seen::Entry(folder, name, Kind::File) => {
                *bytes += folder.look(name).map_err(|e| fault(name, e))?.st_size as u64;
                Item::File(name.into())
            }
            Seen::Entry(_, name, Kind::Link) => {
                *bytes += size(&follow(roots, &real, name)?);
                Item::Link(name.into())
            }
            Seen::Entry(_, name, _) => {
                let text = format!("{}: {}", shown(name), super::place::NOT_PLAIN);
                return Err(Refused::new(StatusCode::FORBIDDEN, text));
            }
        });
        Ok(())
    })
}
