//! Sends an open file as Go's http.ServeContent: a range, dates, and the type by its name. More than one
//! range: the whole file, a server may do that.

use crate::clock;
use crate::files::drives::{Drives, Names, work_on};
use crate::web::Refused;
use axum::body::{Body, Bytes, HttpBody};
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderName, IF_MATCH,
    IF_MODIFIED_SINCE, IF_NONE_MATCH, IF_RANGE, IF_UNMODIFIED_SINCE, LAST_MODIFIED, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use hyper::body::Frame;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Read at once. One waits for the network, no more.
const PIECE: u64 = 512 << 10;

/// A plain file, looked at. Make it with a place on its drive.
pub struct Opened {
    file: Arc<File>,
    size: u64,
    /// Whole seconds. None: before 1970.
    modified: Option<u64>,
    kind: &'static str,
}

impl Opened {
    pub fn new(file: File, name: &[u8]) -> io::Result<Opened> {
        let about = file.metadata()?;
        let modified = about.modified()?.duration_since(UNIX_EPOCH);
        let kind = match by_name(name) {
            Some(kind) => kind,
            None => {
                let mut head = [0; 512];
                let n = file.read_at(&mut head, 0)?;
                by_bytes(&head[..n])
            }
        };
        Ok(Opened {
            file: Arc::new(file),
            size: about.len(),
            modified: modified.ok().map(|d| d.as_secs()).filter(|s| *s > 0),
            kind,
        })
    }

    /// `drives`, `names`: where it is, for each read.
    pub fn answer(
        self,
        method: &Method,
        asked: &HeaderMap,
        drives: Drives,
        names: Names,
    ) -> Response {
        let mut headers = HeaderMap::new();
        if let Some(at) = self.modified {
            headers.insert(LAST_MODIFIED, value(date(at)));
        }
        let refused = |status: StatusCode, headers| (status, headers).into_response();
        match self.condition(method, asked) {
            Some(status) => return refused(status, headers),
            None => _ = headers.insert(CONTENT_TYPE, HeaderValue::from_static(self.kind)),
        }
        let range = text(asked, RANGE).filter(|_| self.same_as_asked(asked));
        let (from, len, status) = match range.map_or(Ok(None), |r| range_of(r, self.size)) {
            Ok(None) => (0, self.size, StatusCode::OK),
            Ok(Some((from, len))) => {
                let which = format!("bytes {from}-{}/{}", from + len - 1, self.size);
                headers.insert(CONTENT_RANGE, value(which));
                (from, len, StatusCode::PARTIAL_CONTENT)
            }
            Err(why) => {
                let mut no = Refused::new(StatusCode::RANGE_NOT_SATISFIABLE, why).into_response();
                if why == NO_OVERLAP {
                    let all = value(format!("bytes */{}", self.size));
                    no.headers_mut().insert(CONTENT_RANGE, all);
                }
                return no;
            }
        };
        headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        headers.insert(CONTENT_LENGTH, len.into());
        let body = Pieces {
            file: self.file,
            at: from,
            left: len,
            reads: None,
            drives,
            names: Arc::new(names),
        };
        let body = if method == Method::HEAD {
            Body::empty()
        } else {
            Body::new(body)
        };
        (status, headers, body).into_response()
    }

    /// No ETag: we have none.
    fn condition(&self, method: &Method, asked: &HeaderMap) -> Option<StatusCode> {
        let date = |name| text(asked, name).and_then(read_date).zip(self.modified);
        let failed = match text(asked, IF_MATCH) {
            Some(tags) => tags.trim() != "*",
            None => date(IF_UNMODIFIED_SINCE).is_some_and(|(asked, ours)| ours > asked),
        };
        if failed {
            return Some(StatusCode::PRECONDITION_FAILED);
        }
        let reads = [Method::GET, Method::HEAD].contains(method);
        let same = match text(asked, IF_NONE_MATCH) {
            Some(tags) => tags.trim() == "*",
            None => reads && date(IF_MODIFIED_SINCE).is_some_and(|(asked, ours)| ours <= asked),
        };
        same.then_some(match reads {
            true => StatusCode::NOT_MODIFIED,
            false => StatusCode::PRECONDITION_FAILED,
        })
    }

    /// Else a part of a newer file would come to the start of an old one.
    fn same_as_asked(&self, asked: &HeaderMap) -> bool {
        let asked = text(asked, IF_RANGE);
        asked.is_none_or(|asked| read_date(asked).is_some_and(|asked| Some(asked) == self.modified))
    }
}

fn text(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let text = headers.get(name)?.to_str().ok()?;
    (!text.is_empty()).then_some(text)
}

fn value(text: String) -> HeaderValue {
    HeaderValue::from_str(&text).unwrap_or(HeaderValue::from_static(""))
}

const NO_OVERLAP: &str = "invalid range: failed to overlap";
const INVALID: &str = "invalid range";

/// Start and length. None: all of it.
fn range_of(text: &str, size: u64) -> Result<Option<(u64, u64)>, &'static str> {
    let list = text.strip_prefix("bytes=").ok_or(INVALID)?;
    let number = |text: &str| match text.bytes().all(|b| b.is_ascii_digit()) {
        true => text.parse::<u64>().map_err(|_| INVALID),
        false => Err(INVALID),
    };
    let (mut found, mut beyond) = (Vec::new(), false);
    for one in list.split(',').map(str::trim).filter(|one| !one.is_empty()) {
        let (from, to) = one.split_once('-').ok_or(INVALID)?;
        let (from, to) = (from.trim(), to.trim());
        if from.is_empty() {
            let last = number(to).and_then(|n| if to.is_empty() { Err(INVALID) } else { Ok(n) })?;
            let last = last.min(size);
            found.push((size - last, last));
            continue;
        }
        let from = number(from)?;
        if from >= size {
            beyond = true;
            continue;
        }
        let to = if to.is_empty() {
            size - 1
        } else {
            number(to)?.min(size - 1)
        };
        if from > to {
            return Err(INVALID);
        }
        found.push((from, to - from + 1));
    }
    match found[..] {
        // an empty file: some programs ask so for all of it
        [] if beyond && size > 0 => Err(NO_OVERLAP),
        [(_, 0)] if size > 0 => Err(NO_OVERLAP),
        [one] if size > 0 => Ok(Some(one)),
        _ => Ok(None),
    }
}

type Reads = Pin<Box<dyn Future<Output = Result<Vec<u8>, Refused>> + Send>>;

/// An error breaks the connection: a file that is not whole must not look whole.
struct Pieces {
    file: Arc<File>,
    at: u64,
    left: u64,
    reads: Option<Reads>,
    drives: Drives,
    names: Arc<Names>,
}

impl HttpBody for Pieces {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        if self.left == 0 {
            return Poll::Ready(None);
        }
        let (file, at, size) = (self.file.clone(), self.at, self.left.min(PIECE));
        let (drives, names) = (self.drives.clone(), self.names.clone());
        let reads = self.reads.get_or_insert_with(|| {
            Box::pin(async move {
                let read = move || {
                    let mut piece = vec![0; size as usize];
                    let read = file.read_exact_at(&mut piece, at).map(|()| piece);
                    read.map_err(|e| super::wrong(e.to_string()))
                };
                work_on(&drives, &names, read).await
            })
        });
        let read = ready!(reads.as_mut().poll(cx));
        self.reads = None;
        Poll::Ready(Some(match read {
            Ok(piece) => {
                self.at += size;
                self.left -= size;
                Ok(Frame::data(piece.into()))
            }
            Err(e) => {
                self.left = 0;
                crate::log::line(&format!("download breaks off: {}", e.text));
                Err(io::Error::other(e.text))
            }
        }))
    }
}

// ── dates ──────────────────────────────────────────────────────────────────

const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Fri, 25 Dec 2026 00:23:49 GMT
fn date(secs: u64) -> String {
    let [y, mo, d, h, m, s] = clock::date(secs);
    let (day, month) = (DAYS[(secs / 86400 % 7) as usize], MONTHS[mo as usize - 1]);
    format!("{day}, {d:02} {month} {y:04} {h:02}:{m:02}:{s:02} GMT")
}

/// Only this form. Others: as if there were none.
fn read_date(text: &str) -> Option<u64> {
    let [_, day, month, year, time, "GMT"] = text.split(' ').collect::<Vec<_>>()[..] else {
        return None;
    };
    let month = MONTHS.iter().position(|m| *m == month)? + 1;
    let at: SystemTime = clock::read(&format!("{year}-{month:02}-{day}T{time}Z"))?;
    let since: Duration = at.duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_secs())
}

// ── types, as Go says them ─────────────────────────────────────────────────

fn by_name(name: &[u8]) -> Option<&'static str> {
    let at = name.iter().rposition(|b| *b == b'.')?;
    Some(match &*name[at + 1..].to_ascii_lowercase() {
        b"avif" => "image/avif",
        b"bmp" => "image/bmp",
        b"css" => "text/css; charset=utf-8",
        b"csv" => "text/csv; charset=utf-8",
        b"flac" => "audio/flac",
        b"gif" => "image/gif",
        b"gz" => "application/gzip",
        b"htm" | b"html" => "text/html; charset=utf-8",
        b"ico" => "image/vnd.microsoft.icon",
        b"jpeg" | b"jpg" => "image/jpeg",
        b"js" | b"mjs" => "text/javascript; charset=utf-8",
        b"json" => "application/json",
        b"m4a" => "audio/mp4",
        b"mp3" => "audio/mpeg",
        b"mp4" => "video/mp4",
        b"oga" | b"ogg" | b"opus" => "audio/ogg",
        b"pdf" => "application/pdf",
        b"png" => "image/png",
        b"svg" => "image/svg+xml",
        b"tif" | b"tiff" => "image/tiff",
        b"text" | b"txt" => "text/plain; charset=utf-8",
        b"wasm" => "application/wasm",
        b"wav" => "audio/wav",
        b"webm" => "video/webm",
        b"webp" => "image/webp",
        b"xml" => "text/xml; charset=utf-8",
        b"zip" => "application/zip",
        _ => return None,
    })
}

/// Of what Push has: sets are gzip, bundles ZIP.
fn by_bytes(head: &[u8]) -> &'static str {
    let binary = |b: &u8| matches!(b, 0..=8 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f);
    match head {
        [0x1f, 0x8b, 0x08, ..] => "application/x-gzip",
        [b'P', b'K', 3, 4, ..] => "application/zip",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'A',
            b'V',
            b'E',
            ..,
        ] => "audio/wave",
        [
            b'F',
            b'O',
            b'R',
            b'M',
            _,
            _,
            _,
            _,
            b'A',
            b'I',
            b'F',
            b'F',
            ..,
        ] => "audio/aiff",
        _ if head.iter().any(binary) => "application/octet-stream",
        _ => "text/plain; charset=utf-8",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::part::Part;
    use axum::Router;
    use axum::http::Request;
    use axum::routing::any;

    #[test]
    fn dates() {
        for (secs, text) in [
            (0, "Thu, 01 Jan 1970 00:00:00 GMT"),
            (784_111_777, "Sun, 06 Nov 1994 08:49:37 GMT"),
            (1_798_158_229, "Fri, 25 Dec 2026 00:23:49 GMT"),
        ] {
            assert_eq!(date(secs), text);
            assert_eq!(read_date(text), Some(secs));
        }
        assert_eq!(read_date("Sunday, 06-Nov-94 08:49:37 GMT"), None);
    }

    #[test]
    fn ranges() {
        for (text, want) in [
            ("bytes=0-4", Ok(Some((0, 5)))),
            ("bytes=2-", Ok(Some((2, 8)))),
            ("bytes=-3", Ok(Some((7, 3)))),
            ("bytes=-30", Ok(Some((0, 10)))),
            ("bytes=5-1000", Ok(Some((5, 5)))),
            ("bytes=0-0,-2", Ok(None)),
            ("bytes=", Ok(None)),
            ("bytes=10-", Err(NO_OVERLAP)),
            ("bytes=5-4", Err(INVALID)),
            ("bytes=-", Err(INVALID)),
            ("bytes=a-", Err(INVALID)),
            ("lines=1-2", Err(INVALID)),
        ] {
            assert_eq!(range_of(text, 10), want, "{text}");
        }
        assert_eq!(range_of("bytes=0-", 0), Ok(None));
    }

    fn ask(name: &str, headers: &[(&str, &str)]) -> axum::http::Response<Bytes> {
        let part = Part::new();
        let path = part.folder.0.join(name);
        std::fs::write(&path, "0123456789").unwrap();
        let file = File::options().read(true).write(true).open(&path).unwrap();
        let at = UNIX_EPOCH + Duration::from_millis(784_111_777_500);
        file.set_modified(at).unwrap();
        let name = name.to_owned();
        let router = Router::new().fallback(any(async move |request: Request<Body>| {
            let open = Opened::new(File::open(&path).unwrap(), name.as_bytes()).unwrap();
            let (drives, names) = (Drives::default(), Names::default());
            open.answer(request.method(), request.headers(), drives, names)
        }));
        let mut request = Request::builder().uri("/");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        Part::ask(router, request.body(Body::empty()).unwrap())
    }

    #[test]
    fn a_file_goes_out_whole_in_part_or_not() {
        let at = "Sun, 06 Nov 1994 08:49:37 GMT";
        let old = "Sun, 06 Nov 1994 08:49:36 GMT";
        let whole = ask("a.wav", &[]);
        assert_eq!(
            (whole.status(), &whole.body()[..]),
            (StatusCode::OK, &b"0123456789"[..])
        );
        assert_eq!(whole.headers()["content-type"], "audio/wav");
        assert_eq!(whole.headers()["content-length"], "10");
        assert_eq!(whole.headers()["last-modified"], at);
        let part = ask("a", &[("range", "bytes=2-4")]);
        assert_eq!(
            (part.status().as_u16(), &part.body()[..]),
            (206, &b"234"[..])
        );
        assert_eq!(part.headers()["content-range"], "bytes 2-4/10");
        assert_eq!(part.headers()["content-type"], "text/plain; charset=utf-8");
        let status = |headers: &[_]| ask("a", headers).status().as_u16();
        assert_eq!(status(&[("range", "bytes=2-4"), ("if-range", at)]), 206);
        assert_eq!(status(&[("range", "bytes=2-4"), ("if-range", old)]), 200);
        assert_eq!(
            status(&[("range", "bytes=2-4"), ("if-range", "\"tag\"")]),
            200
        );
        assert_eq!(status(&[("range", "bytes=99-")]), 416);
        assert_eq!(status(&[("if-modified-since", at)]), 304);
        assert_eq!(status(&[("if-modified-since", old)]), 200);
        assert_eq!(status(&[("if-unmodified-since", old)]), 412);
        assert_eq!(
            status(&[("if-none-match", "\"x\""), ("if-modified-since", at)]),
            200
        );
    }
}
