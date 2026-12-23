//! /api/delete, /api/copy, /api/rename

use super::place::{
    Folder, Kind, Owner, Place, Roots, failed, fault, kind, missed, rename_new, shown,
};
use super::shelf::Shelf;
use super::{Files, Query, done, next, wrong};
use crate::web::{Refused, work};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;
use std::vec::IntoIter;

/// Two paths as JSON.
const BODY: usize = 64 << 10;
/// Of a copy, in one turn. Others can write between two.
const BYTES: u64 = 16 << 20;
const ENTRIES: usize = 256;

pub async fn delete(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    files.may_write()?;
    let query = Query::new(request.uri());
    let path = query.want_path()?;
    let tree = query.get("recursive") == b"true";
    work(move || {
        let place = files.roots.ask(&path, false)?.to_write()?;
        place.may_go("delete")?;
        match remove(&place, &path, tree) {
            Err(e) if tree && e.status == StatusCode::NOT_FOUND => {} // gone is gone
            done => done?,
        }
        Ok(done("deleted", path.as_bytes()))
    })
    .await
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
    work(move || {
        let asked = files.roots.ask(OsStr::new(&new), false);
        let from = files.roots.ask(OsStr::new(&old), false)?.to_write()?;
        let asked = asked?;
        let to = asked.to_move()?;
        from.may_go("rename")?;
        let in_use = || failed(format!("name already in use: {}", shown(asked.name())));
        if to.look().is_ok() {
            return Err(in_use());
        }
        from.want_folder()?;
        to.want_folder()?;
        match rename_new(&from.folder, &from.name, &to.folder, &to.name) {
            Err(Errno::EXIST) => return Err(in_use()),
            done => done.map_err(|e| fault(&from.name, e))?,
        }
        Ok(done("renamed", new.as_bytes()))
    })
    .await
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
        let mut copy = work(move || Copy::new(all, &src, &dst)).await?;
        loop {
            // no thread is held while it waits for its turn
            let turn = files.turn.clone().lock_owned().await;
            let step = work(move || {
                let _turn = turn;
                let more = copy.step()?;
                Ok((copy, more))
            });
            let more;
            (copy, more) = step.await?;
            if !more {
                return Ok(());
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

/// Grows on the shelf, and gets its name when all is there.
struct Copy {
    files: Arc<Files>,
    to: Place,
    /// Of the deepest folder that was there.
    owner: Owner,
    exists: String,
    items: IntoIter<Item>,
    /// Folders that it is in: here and in the copy.
    open: Vec<(Folder, Folder)>,
    /// The real path of the last one, to follow links.
    real: std::path::PathBuf,
    now: Option<Now>,
    shelf: Shelf,
    hidden: OsString,
}

struct Now {
    name: OsString,
    from: File,
    to: File,
    left: u64,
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

impl Copy {
    /// Lists all first: a copy into itself must end, and what cannot be copied stops it before
    /// anything is written.
    fn new(files: Arc<Files>, src: &str, dst: &str) -> Result<Copy, Refused> {
        let from = files.roots.ask(OsStr::new(src), false)?.to_read()?;
        let asked = files.roots.ask(OsStr::new(dst), false)?;
        let to = asked.to_make()?;
        let exists = format!("destination already exists: {}", shown(asked.name()));
        if to.look().is_ok() {
            return Err(failed(exists));
        }
        let own = |e| fault(&from.name, e);
        let found = from.look().map_err(own)?;
        let mut items = Vec::new();
        let mut bytes = 0;
        match kind(&found) {
            Kind::Folder => {
                let folder = from.folder.open(&from.name);
                let folder = folder.map_err(|e| missed(&from.name, e))?;
                items.push(Item::Enter(from.name.clone(), found.st_mode));
                list(&files.roots, &folder, &from.real, &mut items, &mut bytes)?;
                items.push(Item::Leave);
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
        let shelf = Shelf::for_target(&files, &to.folder)?;
        let real = from.real.parent().unwrap_or(&from.real).to_owned();
        Ok(Copy {
            owner: to.folder.owner().map_err(own)?,
            open: vec![(from.folder, shelf.folder().again().map_err(own)?)],
            hidden: shelf.name(),
            shelf,
            real,
            to,
            exists,
            items: items.into_iter(),
            now: None,
            files,
        })
    }

    /// false: all is done.
    fn step(&mut self) -> Result<bool, Refused> {
        let done = self.some();
        if done.is_err() {
            self.now = None;
            self.shelf.clear(); // space is free again when the user reads the answer
        }
        done
    }

    fn some(&mut self) -> Result<bool, Refused> {
        let (mut bytes, mut entries) = (0, 0);
        while bytes < BYTES && entries < ENTRIES {
            if let Some(now) = &mut self.now {
                let steps = &self.files.steps;
                // what a recording adds from now on is not in it
                let most = now.left.min(BYTES - bytes);
                let n = steps.copy(&now.name, &now.from, &now.to, most)?;
                bytes += n;
                now.left -= n;
                if n < most || now.left == 0 {
                    self.owner.give(&now.to, 0o644);
                    self.now = None;
                }
                continue;
            }
            entries += 1;
            let Some(item) = self.items.next() else {
                self.place()?;
                return Ok(false);
            };
            self.begin(item)?;
        }
        Ok(true)
    }

    fn begin(&mut self, item: Item) -> Result<(), Refused> {
        let Some((from, to)) = self.open.last() else {
            return Ok(());
        };
        // the first one has its name in the end only
        let first = self.open.len() == 1;
        let new = |name: &OsString| {
            if first {
                self.hidden.clone()
            } else {
                name.clone()
            }
        };
        let own = |name: &OsStr, e| match e {
            // it would become one file, and the other is lost
            Errno::EXIST => failed(format!(
                "{}: this disk does not tell small and capital letters apart, and the name is there twice. Nothing was copied.",
                shown(name)
            )),
            e => fault(name, e),
        };
        let (name, file) = match item {
            Item::Leave => {
                self.open.pop();
                self.real.pop();
                return Ok(());
            }
            Item::Enter(name, mode) => {
                let next = from.open(&name).map_err(|e| missed(&name, e))?;
                self.files.steps.one_more(&name, to)?;
                let made = to.make_hidden(&new(&name), mode, self.owner);
                let made = made.map_err(|e| own(&name, e))?;
                self.real.push(&name);
                self.open.push((next, made));
                return Ok(());
            }
            Item::File(name) => {
                let file = from.plain(&name)?;
                (name, file)
            }
            Item::Link(name) => {
                let file = follow(&self.files.roots, &self.real, &name)?;
                (name, file)
            }
        };
        self.files.steps.one_more(&name, to)?;
        let made = to.new_file(&new(&name)).map_err(|e| own(&name, e))?;
        self.now = Some(Now {
            left: size(&file),
            name,
            from: file,
            to: made,
        });
        Ok(())
    }

    /// Whole, and on the disk: only now it can be seen.
    fn place(&mut self) -> Result<(), Refused> {
        self.files.steps.settle(self.shelf.folder(), None)?;
        let mut made = self.to.make_folders()?;
        let done = rename_new(
            self.shelf.folder(),
            &self.hidden,
            &made.folder,
            &self.to.name,
        );
        match done {
            Ok(()) => {
                self.shelf.placed(&self.hidden);
                Ok(())
            }
            Err(e) => {
                made.take_back();
                Err(match e {
                    Errno::EXIST => failed(self.exists.clone()),
                    e => fault(&self.to.name, e),
                })
            }
        }
    }
}

fn list(
    roots: &Roots,
    folder: &Folder,
    real: &Path,
    items: &mut Vec<Item>,
    bytes: &mut u64,
) -> Result<(), Refused> {
    for (name, kind) in folder.names().map_err(|e| fault(real.as_os_str(), e))? {
        match kind {
            Kind::Folder => {
                let next = folder.open(&name).map_err(|e| missed(&name, e))?;
                let mode = next.stat().map_err(|e| fault(&name, e))?.st_mode;
                let real = real.join(&name);
                items.push(Item::Enter(name, mode));
                list(roots, &next, &real, items, bytes)?;
                items.push(Item::Leave);
            }
            Kind::File => {
                let found = folder.look(&name).map_err(|e| fault(&name, e))?;
                *bytes += found.st_size as u64;
                items.push(Item::File(name));
            }
            Kind::Link => {
                *bytes += size(&follow(roots, real, &name)?);
                items.push(Item::Link(name));
            }
            Kind::Else => {
                let text = format!("{}: {}", shown(&name), super::place::NOT_PLAIN);
                return Err(Refused::new(StatusCode::FORBIDDEN, text));
            }
        }
    }
    Ok(())
}
