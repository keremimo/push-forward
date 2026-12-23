//! GET /api/download: a file goes to Go as an open file, a folder as ZIP.
//! POST /api/upload: into temporary files, and in their places when all is there.

use super::form::{Form, Piece};
use super::place::{
    Asked, Folder, Kind, LINK_OUT, Owner, base, failed, fault, kind, relative, rename_new,
    rename_over, shown,
};
use super::shelf::Shelf;
use super::zip::Zip;
use super::{Files, Query, json, next, text, wrong};
use crate::log;
use crate::web::{Refused, work};
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use hyper::body::Frame;
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

/// Of a ZIP, made at once. One waits for the network, no more.
const ZIP_PIECE: usize = 128 << 10;
/// Of an upload, written at once.
const PIECE: usize = 256 << 10;
/// A longer path cannot be.
const RELATIVE: usize = 64 << 10;

enum Found {
    File(u64),
    Folder(Box<Zip>),
}

pub async fn download(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    let query = Query::new(request.uri());
    let path = query.want_path()?;
    let advanced = query.advanced();
    let all = files.clone();
    let (name, found) = work(move || {
        let asked = files.roots.ask(&path, advanced).map_err(|e| Refused {
            status: StatusCode::FORBIDDEN,
            ..e
        })?;
        let not_found = |_| Refused::new(StatusCode::NOT_FOUND, "not found");
        let place = asked.to_read().map_err(|e| match e.status {
            StatusCode::CONFLICT => e,
            _ if e.text == LINK_OUT => e,
            _ => Refused::new(StatusCode::NOT_FOUND, "not found"),
        })?;
        let found = place.look().map_err(not_found)?;
        let name = asked.name().as_bytes().to_vec();
        if kind(&found) != Kind::Folder {
            let file = place.folder.plain(&place.name)?;
            let n = files.app.link.hand_over(&file);
            let n = n.map_err(|e| failed(format!("cannot pass the file on: {e}")))?;
            return Ok((name, Found::File(n)));
        }
        // no ZIP of system folders
        if !asked.in_roots() {
            let text = "folder download not allowed outside the allowed roots";
            return Err(Refused::new(StatusCode::FORBIDDEN, text));
        }
        let place = asked.to_read_in_roots()?;
        let own = |e| super::place::missed(&place.name, e);
        let folder = place.folder.open(&place.name).map_err(own)?;
        let name = [&name[..], b".zip"].concat();
        Ok((name, Found::Folder(Box::new(Zip::new(folder, place.real)?))))
    })
    .await?;
    let name = disposition(&name);
    Ok(match found {
        Found::File(n) => {
            let headers = [("Push-Part-File", HeaderValue::from(n))];
            ([(CONTENT_DISPOSITION, name)], headers).into_response()
        }
        Found::Folder(zip) => {
            let kind = HeaderValue::from_static("application/zip");
            let headers = [(CONTENT_TYPE, kind), (CONTENT_DISPOSITION, name)];
            let state = Sends::Waits(zip);
            (headers, Body::new(Packed { files: all, state })).into_response()
        }
    })
}

/// Not escaped, as in Go. A header cannot hold control characters.
fn disposition(name: &[u8]) -> HeaderValue {
    let plain = |b: &u8| {
        if *b == b'\t' || *b >= b' ' && *b != 0x7f {
            *b
        } else {
            b' '
        }
    };
    let name: Vec<u8> = name.iter().map(plain).collect();
    let all = [b"attachment; filename=\"", &name[..], b"\""].concat();
    HeaderValue::from_bytes(&all).unwrap_or(HeaderValue::from_static("attachment"))
}

/// Body of a ZIP. It holds no thread while it waits for the network. An error breaks the
/// connection: a ZIP that is not whole must not look whole.
struct Packed {
    files: Arc<Files>,
    state: Sends,
}

type Making = Pin<Box<dyn Future<Output = Result<(Box<Zip>, Vec<u8>), Refused>> + Send>>;

enum Sends {
    Waits(Box<Zip>),
    Makes(Making),
    Ended,
}

impl HttpBody for Packed {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        if let Sends::Waits(_) = self.state
            && let Sends::Waits(mut zip) = std::mem::replace(&mut self.state, Sends::Ended)
        {
            let files = self.files.clone();
            self.state = Sends::Makes(Box::pin(work(move || {
                let piece = zip.next(&files.roots, ZIP_PIECE)?;
                Ok((zip, piece))
            })));
        }
        let Sends::Makes(making) = &mut self.state else {
            return Poll::Ready(None);
        };
        let made = ready!(making.as_mut().poll(cx));
        self.state = Sends::Ended;
        Poll::Ready(match made {
            Ok((_, piece)) if piece.is_empty() => None,
            Ok((zip, piece)) => {
                self.state = Sends::Waits(zip);
                Some(Ok(Frame::data(piece.into())))
            }
            Err(e) => {
                log::line(&format!("ZIP breaks off: {}", e.text));
                Some(Err(io::Error::other(e.text)))
            }
        })
    }
}

pub async fn upload(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    files.may_write()?;
    let query = Query::new(request.uri());
    let path = query.want_path()?;
    let broken = |why: &str| wrong(format!("The upload is broken: {why}."));
    if query.bad {
        return Err(broken("its address cannot be read"));
    }
    let kind = request.headers().get(CONTENT_TYPE);
    let form = Form::new(kind.map_or(b"", |k| k.as_bytes())).map_err(broken)?;
    let promised = request.headers().get(CONTENT_LENGTH);
    let promised = promised.and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let most = files.app.hello.max_upload_mb.saturating_mul(1 << 20);
    if promised.is_some_and(|n| n > most) {
        return Err(too_big(&files));
    }
    let mut upload = Some(Upload {
        files,
        path,
        promised: promised.unwrap_or(0),
        shelf: None,
        file: None,
        field: None,
        relative: None,
        new: Vec::new(),
    });
    let done = receive(request.into_body(), form, most, &mut upload).await;
    if done.is_err()
        && let Some(upload) = upload
    {
        let _ = work(move || {
            upload.clear();
            Ok(())
        })
        .await;
    }
    let names: Vec<_> = done?.iter().map(|n| text(n.as_bytes())).collect();
    let count = names.len();
    // empty is null, as in Go
    let names = (count > 0).then_some(names);
    Ok(json(
        serde_json::json!({ "uploaded": names, "count": count }).to_string(),
    ))
}

fn too_big(files: &Files) -> Refused {
    let most = files.app.hello.max_upload_mb;
    let text = format!("The upload is too big: {most} MB at most.");
    Refused::new(StatusCode::PAYLOAD_TOO_LARGE, text)
}

/// `upload` is there after an error, if it has something to remove.
async fn receive(
    mut body: Body,
    mut form: Form,
    most: u64,
    upload: &mut Option<Upload>,
) -> Result<Vec<OsString>, Refused> {
    let broken = |why: &str| wrong(format!("The upload is broken: {why}."));
    let (mut all, mut ended) = (0, false);
    while !form.ended() {
        let mut pieces = Vec::new();
        let mut size = 0;
        while size < PIECE && !ended && !form.ended() {
            // what is there already, else one work for each packet
            let piece = if size == 0 {
                next(&mut body).await
            } else {
                tokio::task::yield_now().await; // the connection reads only when we wait
                let mut cx = Context::from_waker(std::task::Waker::noop());
                match std::pin::pin!(next(&mut body)).poll(&mut cx) {
                    Poll::Ready(piece) => piece,
                    Poll::Pending => break,
                }
            };
            match piece {
                None => {
                    ended = true;
                    form.end().map_err(broken)?;
                }
                Some(Err(_)) => return Err(broken("it was cut off")),
                Some(Ok(data)) => {
                    size += data.len();
                    all += data.len() as u64;
                    if let Some(upload) = upload
                        && all > most
                    {
                        return Err(too_big(&upload.files));
                    }
                    form.read(data, &mut pieces).map_err(broken)?;
                }
            }
        }
        let Some(mut now) = upload.take() else {
            return Err(broken("it was cut off"));
        };
        let whole = form.ended();
        // no thread is held while it waits for its turn
        let turn = now.files.turn.clone().lock_owned().await;
        let (now, done) = work(move || {
            let _turn = turn;
            let mut done = pieces
                .into_iter()
                .try_for_each(|p| now.take(p))
                .map(|()| None);
            if done.is_ok() && whole {
                done = now.place().map(Some);
            }
            Ok((now, done))
        })
        .await?;
        *upload = Some(now);
        if let Some(names) = done? {
            return Ok(names);
        }
    }
    Err(broken("it was cut off"))
}

struct Upload {
    files: Arc<Files>,
    path: OsString,
    promised: u64,
    shelf: Option<Arc<Shelf>>,
    file: Option<(File, New)>,
    field: Option<(Vec<u8>, Vec<u8>)>,
    /// Comes after the file. One counts for all files, the first.
    relative: Option<Vec<u8>>,
    new: Vec<New>,
}

/// A file that is whole, on the shelf.
struct New {
    name: OsString,   // from the client
    hidden: OsString, // on the shelf
    number: u64,      // to know it again
}

/// Where it goes.
struct Target {
    shelf: Arc<Shelf>,
    hidden: OsString,
    number: u64,
    folder: Rc<Folder>,
    name: OsString,
    there: bool,
}

/// Go answers 500 for all errors of the system here.
fn not_allowed(name: &OsStr, e: Refused) -> Refused {
    let text = match e.status {
        StatusCode::NOT_FOUND => format!("{}: No such file or directory", shown(name)),
        StatusCode::FORBIDDEN if e.text == LINK_OUT => {
            return Refused::new(e.status, format!("destination not allowed: {LINK_OUT}"));
        }
        StatusCode::FORBIDDEN => format!("{}: Operation not permitted", shown(name)),
        _ if e.text.starts_with("path not allowed") => {
            format!("destination not allowed: {}", e.text)
        }
        _ => return e,
    };
    failed(text)
}

impl Upload {
    fn take(&mut self, piece: Piece) -> Result<(), Refused> {
        match piece {
            Piece::File(name) => {
                if self.shelf.is_none() {
                    self.shelf = Some(Arc::new(self.first()?));
                }
                let Some(shelf) = &self.shelf else {
                    return Ok(());
                };
                let name = OsString::from_vec(name);
                let own = |e| fault(&name, e);
                self.files.steps.one_more(&name, shelf.folder())?;
                let hidden = shelf.name();
                let file = shelf.folder().new_file(&hidden).map_err(own)?;
                let number = file.metadata().map_err(|_| own(Errno::IO))?.ino();
                let new = New {
                    name,
                    hidden,
                    number,
                };
                self.file = Some((file, new));
            }
            Piece::Field(name) => self.field = Some((name, Vec::new())),
            Piece::Data(data) => {
                if let Some((file, new)) = &self.file {
                    self.files.steps.write(&new.name, file, &data)?;
                } else if let Some((_, value)) = &mut self.field {
                    let left = RELATIVE - value.len();
                    value.extend(&data[..data.len().min(left)]);
                }
            }
            Piece::End => {
                self.new.extend(self.file.take().map(|(_, new)| new));
                if let Some((name, value)) = self.field.take()
                    && name == b"relativePath"
                    && self.relative.is_none()
                {
                    self.relative = Some(value);
                }
            }
        }
        Ok(())
    }

    /// Before the first byte: is the folder allowed, and is there space?
    fn first(&self) -> Result<Shelf, Refused> {
        let folder = self.files.roots.ask(&self.path, false)?;
        let own = |e| not_allowed(folder.name(), e);
        let inside = folder.below(OsStr::new("x")).map_err(own)?;
        let place = inside.to_make().map_err(own)?;
        self.files.steps.room(&place.folder, self.promised)?;
        Shelf::for_target(&self.files, &place.folder)
    }

    /// All is there: each file gets its place, or none does.
    fn place(&mut self) -> Result<Vec<OsString>, Refused> {
        if self.new.is_empty() {
            return Ok(Vec::new());
        }
        let folder = self.files.roots.ask(&self.path, false)?;
        let relative = match &self.relative {
            Some(text) => relative(OsStr::from_bytes(text))?,
            None => None,
        };
        let mut made = Vec::new();
        let mut names = Vec::new();
        let done = self
            .targets(&folder, relative, &mut made, &mut names)
            .and_then(|targets| self.put(targets));
        if let Err(e) = done {
            made.iter_mut()
                .rev()
                .for_each(super::place::Made::take_back);
            return Err(e);
        }
        Ok(names)
    }

    fn targets(
        &self,
        folder: &Asked,
        relative: Option<OsString>,
        made: &mut Vec<super::place::Made>,
        names: &mut Vec<OsString>,
    ) -> Result<Vec<Target>, Refused> {
        let mut targets = Vec::new();
        // most have the same folder: opened once
        let mut last: Option<(std::path::PathBuf, Rc<Folder>, Owner)> = None;
        for new in &self.new {
            let below = match &relative {
                Some(path) => path.clone(),
                None => base(&new.name).ok_or_else(|| failed("invalid filename"))?,
            };
            let asked = folder.below(&below).map_err(|e| not_allowed(&below, e))?;
            let own = |e| not_allowed(asked.name(), e);
            let place = asked.to_make().map_err(own)?;
            let at = place.real.parent().unwrap_or(&place.real);
            let (folder, owner) = match &last {
                Some((path, folder, owner)) if path == at => (folder.clone(), *owner),
                _ => {
                    let now = place.make_folders().map_err(own)?;
                    let sys = |e| own(fault(asked.name(), e));
                    let folder = Rc::new(now.folder.again().map_err(sys)?);
                    made.push(now);
                    let owner = folder.owner().map_err(sys)?;
                    last = Some((at.into(), folder.clone(), owner));
                    (folder, owner)
                }
            };
            let there = match folder.look(&place.name) {
                Err(Errno::NOENT) => false,
                Err(e) => return Err(own(fault(asked.name(), e))),
                Ok(s) if kind(&s) == Kind::Folder => {
                    return Err(fault(asked.name(), Errno::ISDIR));
                }
                Ok(_) => true,
            };
            targets.push(self.target(new, folder, owner, place.name, there)?);
            names.push(asked.name().to_owned());
        }
        Ok(targets)
    }

    /// Gives the file its owner. On another disk than the shelf: copies it there first.
    fn target(
        &self,
        new: &New,
        folder: Rc<Folder>,
        owner: Owner,
        name: OsString,
        there: bool,
    ) -> Result<Target, Refused> {
        let own = |e| fault(&new.name, e);
        let shelf = self.shelf.as_ref().ok_or_else(|| own(Errno::NOENT))?;
        let file = shelf.folder().same_file(&new.hidden, new.number);
        let mut file = file.map_err(own)?;
        let mut target = Target {
            shelf: shelf.clone(),
            hidden: new.hidden.clone(),
            number: new.number,
            folder,
            name,
            there,
        };
        if !shelf.reaches(&target.folder) {
            let steps = &self.files.steps;
            let size = file.metadata().map_or(0, |m| m.len());
            steps.room(&*target.folder, size)?;
            target.shelf = Arc::new(Shelf::for_target(&self.files, &target.folder)?);
            target.hidden = target.shelf.name();
            let copy = target.shelf.folder().new_file(&target.hidden);
            let copy = copy.map_err(own)?;
            if steps.copy(&new.name, &file, &copy, u64::MAX)? != size {
                return Err(own(Errno::IO));
            }
            target.number = copy.metadata().map_err(|_| own(Errno::IO))?.ino();
            file = copy;
        }
        owner.give(&file, 0o644);
        Ok(target)
    }

    /// Power cut after a rename: the old file or the new one, never an empty one. New files have
    /// nothing to lose, and a sync costs time: one for all that replace something.
    fn put(&self, targets: Vec<Target>) -> Result<(), Refused> {
        let steps = &self.files.steps;
        let mut synced = Vec::new();
        let replace: Vec<_> = targets.iter().filter(|t| t.there).collect();
        for t in &replace {
            let disk = t.shelf.folder().stat().map_or(0, |s| s.st_dev);
            if replace.len() == 1 {
                let file = t.shelf.folder().same_file(&t.hidden, t.number);
                steps.settle(
                    t.shelf.folder(),
                    Some(&file.map_err(|e| fault(&t.name, e))?),
                )?;
            } else if !synced.contains(&disk) {
                steps.settle(t.shelf.folder(), None)?;
                synced.push(disk);
            }
        }
        for t in targets {
            let own = |e| fault(&t.name, e);
            let from = t.shelf.folder();
            let mut there = t.there;
            if !there {
                match rename_new(from, &t.hidden, &t.folder, &t.name) {
                    Err(Errno::EXIST) => {
                        // came just now: the same care
                        let file = from.same_file(&t.hidden, t.number).map_err(own)?;
                        steps.settle(from, Some(&file))?;
                        there = true;
                    }
                    done => done.map_err(own)?,
                }
            }
            if there {
                rename_over(from, &t.hidden, &t.folder, &t.name).map_err(own)?;
            }
            t.shelf.placed(&t.hidden);
        }
        Ok(())
    }

    fn clear(self) {
        drop(self.file);
        if let Some(shelf) = self.shelf {
            shelf.clear();
        }
    }
}
