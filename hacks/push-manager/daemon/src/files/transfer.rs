//! GET /api/download: a file goes to Go as an open file, a folder as ZIP.
//! POST /api/upload: into temporary files, and in their places when all is there.

use super::drives::{Names, Opened, find_on, is_missed, missed, passed, work_on};
use super::form::{Form, Piece};
use super::place::{
    Asked, Folder, Kind, LINK_OUT, Owner, Place, base, changed, failed, fault, kind, reason,
    relative, rename_new, rename_over, shown,
};
use super::shelf::Shelf;
use super::steps::{self, GROUP, Made};
use super::zip::Zip;
use super::{Files, Query, json, next, text, wrong};
use crate::front::file;
use crate::log;
use crate::web::Refused;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use hyper::body::Frame;
use rustix::io::Errno;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::vec::IntoIter;

/// Of a ZIP, made at once. One waits for the network, no more.
const ZIP_PIECE: usize = 512 << 10;
/// Of an upload, written at once.
const PIECE: usize = 256 << 10;
/// A longer path cannot be.
const RELATIVE: usize = 64 << 10;
/// Read at once from one disk for another.
const MOVED: u64 = 2 << 20;

enum Found {
    /// Go sends it.
    Passed(u64),
    File(file::Opened),
    Folder(Box<Zip>),
}

pub async fn download(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    let (method, headers) = (request.method().clone(), request.headers().clone());
    let query = Query::new(request.uri().query());
    let path = query.want_path()?;
    let advanced = query.advanced();
    let all = files.clone();
    let (drives, mut names) = (files.drives.clone(), files.roots.drives(&path));
    let (name, mut found) = find_on(&drives, &mut names, move || {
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
            let open = || file::Opened::new(file, &name).map_err(|e| failed(e.to_string()));
            let found = match n {
                Some(n) => Found::Passed(n),
                None => Found::File(open()?),
            };
            return Ok((name, found));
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
    if let Found::Folder(zip) = &mut found {
        zip.drives = names.clone();
    }
    let name = disposition(&name);
    Ok(match found {
        Found::File(open) => {
            let mut answer = open.answer(&method, &headers, drives, names);
            answer.headers_mut().insert(CONTENT_DISPOSITION, name);
            answer
        }
        Found::Passed(n) => {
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

type Making = Pin<Box<dyn Future<Output = Result<(Box<Zip>, super::zip::Piece), Refused>> + Send>>;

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
            self.state = Sends::Makes(Box::pin(async move {
                loop {
                    let (all, names) = (files.clone(), zip.reads());
                    let piece;
                    (zip, piece) = work_on(&files.drives, &names, move || {
                        let piece = zip.next(&all.roots, ZIP_PIECE)?;
                        Ok((zip, piece))
                    })
                    .await?;
                    if !piece.as_ref().is_empty() || !zip.waits() {
                        return Ok((zip, piece));
                    }
                }
            }));
        }
        let Sends::Makes(making) = &mut self.state else {
            return Poll::Ready(None);
        };
        let made = ready!(making.as_mut().poll(cx));
        self.state = Sends::Ended;
        Poll::Ready(match made {
            Ok((_, piece)) if piece.as_ref().is_empty() => None,
            Ok((zip, piece)) => {
                self.state = Sends::Waits(zip);
                Some(Ok(Frame::data(Bytes::from_owner(piece))))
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
    let query = Query::new(request.uri().query());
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
        looked: 0,
        moving: None,
        old: None,
    });
    let done = receive(request.into_body(), form, most, &mut upload).await;
    if done.is_err()
        && let Some(upload) = upload
    {
        upload.clear().await;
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
        let whole = form.ended();
        let begins = pieces.iter().any(|p| matches!(p, Piece::File(_)));
        if begins && upload.as_ref().is_some_and(|u| u.shelf.is_none()) {
            find(upload, Upload::first).await?;
        }
        let done = with(upload, move |now| {
            pieces.into_iter().try_for_each(|p| now.take(p))?;
            // many: others have their turn in between
            if whole && now.new.len() <= GROUP {
                now.place()
            } else {
                Ok(Placed::Not)
            }
        });
        let done = match done.await? {
            Placed::Not if whole => place(upload).await?,
            done => done,
        };
        match done {
            Placed::Not => {}
            Placed::Names(names) => return Ok(names),
            Placed::Elsewhere => {
                with(upload, Upload::read_back).await?;
                find(upload, Upload::go_there).await?;
                while let Some(data) = fetch(upload).await? {
                    with(upload, |now| now.store(data)).await?;
                }
                if let Some(now) = upload
                    && let Some(old) = now.old.take()
                {
                    clear(&now.files, old, ()).await;
                }
                if let Placed::Names(names) = place(upload).await? {
                    return Ok(names);
                }
                return Err(changed());
            }
        }
    }
    Err(broken("it was cut off"))
}

/// All is there.
async fn place(upload: &mut Option<Upload>) -> Result<Placed, Refused> {
    while with(upload, Upload::settle_some).await? {}
    with(upload, Upload::place).await
}

/// Takes the turn of its disk, so never call it with one. `open`: files on it, closed first.
async fn clear(files: &Files, shelf: Arc<Shelf>, open: impl Send + 'static) {
    let (disk, names) = (shelf.disk(), shelf.drives().clone());
    let done = files.change(disk, &names, move || {
        drop(open);
        shelf.clear();
        Ok(())
    });
    let _ = done.await; // no thread: the shelf does it when it goes
}

/// `f` on a thread, in the turn of the disk that the files lie on. The upload is there again after it.
async fn with<T: Send + 'static>(
    upload: &mut Option<Upload>,
    f: impl FnOnce(&mut Upload) -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    let Some(mut now) = upload.take() else {
        return Err(ended());
    };
    let (files, shelf) = (now.files.clone(), now.shelf.clone());
    let f = move || {
        let done = f(&mut now);
        Ok((now, done))
    };
    let (now, done) = match shelf {
        Some(shelf) => files.change(shelf.disk(), shelf.drives(), f).await?,
        None => work_on(&files.drives, &Names::default(), f).await?, // only fields until now
    };
    *upload = Some(now);
    done
}

/// Looks where the files go, see `find_on`. It changes nothing, so it needs no turn.
async fn find(
    upload: &mut Option<Upload>,
    f: fn(&mut Upload) -> Result<(), Refused>,
) -> Result<(), Refused> {
    let Some(now) = upload.take() else {
        return Err(ended());
    };
    let files = now.files.clone();
    let mut names = files.roots.drives(&now.path);
    let mut now = Some(now);
    let found = find_on(&files.drives, &mut names, move || {
        let upload = now.as_mut().ok_or_else(ended)?;
        let done = f(upload);
        match done {
            // the drive has no place yet: once more, with this upload
            Err(e) if is_missed() => Err(e),
            done => Ok((now.take(), done)),
        }
    });
    let done;
    (*upload, done) = found.await?;
    done
}

/// The next bytes from the disk that the files lay on first.
async fn fetch(upload: &mut Option<Upload>) -> Result<Option<Vec<u8>>, Refused> {
    let Some(mut now) = upload.take() else {
        return Err(ended());
    };
    let files = now.files.clone();
    let names = now.old.as_ref().map(|old| old.drives().clone());
    let done;
    (now, done) = work_on(&files.drives, &names.unwrap_or_default(), move || {
        let done = now.fetch();
        Ok((now, done))
    })
    .await?;
    *upload = Some(now);
    done
}

fn ended() -> Refused {
    failed("the upload has ended")
}

enum Placed {
    Not,
    Names(Vec<OsString>),
    /// They go to another disk, through a link or a disk below the folder. That is known only now.
    Elsewhere,
}

struct Upload {
    files: Arc<Files>,
    path: OsString,
    promised: u64,
    shelf: Option<Arc<Shelf>>,
    file: Option<(Opened, (OsString, OsString))>, // name from the client, name on the shelf
    field: Option<(Vec<u8>, Vec<u8>)>,
    /// Comes after the file. One counts for all files, the first.
    relative: Option<Vec<u8>>,
    new: Vec<New>,
    /// `settle_some` has looked at so many of them.
    looked: usize,
    moving: Option<Moving>,
    /// Before it moved.
    old: Option<Arc<Shelf>>,
}

/// A file that is whole, on the shelf.
struct New {
    name: OsString,   // from the client
    hidden: OsString, // on the shelf
    number: u64,      // to know it again
    size: u64,
    /// It has been synced already.
    safe: bool,
    /// Only of the last one, many would be too many. It knows all write errors of its file.
    open: Option<Opened>,
}

/// To a shelf on another disk. Reads without the turn, so that a disk that hangs stops no other.
struct Moving {
    shelf: Arc<Shelf>,
    left: IntoIter<New>,
    now: Option<(New, Opened, Option<Opened>, u64)>, // from, to, and bytes left
    done: Vec<New>,
}

/// Where it goes.
struct Target {
    /// It is the only one: a sync of it is enough.
    only: Option<File>,
    hidden: OsString,
    number: u64,
    size: u64,
    folder: Rc<Folder>,
    name: OsString,
    there: bool,
    /// See `New`.
    safe: bool,
}

/// Another program was faster. Or two names of the form are one for the disk: FAT does not tell small
/// and capital letters apart, takes dots at the end away, and gives long names a short one too.
fn taken(name: &OsStr) -> Refused {
    let text = format!(
        "{}: something with this name has come just now, or it is the same name as another one of the upload on this disk. Nothing was saved.",
        shown(name)
    );
    Refused::new(StatusCode::CONFLICT, text)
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
                let shelf = self.shelf()?;
                let name = OsString::from_vec(name);
                let own = |e| fault(&name, e);
                self.files.steps.one_more(&name, shelf.folder())?;
                let hidden = shelf.name();
                let file = shelf.folder().new_file(&hidden).map_err(own)?;
                self.file = Some((file.into(), (name, hidden)));
            }
            Piece::Field(name) => self.field = Some((name, Vec::new())),
            Piece::Data(data) => {
                if let Some((file, (name, _))) = &self.file {
                    let shelf = self.shelf()?;
                    self.files.steps.write(shelf.batch(), name, file, &data)?;
                } else if let Some((_, value)) = &mut self.field {
                    let left = RELATIVE - value.len();
                    value.extend(&data[..data.len().min(left)]);
                }
            }
            Piece::End => {
                if let Some((file, (name, hidden))) = self.file.take() {
                    self.files
                        .steps
                        .whole(self.shelf()?.batch(), &name, &file)?;
                    keep(&mut self.new, New::of(name, hidden, file)?);
                }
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

    fn shelf(&self) -> Result<Arc<Shelf>, Refused> {
        self.shelf.clone().ok_or_else(changed)
    }

    /// Before the first byte: is the folder allowed, and is there space?
    fn first(&mut self) -> Result<(), Refused> {
        passed();
        let folder = self.files.roots.ask(&self.path, false)?;
        let own = |e| not_allowed(folder.name(), e);
        let inside = folder.below(OsStr::new("x")).map_err(own)?;
        let place = inside.to_make().map_err(own)?;
        self.files.steps.room(&place.folder, self.promised)?;
        self.shelf = Some(Arc::new(Shelf::for_target(
            &self.files,
            &place.folder,
            passed(),
        )?));
        Ok(())
    }

    fn relative(&self) -> Result<Option<OsString>, Refused> {
        let text = self.relative.as_ref();
        text.map_or(Ok(None), |text| relative(OsStr::from_bytes(text)))
    }

    /// Of many files: syncs the next ones that replace something, before `place` does all in one turn.
    /// false: that was the last. It decides nothing: `place` looks again, and tells what is wrong.
    fn settle_some(&mut self) -> Result<bool, Refused> {
        let shelf = self.shelf()?;
        if self.new.len() <= GROUP || !self.files.steps.is_ours(shelf.disk()) {
            return Ok(false);
        }
        let folder = self.files.roots.ask(&self.path, false)?;
        let relative = self.relative()?;
        let mut made = Made::default();
        while !made.is_group()
            && let Some(new) = self.new.get_mut(self.looked)
        {
            self.looked += 1;
            let place = place_of(&folder, &relative, new).map(|p| p.1);
            let Some(place) = place.ok().filter(|p| shelf.reaches(&p.folder)) else {
                self.looked = self.new.len(); // `place` finds out more. What is marked is synced below
                break;
            };
            if place.look().is_ok() {
                let own = |e| fault(&new.name, e);
                let file = shelf.folder().same_file(&new.hidden, new.number, new.size);
                let owner = place.folder.owner().map_err(own)?;
                owner.give(&file.map_err(own)?, 0o644);
                made.file(&new.hidden, new.number);
                new.safe = true; // an error below ends the upload
            }
        }
        if made.is_empty() {
            return Ok(false); // nothing to lose, and nobody waits for the disk
        }
        self.files
            .steps
            .settle(shelf.batch(), shelf.folder(), steps::New::Each(&made))?;
        Ok(self.looked < self.new.len())
    }

    /// All is there: each file gets its place. An error before the first rename: none does. After it:
    /// some have it, and each name has its old file or the new one, whole. An error while new names are
    /// made takes them back: old files come after them.
    fn place(&mut self) -> Result<Placed, Refused> {
        let Some(first) = self.new.first() else {
            return Ok(Placed::Names(Vec::new()));
        };
        let folder = self.files.roots.ask(&self.path, false)?;
        let relative = self.relative()?;
        // all go to one folder: a form has one relative path
        let first = match place_of(&folder, &relative, first) {
            // a link leads to a drive where we have no place: so to another disk than the shelf
            Err(_) if missed().is_some() => return Ok(Placed::Elsewhere),
            first => first?,
        };
        let shelf = self.shelf()?;
        if !shelf.reaches(&first.1.folder) {
            return Ok(Placed::Elsewhere);
        }
        let mut made = Vec::new();
        let mut names = Vec::new();
        let done = self
            .targets(&folder, relative, first, &mut made, &mut names)
            .and_then(|targets| self.put(&targets));
        if done.is_err() {
            made.iter_mut()
                .rev()
                .for_each(super::place::Made::take_back);
        }
        shelf.clear(); // what did not come, or came twice: gone before the drive can be
        let safe = self.files.steps.land(shelf.folder());
        done.and(safe)?;
        self.new.clear(); // closes the last file here: else the server makes a thread for that
        Ok(Placed::Names(names))
    }

    /// Before the first byte is read again: what the disk did not take would come back as zeros. A drive
    /// tells it only in a sync.
    fn read_back(&mut self) -> Result<(), Refused> {
        let (steps, shelf) = (&self.files.steps, self.shelf()?);
        match steps.drive(shelf.folder()) {
            Some(_) => steps.settle(shelf.batch(), shelf.folder(), steps::New::All),
            None => shelf.batch().written(),
        }
    }

    /// Makes a shelf on the disk that they go to.
    fn go_there(&mut self) -> Result<(), Refused> {
        passed();
        let folder = self.files.roots.ask(&self.path, false)?;
        let Some(first) = self.new.first() else {
            return Err(changed());
        };
        let place = place_of(&folder, &self.relative()?, first)?.1;
        let size = self.new.iter().map(|n| n.size).sum();
        self.files.steps.room(&place.folder, size)?;
        let there = Arc::new(Shelf::for_target(&self.files, &place.folder, passed())?);
        let new = std::mem::take(&mut self.new);
        self.looked = 0;
        // the turn is that of the other disk from now on
        self.old = self.shelf.replace(there.clone());
        self.moving = Some(Moving {
            shelf: there,
            left: new.into_iter(),
            now: None,
            done: Vec::new(),
        });
        Ok(())
    }

    /// The next bytes. None: all are there.
    fn fetch(&mut self) -> Result<Option<Vec<u8>>, Refused> {
        let (Some(moving), Some(old)) = (&mut self.moving, &self.old) else {
            return Err(changed());
        };
        if moving.now.is_none() {
            let Some(new) = moving.left.next() else {
                self.new = std::mem::take(&mut moving.done);
                self.moving = None;
                return Ok(None);
            };
            let from = old.folder().same_file(&new.hidden, new.number, new.size);
            let from = from.map_err(|e| fault(&new.name, e))?;
            let size = new.size;
            moving.now = Some((new, from.into(), None, size));
        }
        let mut data = Vec::new();
        if let Some((new, from, _, left)) = &mut moving.now {
            let want = MOVED.min(*left);
            let got = (&**from).take(want).read_to_end(&mut data);
            if got.ok() != Some(want as usize) {
                return Err(fault(&new.name, Errno::IO));
            }
            *left -= want;
        }
        Ok(Some(data))
    }

    fn store(&mut self, data: Vec<u8>) -> Result<(), Refused> {
        let Some(moving) = &mut self.moving else {
            return Err(changed());
        };
        let Some((mut new, from, to, left)) = moving.now.take() else {
            return Err(changed());
        };
        let to = match to {
            Some(to) => to,
            None => {
                self.files
                    .steps
                    .one_more(&new.name, moving.shelf.folder())?;
                new.hidden = moving.shelf.name();
                let to = moving.shelf.folder().new_file(&new.hidden);
                to.map_err(|e| fault(&new.name, e))?.into()
            }
        };
        let (steps, batch) = (&self.files.steps, moving.shelf.batch());
        steps.write(batch, &new.name, &to, &data)?;
        if left == 0 {
            steps.whole(batch, &new.name, &to)?;
            keep(&mut moving.done, New::of(new.name, new.hidden, to)?);
        } else {
            moving.now = Some((new, from, Some(to), left));
        }
        Ok(())
    }

    /// `first`: where the first one goes, found just now.
    fn targets<'a>(
        &self,
        folder: &Asked<'a>,
        relative: Option<OsString>,
        first: (Asked<'a>, Place),
        made: &mut Vec<super::place::Made>,
        names: &mut Vec<OsString>,
    ) -> Result<Vec<Target>, Refused> {
        let mut targets = Vec::new();
        // most have the same folder: opened once
        let mut last: Option<(PathBuf, Rc<Folder>, Owner)> = None;
        let shelf = self.shelf()?;
        let mut last_of: HashMap<PathBuf, usize> = HashMap::new();
        let mut replaced = HashSet::new();
        let mut first = Some(first);
        for new in &self.new {
            let found = first.take();
            let (asked, place) = found.map_or_else(|| place_of(folder, &relative, new), Ok)?;
            let own = |e| not_allowed(asked.name(), e);
            let at = place.real.parent().unwrap_or(&place.real);
            let (folder, owner) = match &last {
                Some((path, folder, owner)) if path == at => (folder.clone(), *owner),
                _ => {
                    let now = place.make_folders(shelf.folder()).map_err(own)?;
                    let sys = |e| own(fault(asked.name(), e));
                    let folder = Rc::new(now.folder().again().map_err(sys)?);
                    made.push(now);
                    let owner = folder.owner().map_err(sys)?;
                    last = Some((at.into(), folder.clone(), owner));
                    (folder, owner)
                }
            };
            let again = last_of.get(&place.real).copied();
            let there = match folder.look(&place.name) {
                Err(Errno::NOENT) => false,
                Err(e) => return Err(own(fault(asked.name(), e))),
                Ok(s) if kind(&s) == Kind::Folder => {
                    return Err(fault(asked.name(), Errno::ISDIR));
                }
                // one file with two names. Not a hard link: those are two for a rename
                Ok(s) if again.is_none() && !replaced.insert(s.st_ino) && s.st_nlink == 1 => {
                    return Err(taken(&place.name));
                }
                Ok(_) => true,
            };
            if !shelf.reaches(&folder) {
                return Err(changed());
            }
            let file = shelf.folder().same_file(&new.hidden, new.number, new.size);
            let file = file.map_err(|e| fault(&new.name, e))?;
            owner.give(&file, 0o644);
            let target = Target {
                only: new
                    .open
                    .as_ref()
                    .filter(|_| self.new.len() == 1)
                    .and_then(|f| f.try_clone().ok()),
                hidden: new.hidden.clone(),
                number: new.number,
                size: new.size,
                folder,
                name: place.name,
                there,
                safe: new.safe,
            };
            // the same name again: the last one counts
            match again {
                Some(n) => targets[n] = target,
                None => {
                    last_of.insert(place.real, targets.len());
                    targets.push(target);
                }
            }
            names.push(asked.name().to_owned());
        }
        Ok(targets)
    }

    /// Power cut after a rename: the old file or the new one, never an empty one. New files have
    /// nothing to lose, and a sync costs time: only when some replace something.
    ///
    /// What can be lost: the disk of /data fails for new files when none of them has a full part. We do not
    /// wait for those, so the answer is 200, the file has zeros, and the log has the error.
    fn put(&self, targets: &[Target]) -> Result<(), Refused> {
        let (steps, shelf) = (&self.files.steps, self.shelf()?);
        let from = shelf.folder();
        let mut old = targets.iter().filter(|t| t.there && !t.safe).peekable();
        while old.peek().is_some() {
            let mut made = Made::default();
            let group = old.by_ref().take(GROUP);
            group.for_each(|t| made.file(&t.hidden, t.number));
            let only = targets.first().and_then(|t| t.only.as_ref());
            let new = only.map_or(steps::New::Each(&made), steps::New::One);
            steps.settle(shelf.batch(), from, new)?;
        }
        shelf.batch().good_if_big()?; // of new files too
        let new: Vec<_> = targets.iter().filter(|t| !t.there).collect();
        for (n, t) in new.iter().enumerate() {
            let done = rename_new(from, &t.hidden, &t.folder, &t.name);
            done.map_err(|e| {
                new[..n].iter().rev().for_each(|t| take_back(&shelf, t));
                match e {
                    Errno::EXIST => taken(&t.name),
                    e => fault(&t.name, e),
                }
            })?;
        }
        new.iter().for_each(|t| shelf.placed(&t.hidden));
        for t in targets.iter().filter(|t| t.there) {
            let own = |e| fault(&t.name, e);
            let on_drive = steps.drive(&t.folder).is_some();
            let file = on_drive.then(|| from.open_new(&t.hidden)).transpose();
            let file = file.map_err(own)?;
            rename_over(from, &t.hidden, &t.folder, &t.name).map_err(own)?;
            shelf.placed(&t.hidden);
            if let Some(file) = file {
                steps.moved(&t.folder, &file)?;
            }
        }
        Ok(())
    }

    /// One disk after the other, each in its own turn. The one of /data first: the other can hang.
    async fn clear(self) {
        if let Some(old) = self.old {
            clear(&self.files, old, ()).await;
        }
        if let Some(shelf) = self.shelf {
            clear(&self.files, shelf, (self.file, self.moving, self.new)).await;
        }
    }
}

/// A new file goes back to the shelf, which removes it. If the name has another file by now, that one
/// gets its name again.
fn take_back(shelf: &Shelf, t: &Target) {
    let on = shelf.folder();
    let mut done = rename_new(&t.folder, &t.name, on, &t.hidden);
    if done.is_ok() && on.same_file(&t.hidden, t.number, t.size).is_err() {
        done = give_back(shelf, t);
    }
    if let Err(e) = done
        && e != Errno::NOENT
    {
        let (name, hidden) = (shown(&t.name), shown(&t.hidden));
        log::line(&format!(
            "cannot take back {name} ({hidden}): {}",
            reason(e)
        ));
    }
}

/// Not ours: never removed, and it replaces nothing. If its name is taken it stays on the shelf.
fn give_back(shelf: &Shelf, t: &Target) -> Result<(), Errno> {
    shelf.placed(&t.hidden);
    rename_new(shelf.folder(), &t.hidden, &t.folder, &t.name)
}

impl New {
    fn of(name: OsString, hidden: OsString, file: Opened) -> Result<New, Refused> {
        let found = file.metadata().map_err(|_| fault(&name, Errno::IO))?;
        Ok(New {
            name,
            hidden,
            number: found.ino(),
            size: found.len(),
            safe: false,
            open: Some(file),
        })
    }
}

fn keep(all: &mut Vec<New>, new: New) {
    if let Some(last) = all.last_mut() {
        last.open = None;
    }
    all.push(new);
}

/// Where a file of the form goes.
fn place_of<'a>(
    folder: &Asked<'a>,
    relative: &Option<OsString>,
    new: &New,
) -> Result<(Asked<'a>, Place), Refused> {
    let below = match relative {
        Some(path) => path.clone(),
        None => base(&new.name).ok_or_else(|| failed("invalid filename"))?,
    };
    let asked = folder.below(&below).map_err(|e| not_allowed(&below, e))?;
    let place = asked.to_make().map_err(|e| not_allowed(asked.name(), e))?;
    Ok((asked, place))
}

#[cfg(test)]
mod tests;
