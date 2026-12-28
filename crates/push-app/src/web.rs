//! The web page of an add-on. Each request goes to [`App::web`](crate::App::web), in the one thread of the add-on.
//!
//! Anyone in the network can ask, as with Push Manager. But a page of another site in the user's browser cannot change
//! anything or read an answer, also not with a name of its own that leads to the Push. Each connection has a limit in time and size, and there are only so many: a strange client costs no more than that.

use crate::http::read_line;
use crate::names;
use serde_json::Value;
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// All of the request, and all of the answer.
const TIME: Duration = Duration::from_secs(20);
const BODY: usize = 4 << 20;
const HEAD: usize = 100; // lines, 8 kB each
const CONNECTIONS: usize = 24;
/// Pages that listen, of these.
const PAGES: usize = 12;
/// What a page may be behind. Then its connection ends: the browser makes a new one, and the page asks for all again.
const BEHIND: usize = 64;
/// A line while nothing happens: else nobody sees that a page is gone, and a few reloads take all places.
const SIGN: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// `GET`, `POST`, ...
    pub method: String,
    /// Without what is behind "?".
    pub path: String,
    /// Behind "?", as it came.
    pub query: String,
    pub body: Vec<u8>,
}

impl Request {
    /// Null: no JSON.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    /// Content-Type.
    pub kind: &'static str,
    pub body: Vec<u8>,
}

impl Answer {
    /// For example `Answer::page(include_str!("page.html"))`.
    pub fn page(html: &str) -> Self {
        Self {
            status: 200,
            kind: "text/html; charset=utf-8",
            body: html.into(),
        }
    }

    pub fn json(v: &Value) -> Self {
        Self {
            status: 200,
            kind: "application/json",
            body: v.to_string().into(),
        }
    }

    /// Also for errors.
    pub fn text(status: u16, text: &str) -> Self {
        Self {
            status,
            kind: "text/plain; charset=utf-8",
            body: text.into(),
        }
    }

    pub fn not_found() -> Self {
        Self::text(404, "not found")
    }
}

/// The pages that listen at `/events`.
#[derive(Clone, Default)]
pub(crate) struct Pages(Arc<Mutex<Vec<SyncSender<Arc<str>>>>>);

impl Pages {
    /// Never waits.
    pub fn send(&self, v: &Value) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.is_empty() {
            return;
        }
        let line: Arc<str> = format!("data: {v}\n\n").into();
        all.retain(|page| page.try_send(line.clone()).is_ok());
    }

    /// None: there are too many.
    fn join(&self) -> Option<Receiver<Arc<str>>> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // one that is gone is only seen when something is sent
        all.retain(|page| !matches!(page.try_send("".into()), Err(TrySendError::Disconnected(_))));
        let (tx, rx) = sync_channel(BEHIND);
        (all.len() < PAGES).then(|| all.push(tx))?;
        Some(rx)
    }
}

/// Asks the add-on. None: it does not answer.
pub(crate) trait Ask: Fn(Request) -> Option<Answer> + Send + Sync + 'static {}
impl<F: Fn(Request) -> Option<Answer> + Send + Sync + 'static> Ask for F {}

/// Never ends. After a restart the old program can still have the port for a moment.
pub(crate) fn run(port: u16, pages: &Pages, ask: impl Ask) {
    let mut said = false;
    let listener = loop {
        let both = TcpListener::bind((Ipv6Addr::UNSPECIFIED, port));
        match both.or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))) {
            Ok(l) => break l,
            Err(e) => {
                if !std::mem::replace(&mut said, true) {
                    eprintln!("web page: port {port}: {e}");
                }
                thread::sleep(Duration::from_secs(1));
            }
        }
    };
    serve(&listener, pages, ask, TIME);
}

pub(crate) fn serve(listener: &TcpListener, pages: &Pages, ask: impl Ask, time: Duration) {
    let (ask, open) = (Arc::new(ask), Arc::new(AtomicUsize::new(0)));
    for s in listener.incoming() {
        let Ok(s) = s else {
            thread::sleep(Duration::from_millis(100)); // no files left: not at full speed
            continue;
        };
        if open.load(Relaxed) >= CONNECTIONS {
            continue; // closes it
        }
        open.fetch_add(1, Relaxed);
        let (ask, open, pages) = (ask.clone(), open.clone(), pages.clone());
        let one = thread::Builder::new().stack_size(256 << 10).spawn({
            let open = open.clone();
            move || {
                let _ = talk(&s, &pages, &*ask, time);
                open.fetch_sub(1, Relaxed);
            }
        });
        if one.is_err() {
            open.fetch_sub(1, Relaxed);
        }
    }
}

/// All of it until `end`, not each part of it: else one byte a second holds it for hours.
struct Limited<'a>(&'a TcpStream, Instant);

impl Limited<'_> {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}
impl Read for Limited<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.set_read_timeout(self.left()?)?;
        self.0.read(b)
    }
}
impl Write for Limited<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.set_write_timeout(self.left()?)?;
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One request for each connection.
fn talk(s: &TcpStream, pages: &Pages, ask: &impl Ask, time: Duration) -> io::Result<()> {
    let mut r = BufReader::new(Limited(s, Instant::now() + time));
    let got = read(&mut r).or_else(|e| match e.kind() {
        io::ErrorKind::InvalidData => Ok(Err(Answer::text(400, "bad request"))), // no text
        _ => Err(e),
    });
    let answer = match got? {
        Ok(q) if q.path == "/events" && q.method == "GET" => match pages.join() {
            Some(news) => return listen(s, &news, time),
            None => Answer::text(503, "too many pages are open"),
        },
        Ok(q) => {
            let head = q.method == "HEAD";
            let mut a = ask(q).unwrap_or_else(|| Answer::text(503, "no answer from the add-on"));
            if head {
                a.body.clear();
            }
            a
        }
        Err(no) => no,
    };
    let mut w = Limited(s, Instant::now() + time);
    let head = head(answer.status, answer.kind);
    w.write_all(format!("{head}Content-Length: {}\r\n\r\n", answer.body.len()).as_bytes())?;
    w.write_all(&answer.body)?;
    // What it still sends (a body that is too long): if we close with that unread, it can lose our answer
    s.shutdown(std::net::Shutdown::Write)?;
    let mut rest = Limited(s, Instant::now() + time.min(Duration::from_secs(1)));
    io::copy(&mut rest, &mut io::sink())?;
    Ok(())
}

fn head(status: u16, kind: &str) -> String {
    let word = match status {
        200..=299 => "OK",
        400..=499 => "Not OK",
        _ => "Error",
    };
    format!(
        "HTTP/1.1 {status} {word}\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n"
    )
}

/// Until the page is gone, or too far behind.
fn listen(s: &TcpStream, news: &Receiver<Arc<str>>, time: Duration) -> io::Result<()> {
    let put = |text: &str| Limited(s, Instant::now() + time).write_all(text.as_bytes());
    s.set_nodelay(true)?;
    put(&format!(
        "{}\r\n: hello\n\n",
        head(200, "text/event-stream")
    ))?;
    loop {
        match news.recv_timeout(SIGN) {
            Ok(line) => put(&line)?,
            Err(RecvTimeoutError::Timeout) => put(": ping\n\n")?,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// The inner error is an answer.
fn read(r: &mut BufReader<Limited>) -> io::Result<Result<Request, Answer>> {
    let no = |status, text: &str| Ok(Err(Answer::text(status, text)));
    let first = read_line(r)?;
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some("HTTP/1.1" | "HTTP/1.0"), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return no(400, "bad request");
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (mut length, mut chunks) = (0, false);
    let (mut host, mut origin, mut site) = (String::new(), None, String::new());
    let mut agent = String::new();
    for n in 0.. {
        let line = read_line(r)?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return no(400, "bad request");
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => match value.parse() {
                Ok(n) => length = n,
                Err(_) => return no(400, "bad request"),
            },
            "transfer-encoding" => chunks = true,
            "host" => host = value.into(),
            "user-agent" => agent = value.into(),
            "origin" => origin = Some(value.to_owned()),
            "sec-fetch-site" => site = value.into(),
            _ => {}
        }
        if n >= HEAD {
            return no(431, "too many headers");
        }
    }
    if names::foreign_name(&agent, &host) {
        return no(403, &names::refusal(names::port(&host)));
    }
    // /events: there are only a few places
    let reads = ["GET", "HEAD"].contains(&method) && path != "/events";
    if !reads && other_site(&host, origin.as_deref(), &site) {
        return no(403, "not from another site");
    }
    if chunks {
        return no(411, "say how long it is");
    }
    if length > BODY {
        return no(413, "too much");
    }
    // not all of it at once: only what really comes takes memory
    let mut body = vec![];
    if r.take(length as u64).read_to_end(&mut body)? < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Ok(Request {
        method: method.into(),
        path: path.into(),
        query: query.into(),
        body,
    }))
}

/// Did a page of another site make the browser ask? The same rule as Push Manager. Not asked for a GET: without
/// permission the other page cannot read the answer. No browser: no such headers.
fn other_site(host: &str, origin: Option<&str>, site: &str) -> bool {
    match (site, origin) {
        ("same-origin" | "none", _) | ("", None) => false,
        ("", Some(o)) => host.is_empty() || o.split_once("://").is_none_or(|(_, o)| o != host),
        _ => true,
    }
}

#[cfg(test)]
#[path = "web_tests.rs"]
mod tests;
