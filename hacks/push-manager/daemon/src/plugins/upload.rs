//! POST /api/plugins/add: files, a folder or an archive from the browser, to the disk as they come. A
//! form: the field "relativePath" before its file. Holds no thread while it waits for the network.

use super::add::new_upload;
use super::disk::Fault;
use super::store::Store;
use crate::files::form::{Form, Piece};
use crate::files::place::Folder;
use crate::files::steps::Batch;
use crate::log;
use crate::run::Stop;
use crate::web::{Refused, work};
use axum::body::{Body, Bytes, HttpBody};
use axum::http::StatusCode;
use rustix::io::Errno;
use std::ffi::OsString;
use std::fs::{File, Permissions};
use std::future::{Future, poll_fn};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::Duration;
use tokio::sync::{Notify, oneshot};
use tokio::time::{Instant, timeout_at};

/// Bytes of a path.
const PATH: usize = 8192;
/// Folders inside each other, with the file.
const PARTS: usize = 32;
const NAME: usize = 255;
/// Of the form, besides the files: room for what is around 20,000 of them.
const AROUND: u64 = 64 << 20;
/// Written at once.
const PIECE: usize = 256 << 10;
/// Between two reports.
const REPORT: Duration = Duration::from_millis(200);

/// Of one upload. `bytes`: never more than `Store::spare`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub bytes: u64,
    pub files: usize,
    /// without a byte
    pub silence: Duration,
    pub whole: Duration,
}

pub const LIMITS: Limits = Limits {
    bytes: u64::MAX,
    files: 20_000,
    silence: Duration::from_secs(60),
    whole: Duration::from_secs(6 * 60 * 60), // many GB over a slow Wi-Fi
};

/// What comes, and how far it may go.
pub struct Coming {
    pub body: Body,
    /// Content-Type
    pub kind: Vec<u8>,
    /// Content-Length. 0: not known
    pub size: u64,
    pub limits: Limits,
    pub stop: Stop,
    /// bytes so far, not often
    pub told: Box<dyn Fn(u64) + Send>,
}

fn no(status: StatusCode, text: impl Into<String>) -> Refused {
    Refused::new(status, text)
}

fn wrong(text: impl Into<String>) -> Refused {
    no(StatusCode::BAD_REQUEST, text)
}

fn cut_off(why: impl std::fmt::Display) -> Refused {
    wrong(format!("The upload was cut off: {why}"))
}

fn too_big(most: u64) -> Refused {
    let most = most as f64 / f64::from(1 << 30);
    let text = format!("There is not enough free space for this upload: {most:.1} GB at most now.");
    no(StatusCode::INSUFFICIENT_STORAGE, text)
}

fn not_stored(e: impl Into<Refused>) -> Refused {
    let e = e.into();
    no(
        e.status,
        format!("The files could not be stored: {}", e.text),
    )
}

/// Gives the folder, for `add::add`. An error leaves nothing.
pub async fn receive(store: Arc<Store>, mut coming: Coming) -> Result<PathBuf, Refused> {
    let end = Instant::now() + coming.limits.whole;
    let (own, limits, size) = (store.clone(), coming.limits, coming.size);
    let (folder, upload) = work(move || Upload::new(own, limits, size)).await?;
    coming.limits.bytes = upload.most;
    let mut upload = Some(upload);
    let done = store_all(&mut coming, end, &mut upload).await;
    let done = done.map_err(|e| match () {
        () if coming.stop.stopped() => {
            no(StatusCode::INTERNAL_SERVER_ERROR, "The job was stopped.")
        }
        () if Instant::now() >= end => no(StatusCode::REQUEST_TIMEOUT, "The upload took too long."),
        () => e,
    });
    let Err(e) = done else {
        return Ok(folder);
    };
    let clear = move || {
        let batch = upload.as_ref().map(|u| u.batch.clone());
        drop(upload);
        store.drop_folder(&folder);
        if let Some(batch) = batch {
            batch.forget();
        }
    };
    // a thread of its own: many GB must not stay because all places of `work` are taken
    let (over, wait) = oneshot::channel::<()>();
    let clear = move || {
        let _over = over; // also after a panic
        clear();
    };
    match thread::Builder::new().name("upload".into()).spawn(clear) {
        Ok(_) => _ = wait.await,
        Err(e) => log::line(&format!(
            "upload: what came stays until the next start: {e}"
        )),
    }
    Err(e)
}

/// `upload` is there again after each piece, but not after a panic.
async fn store_all(
    coming: &mut Coming,
    end: Instant,
    upload: &mut Option<Upload>,
) -> Result<(), Refused> {
    let form = Form::new(&coming.kind);
    let form = form.map_err(|e| wrong(format!("This is not an upload: {e}")));
    let mut form = form?.any_parts(); // the files have their own limit
    let stopped = Arc::new(Notify::new());
    let tell = stopped.clone();
    let _on = coming.stop.on(move || tell.notify_one());
    let mut stopped = pin!(stopped.notified());
    let (mut all, mut told, mut ended) = (0, Instant::now(), false);
    while !form.ended() {
        let (mut pieces, mut size) = (Vec::new(), 0);
        while size < PIECE && !ended && !form.ended() {
            let mut next = poll_fn(|cx| {
                if stopped.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Err(cut_off("stopped")));
                }
                Pin::new(&mut coming.body).poll_frame(cx).map(Ok)
            });
            // what is there already, else one work for each packet
            let frame = if size == 0 {
                let until = end.min(Instant::now() + coming.limits.silence);
                let late = |_| cut_off("no data came for too long");
                timeout_at(until, next).await.map_err(late)?
            } else {
                tokio::task::yield_now().await; // the connection reads only when we wait
                match Pin::new(&mut next).poll(&mut Context::from_waker(Waker::noop())) {
                    Poll::Ready(frame) => frame,
                    Poll::Pending => break,
                }
            };
            match frame? {
                None => {
                    ended = true;
                    form.end().map_err(cut_off)?;
                }
                Some(frame) => {
                    let data = frame.map_err(cut_off)?.into_data().unwrap_or_default();
                    size += data.len();
                    all += data.len() as u64;
                    if all > coming.limits.bytes.saturating_add(AROUND) {
                        return Err(too_big(coming.limits.bytes));
                    }
                    form.read(data, &mut pieces).map_err(cut_off)?;
                }
            }
            if Instant::now() >= end {
                return Err(cut_off("no time left"));
            }
        }
        if told.elapsed() >= REPORT {
            told = Instant::now();
            (coming.told)(all);
        }
        let mut now = upload.take().ok_or_else(|| cut_off("it is over"))?;
        let (now, done) = work(move || {
            let done = pieces.into_iter().try_for_each(|piece| now.take(piece));
            Ok((now, done))
        })
        .await?;
        *upload = Some(now);
        done?;
    }
    let Some(now) = upload.take() else {
        return Err(cut_off("it is over"));
    };
    if now.count == 0 {
        *upload = Some(now);
        return Err(wrong("There are no files in this upload."));
    }
    // the helper reads them back
    let written = work(move || now.batch.good_if_big().map_err(not_stored));
    written.await
}

struct Upload {
    store: Arc<Store>,
    batch: Batch,
    files: Folder,
    /// The folder of the last file, by its path.
    at: Option<(String, Folder)>,
    /// For the next file.
    path: Option<Vec<u8>>,
    /// The field that comes now. None in it: nobody wants it.
    field: Option<Option<Vec<u8>>>,
    file: Option<(OsString, File)>,
    /// Bytes, of the files.
    most: u64,
    left: u64,
    count: usize,
    most_files: usize,
}

impl Upload {
    /// `size`: as in `Coming`. Too much is refused before anything comes.
    fn new(store: Arc<Store>, limits: Limits, size: u64) -> Result<(PathBuf, Upload), Refused> {
        let full = |e| no(StatusCode::INSUFFICIENT_STORAGE, e);
        let (folder, files) = new_upload(&store).map_err(full)?;
        let most = store.spare().map_err(full).and_then(|spare| {
            let most = limits.bytes.min(spare);
            match size > most.saturating_add(AROUND) {
                true => Err(too_big(most)),
                false => Ok(most),
            }
        });
        let most = most.inspect_err(|_| store.drop_folder(&folder))?;
        let upload = Upload {
            batch: store.disk.steps().batch(),
            store,
            files,
            at: None,
            path: None,
            field: None,
            file: None,
            most,
            left: most,
            count: 0,
            most_files: limits.files,
        };
        Ok((folder, upload))
    }

    fn take(&mut self, piece: Piece) -> Result<(), Refused> {
        match piece {
            Piece::Field(name) => {
                self.field = Some((name == b"relativePath").then(Vec::new));
                Ok(())
            }
            Piece::File(name) => {
                let last = name.rsplit(|b| *b == b'/').next().unwrap_or_default();
                let path = self.path.take().unwrap_or_else(|| last.to_vec());
                self.begin(&path)
            }
            Piece::Data(data) => match (&mut self.field, &self.file) {
                (Some(Some(path)), _) => {
                    let room = (PATH + 1).saturating_sub(path.len());
                    path.extend(&data[..data.len().min(room)]);
                    Ok(())
                }
                (None, Some(_)) => self.store(&data),
                _ => Ok(()),
            },
            Piece::End => match self.field.take() {
                Some(Some(path)) if path.is_empty() || path.len() > PATH => {
                    Err(wrong("A file has a path that cannot be used."))
                }
                Some(path) => {
                    self.path = path.or(self.path.take());
                    Ok(())
                }
                None => self.whole(),
            },
        }
    }

    fn begin(&mut self, path: &[u8]) -> Result<(), Refused> {
        let bad = || {
            let text = format!("A file has a path that cannot be used: {}", quoted(path));
            wrong(text)
        };
        let path = std::str::from_utf8(path).ok().filter(|path| is_good(path));
        let path = path.ok_or_else(bad)?;
        self.count += 1;
        if self.count > self.most_files {
            let text = format!("Too many files: {} at most.", self.most_files);
            return Err(no(StatusCode::PAYLOAD_TOO_LARGE, text));
        }
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let twice = || {
            let text = "The same path is in the upload twice: ";
            wrong(format!("{text}{}", quoted(path.as_bytes())))
        };
        if self.at.as_ref().is_none_or(|(at, _)| at != folder) {
            self.at = Some((folder.into(), self.folder(folder, &twice)?));
        }
        let folder = self.at.as_ref().map_or(&self.files, |(_, folder)| folder);
        let file = folder.new_file(name.as_ref()).map_err(|e| match e {
            Errno::EXIST => twice(),
            e => not_stored(super::disk::fault(name.as_ref(), e)),
        })?;
        let steps = self.store.disk.steps();
        steps.one_more(name.as_ref(), &file).map_err(not_stored)?;
        self.file = Some((name.into(), file));
        Ok(())
    }

    /// Makes those that are not there.
    fn folder(&self, path: &str, twice: &dyn Fn() -> Refused) -> Result<Folder, Refused> {
        let again = self.files.again();
        let mut folder = again.map_err(|e| not_stored(super::disk::fault("files".as_ref(), e)))?;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            folder = match super::disk::enter(&folder, name) {
                Err(Fault::Gone(_)) => {
                    let new = self.store.disk.make_new(&folder, name.as_ref());
                    let new = new.map_err(not_stored)?;
                    let steps = self.store.disk.steps();
                    steps.one_more(name.as_ref(), &new).map_err(not_stored)?;
                    new
                }
                Err(Fault::Odd(_)) => return Err(twice()), // a file has this name
                folder => folder.map_err(not_stored)?,
            };
        }
        Ok(folder)
    }

    fn store(&mut self, data: &Bytes) -> Result<(), Refused> {
        let left = self.left.checked_sub(data.len() as u64);
        self.left = left.ok_or_else(|| too_big(self.most))?;
        let Some((name, file)) = &self.file else {
            return Ok(());
        };
        let steps = self.store.disk.steps();
        let written = steps.write(&self.batch, name, file, data);
        written.map_err(not_stored)
    }

    /// User ableton reads it, whatever our umask is.
    fn whole(&mut self) -> Result<(), Refused> {
        let Some((name, file)) = self.file.take() else {
            return Ok(());
        };
        let mode = file.set_permissions(Permissions::from_mode(0o644));
        mode.map_err(|e| not_stored(Fault::Failed(e.to_string())))?;
        let steps = self.store.disk.steps();
        steps.whole(&self.batch, &name, &file).map_err(not_stored)
    }
}

/// Relative, clean, plain names.
fn is_good(path: &str) -> bool {
    let name = |name: &str| !matches!(name, "" | "." | "..") && name.len() <= NAME;
    path.split('/').all(name)
        && path.split('/').count() <= PARTS
        && !path.contains(|c: char| c == '\\' || c.is_control())
}

/// The first 100 letters, for an error.
fn quoted(path: &[u8]) -> String {
    let path: String = String::from_utf8_lossy(path).chars().take(100).collect();
    format!("{path:?}")
}

impl From<Fault> for Refused {
    fn from(e: Fault) -> Refused {
        no(StatusCode::INTERNAL_SERVER_ERROR, String::from(e))
    }
}

#[cfg(test)]
mod tests;
