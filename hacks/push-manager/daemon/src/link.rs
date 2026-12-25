//! control link to Go: standard input, SOCK_SEQPACKET. one JSON object for each message, at most one
//! descriptor with it.

use crate::log;
use crate::presets;
use crate::run::{On, Stop};
use crate::update::{self, Bar};
use crate::web::{Refused, busy};
use axum::http::StatusCode;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::sockopt::{socket_domain, socket_type};
use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags,
    SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketType, recvmsg, sendmsg,
};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, ErrorKind, IoSlice, IoSliceMut, Read};
use std::mem::MaybeUninit;
use std::net::TcpStream;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// One message.
const MOST: usize = 64 << 10;
/// Until Go must have read something, when the link is full.
const FULL_WAIT: Duration = Duration::from_secs(1);

/// For Go's answer to `turn`.
const TURN_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// For Go to take a turn back when the link is full. After it we end: then the turn is free too.
const BACK_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
/// For the first byte of a download. Go connects, asks for the certificate and waits for the answer,
/// 30 s each, and says itself what went wrong.
const FIRST_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 100 });
/// For each byte after it.
const BYTE_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// For Go's word after the last byte.
const WORD_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// Clones are the same link.
#[derive(Clone)]
pub struct Link(Arc<Wire>);

struct Wire {
    socket: OwnedFd,
    files: AtomicU64,
    asked: Mutex<Asked>,
    /// something in `asked` is new
    heard: Condvar,
}

/// What we asked Go for. Turns and downloads share their numbers.
#[derive(Default)]
struct Asked {
    last: u64,
    over: bool, // no answer comes any more
    turns: HashMap<u64, Answer>,
    fetches: HashMap<u64, Answer>,
}

enum Answer {
    Waits,
    /// "" is yes, or: all went well
    Is(String),
    /// we ended the download, Go's word can still come
    Stopped,
    /// nobody waits for it any more
    TooLate,
}

/// What for. Go refuses all but `Recover` while it changes something itself.
#[allow(dead_code)] // plugins need it
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    Job,
    Change,
    Restart,
    Recover,
    /// An update of Push Hack: from the press until we end, or it has failed.
    Update,
    /// Hacks go off or on for a system update.
    Prepare,
}

/// A turn that Go gave us. Gives it back when dropped, also after a panic.
#[must_use]
pub struct Held {
    link: Link,
    n: u64,
}

/// Settings, fixed until the end. `quiet` changes: ask `App::quiet`.
#[allow(dead_code)] // slices need them
pub struct Hello {
    pub version: String,
    pub name: String,
    pub config_dir: PathBuf,
    pub roots: Vec<PathBuf>,
    pub show_hidden: bool,
    pub read_only: bool,
    pub max_upload_mb: u64,
    pub quiet: bool,
    pub files: PathBuf,
    pub media: PathBuf,
    /// Slices that we may begin by ourselves. Others can still belong to Go.
    pub owns: Vec<String>,
    /// None: a Go that does not know this slice.
    pub plugins: Option<Paths>,
    /// Of the slice "updates". None: a Go that does not know it.
    pub updates: Option<update::Paths>,
    /// Of the slice "presets". None: the same.
    pub presets: Option<presets::Paths>,
    /// Live's folder Remote Scripts, for the slice "live". None: the same.
    pub script: Option<PathBuf>,
    /// recipes.json, see `plugins::recipe`.
    pub recipes: Vec<Value>,
    /// Go's own, "A=b", to start Live with.
    pub environment: Vec<String>,
    /// Of our yabridge, see `winplugins`. "": this build has none.
    pub bridge_url: String,
    /// Another start of us, after the one before ended.
    pub again: bool,
    /// The one before had the buttons, and Go gave them back: Live's lights are missing.
    pub freed: bool,
}

/// Of the slice "plugins". All absolute.
#[allow(dead_code)] // plugins need them
#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    /// ours: state.json, tmp/, staged/
    pub dir: PathBuf,
    pub vst3: PathBuf,
    /// the User Library, all of it
    pub library: PathBuf,
    /// folder with "Live 12..." in it
    pub configs: PathBuf,
    /// Live's plugin database, the file
    pub database: PathBuf,
    /// plugin-folders.json
    pub folders: PathBuf,
    /// folder of settings.json, cache.json, configs.json
    pub racks: PathBuf,
    /// folder of Push Display
    pub push_display: PathBuf,
    /// Preferences.cfg.bak
    pub backup: PathBuf,
    /// live-stopped
    pub marker: PathBuf,
}

/// A WebSocket request, from its header and its address.
pub struct Asks {
    pub host: String,
    pub origin: String,
    pub key: String,
    pub token: String,
}

impl Asks {
    fn read(from: &Value) -> Option<Asks> {
        let text = |key: &str| from[key].as_str().map(String::from);
        Some(Asks {
            host: text("host")?,
            origin: text("origin")?,
            key: text("key")?,
            token: text("token")?,
        })
    }
}

/// After hello.
pub enum Message {
    Conn(UnixStream),
    Quiet(bool),
    /// a browser's own connection, before our answer to its WebSocket request
    Socket(Asks, TcpStream),
}

impl Link {
    /// Waits for hello.
    pub fn from_stdin() -> io::Result<(Link, Hello)> {
        let stdin = io::stdin();
        if socket_type(&stdin) != Ok(SocketType::SEQPACKET) {
            return Err(io::Error::other("only Push Manager starts this"));
        }
        let link = Link(Arc::new(Wire {
            socket: stdin.as_fd().try_clone_to_owned()?, // close-on-exec
            files: AtomicU64::new(0),
            asked: Mutex::default(),
            heard: Condvar::new(),
        }));
        // programs that we start must not get the link
        rustix::stdio::dup2_stdin(File::open("/dev/null")?)?;
        rustix::io::ioctl_fionbio(&link.0.socket, false)?;
        let mut space = vec![0; MOST];
        loop {
            let Some((key, value, with)) = link.receive(&mut space)? else {
                return Err(io::Error::other("closed before hello"));
            };
            if key == "hello" && with.is_empty() {
                let hello = Hello::read(&value)
                    .map_err(|field| io::Error::other(format!("hello: bad {field}")))?;
                return Ok((link, hello));
            }
            log::line(&format!("control link: {key} before hello, ignored"));
        }
    }

    /// Names of the slices that work here.
    pub fn ready(&self, slices: &[&str]) -> io::Result<()> {
        self.send(&json!({ "ready": slices }), None)
    }

    /// Gives Go an open file, to send it. The number goes into the header `Push-Part-File`.
    /// Can wait 1 s when Go does not read: call it from `web::work`.
    #[allow(dead_code)] // downloads need it
    pub fn hand_over(&self, file: &File) -> io::Result<u64> {
        let n = self.0.files.fetch_add(1, Ordering::Relaxed) + 1;
        self.send(&json!({ "file": n }), Some(file.as_fd()))?;
        Ok(n)
    }

    /// A connection for one HTTP request to Go's own routes.
    pub fn ask(&self) -> io::Result<UnixStream> {
        let (ours, go) = UnixStream::pair()?;
        self.send(&json!({ "ask": true }), Some(go.as_fd()))?;
        Ok(ours)
    }

    /// As if Go had closed it.
    pub fn close(&self) {
        let _ = rustix::net::shutdown(&self.0.socket, rustix::net::Shutdown::Both);
    }

    /// Each good message, until Go closes the link. Err: it broke.
    pub fn listen(&self, mut take: impl FnMut(Message)) -> io::Result<()> {
        let _over = Over(self);
        let mut space = vec![0; MOST];
        while let Some((key, value, mut with)) = self.receive(&mut space)? {
            let message = match (key.as_str(), &value, with.pop()) {
                ("conn", Value::Bool(true), Some(fd)) if with.is_empty() => {
                    stream(fd).map(|conn| Some(Message::Conn(conn)))
                }
                ("conn", _, _) => Err("not one connection with it"),
                ("socket", _, Some(fd)) if with.is_empty() => {
                    let asks = Asks::read(&value).ok_or("a field is missing");
                    asks.map(|asks| Some(Message::Socket(asks, fd.into())))
                }
                ("quiet", Value::Bool(on), None) => Ok(Some(Message::Quiet(*on))),
                ("turn", _, None) => self.turned(&value).map(|()| None),
                ("fetched", _, None) => self.fetched(&value).map(|()| None),
                _ => Err("not known"),
            };
            match message {
                Ok(message) => message.into_iter().for_each(&mut take),
                Err(why) => log::line(&format!("control link: {key} ignored: {why}")),
            }
        }
        Ok(())
    }

    /// Go still has the link. After false no new step begins.
    #[allow(dead_code)] // plugins need it
    pub fn open(&self) -> bool {
        !self.asked().over
    }

    /// Asks Go for the turn. Waits up to 5 s: call it from a thread. 409 with Go's text, 503 without
    /// an answer. Our own state comes first, see `Owner::begin`.
    #[allow(dead_code)] // plugins need it
    pub fn turn(&self, what: Turn) -> Result<Held, Refused> {
        let end = Instant::now() + TURN_WAIT;
        let n = {
            let mut asked = self.asked();
            asked.last += 1;
            let n = asked.last;
            asked.turns.insert(n, Answer::Waits);
            n
        };
        let what = match what {
            Turn::Job => "job",
            Turn::Change => "change",
            Turn::Restart => "restart",
            Turn::Recover => "recover",
            Turn::Update => "update",
            Turn::Prepare => "prepare",
        };
        if let Err(e) = self.send(&json!({ "turn": { "n": n, "do": what } }), None) {
            log::line(&format!("control link: turn: {e}"));
            self.asked().turns.remove(&n); // it was not sent
            return Err(busy());
        }
        let mut asked = self.wait(end, |asked| !matches!(asked.turns[&n], Answer::Waits));
        match asked.turns.remove(&n) {
            Some(Answer::Is(text)) if text.is_empty() => Ok(Held {
                link: self.clone(),
                n,
            }),
            Some(Answer::Is(text)) => Err(Refused::new(StatusCode::CONFLICT, text)),
            _ => {
                asked.turns.insert(n, Answer::TooLate);
                Err(busy())
            }
        }
    }

    /// Go downloads it, we read. `stop` ends it within a moment, also in the middle of a `read`.
    /// Read until 0 comes: only that says that Go had no trouble. Dropped: Go ends it too. Size and
    /// hash are not checked here.
    #[allow(dead_code)] // plugins need it
    pub fn fetch(&self, url: &str, size: u64, stop: &Stop) -> io::Result<Download> {
        let (ours, theirs) = UnixStream::pair()?;
        ours.set_read_timeout(Some(FIRST_WAIT))?;
        let (link, also_ours) = (self.clone(), ours.try_clone()?);
        let n = {
            let mut asked = self.asked();
            asked.last += 1;
            let n = asked.last;
            asked.fetches.insert(n, Answer::Waits);
            n
        };
        // never ask `stop` with `asked` locked: this goes the other way round
        let on = stop.on(move || {
            let _ = also_ours.shutdown(std::net::Shutdown::Both);
            if let Some(answer @ Answer::Waits) = link.asked().fetches.get_mut(&n) {
                *answer = Answer::Stopped;
            }
            link.0.heard.notify_all();
        });
        let download = Download {
            ours,
            began: false,
            whole: false,
            link: self.clone(),
            n,
            _on: on,
        };
        let ask = json!({ "fetch": { "n": n, "url": url, "size": size } });
        if let Err(e) = self.send(&ask, Some(theirs.as_fd())) {
            self.asked().fetches.remove(&n); // it was not sent
            return Err(e);
        }
        Ok(download)
    }

    /// Plugins that Live has loaded for the first time.
    #[allow(dead_code)] // plugins need it
    pub fn newest(&self, names: &[String]) {
        if let Err(e) = self.send(&json!({ "newest": names }), None) {
            log::line(&format!("control link: newest: {e}"));
        }
    }

    /// What the update bar on the Push's screen shows. Go draws.
    pub fn update(&self, bar: &Bar) -> io::Result<()> {
        let news = json!({
            "off": bar.off,
            "offer": bar.offer,
            "installer": bar.installer,
            "refused": bar.refused,
            "phase": bar.apply.phase,
            "version": bar.apply.version,
            "error": bar.apply.error,
        });
        self.send(&json!({ "update": news }), None)
    }

    /// A PIN on the Push's screen: lines, each with its size, for so many seconds. None: it goes away.
    /// Go draws.
    pub fn show(&self, lines: &[(&str, u8)], seconds: u64) -> io::Result<()> {
        let line = |(text, scale): &(&str, u8)| json!({ "text": text, "scale": scale });
        let lines: Vec<_> = lines.iter().map(line).collect();
        self.send(
            &json!({ "show": { "lines": lines, "seconds": seconds } }),
            None,
        )
    }

    fn asked(&self) -> MutexGuard<'_, Asked> {
        self.0.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Until `done`, `end`, or the end of the link.
    fn wait(&self, end: Instant, done: impl Fn(&Asked) -> bool) -> MutexGuard<'_, Asked> {
        let left = end.saturating_duration_since(Instant::now());
        let waits = |asked: &mut Asked| !asked.over && !done(asked);
        let all = self.0.heard.wait_timeout_while(self.asked(), left, waits);
        all.unwrap_or_else(PoisonError::into_inner).0
    }

    /// Go's answer to `turn`.
    fn turned(&self, answer: &Value) -> Result<(), &'static str> {
        let (n, refused) = said(answer, "refused")?;
        let mut asked = self.asked();
        match asked.turns.remove(&n) {
            Some(Answer::Waits) => {
                asked.turns.insert(n, Answer::Is(refused));
                self.0.heard.notify_all();
            }
            Some(Answer::TooLate) if refused.is_empty() => {
                drop(asked);
                let link = self.clone();
                // not here: this thread must go on reading
                let back = thread::Builder::new().spawn(move || link.give_back(n));
                if back.is_err() {
                    self.give_back(n);
                }
            }
            Some(Answer::TooLate) => {}
            Some(answer) => {
                asked.turns.insert(n, answer);
                return Err("answered twice");
            }
            None => return Err("number not known"),
        }
        Ok(())
    }

    /// Go's word about a download.
    fn fetched(&self, word: &Value) -> Result<(), &'static str> {
        let (n, error) = said(word, "error")?;
        let mut asked = self.asked();
        match asked.fetches.remove(&n) {
            Some(Answer::Waits) => {
                asked.fetches.insert(n, Answer::Is(error));
                self.0.heard.notify_all();
            }
            Some(Answer::Stopped) => _ = asked.fetches.insert(n, Answer::Is(STOPPED.into())),
            Some(Answer::TooLate) => {}
            Some(answer) => {
                asked.fetches.insert(n, answer);
                return Err("said twice");
            }
            None => return Err("number not known"),
        }
        Ok(())
    }

    /// A turn that Go never gets back blocks updates. So if Go does not take it, we end.
    fn give_back(&self, n: u64) {
        let start = Instant::now();
        while let Err(e) = self.send(&json!({ "turn_over": { "n": n } }), None) {
            // any other error: Go has ended, or the message can never go
            if e.kind() != ErrorKind::TimedOut || start.elapsed() >= BACK_WAIT {
                log::line(&format!("control link: turn_over: {e}"));
                return self.close();
            }
        }
    }

    /// Next message with one key. None: closed.
    fn receive(&self, space: &mut [u8]) -> io::Result<Option<(String, Value, Vec<OwnedFd>)>> {
        loop {
            // room for more than one: else a wrong message could look like a good one
            let mut room = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
            let mut control = RecvAncillaryBuffer::new(&mut room);
            let into = &mut [IoSliceMut::new(space)];
            let got = match recvmsg(&self.0.socket, into, &mut control, RecvFlags::CMSG_CLOEXEC) {
                Ok(got) => got,
                Err(Errno::INTR) => continue,
                Err(Errno::CONNRESET) => return Ok(None), // Go ended and had not read all
                Err(e) => return Err(e.into()),
            };
            let mut with = Vec::new();
            for message in control.drain() {
                if let RecvAncillaryMessage::ScmRights(files) = message {
                    with.extend(files);
                }
            }
            if got.bytes == 0 && with.is_empty() {
                return Ok(None);
            }
            let why = if got.flags.contains(ReturnFlags::TRUNC) {
                "too long"
            } else if got.flags.contains(ReturnFlags::CTRUNC) {
                "too many descriptors with it (conn: or too many files open here)"
            } else {
                match serde_json::from_slice::<Map<_, _>>(&space[..got.bytes]) {
                    Ok(object) if object.len() == 1 => {
                        let one = object.into_iter().next();
                        return Ok(one.map(|(key, value)| (key, value, with)));
                    }
                    _ => "not a JSON object with one key",
                }
            };
            log::line(&format!("control link: message ignored: {why}"));
        }
    }

    fn send(&self, message: &Value, file: Option<BorrowedFd>) -> io::Result<()> {
        let text = message.to_string();
        let start = Instant::now();
        loop {
            let mut room = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = SendAncillaryBuffer::new(&mut room);
            if let Some(file) = &file {
                control.push(SendAncillaryMessage::ScmRights(std::slice::from_ref(file)));
            }
            let flags = SendFlags::DONTWAIT | SendFlags::NOSIGNAL;
            match sendmsg(
                &self.0.socket,
                &[IoSlice::new(text.as_bytes())],
                &mut control,
                flags,
            ) {
                Ok(_) => return Ok(()),
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => {
                    let left = FULL_WAIT.saturating_sub(start.elapsed());
                    if left.is_zero() {
                        let why = "Push Manager does not read the control link";
                        return Err(io::Error::new(ErrorKind::TimedOut, why));
                    }
                    let left = Timespec {
                        tv_sec: left.as_secs() as i64,
                        tv_nsec: left.subsec_nanos().into(),
                    };
                    match poll(
                        &mut [PollFd::new(&self.0.socket, PollFlags::OUT)],
                        Some(&left),
                    ) {
                        Ok(_) | Err(Errno::INTR) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// The link has ended, also when `listen` panics: nobody waits any longer.
struct Over<'a>(&'a Link);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.asked().over = true;
        self.0.0.heard.notify_all();
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.link.give_back(self.n);
    }
}

const STOPPED: &str = "stopped";

/// The body of a download, as it comes. No limit in all, 60 s without a byte. Its end (0 bytes) comes
/// only when Go says that all went well. Else an error: half a sentence, Go's own.
#[must_use = "dropped, the download ends"]
pub struct Download {
    ours: UnixStream,
    began: bool,
    /// Go said so
    whole: bool,
    link: Link,
    n: u64,
    _on: On,
}

impl Read for Download {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let n = match self.ours.read(into) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                let why = "no data came for too long";
                return Err(io::Error::new(ErrorKind::TimedOut, why));
            }
            n => n?,
        };
        if n == 0 && !into.is_empty() {
            self.word().map_err(io::Error::other)?;
        }
        if !self.began && n > 0 {
            self.began = true;
            self.ours.set_read_timeout(Some(BYTE_WAIT))?;
        }
        Ok(n)
    }
}

impl Download {
    /// After the last byte: was that all?
    fn word(&mut self) -> Result<(), String> {
        if self.whole {
            return Ok(());
        }
        let end = Instant::now() + WORD_WAIT;
        let done = |asked: &Asked| !matches!(asked.fetches.get(&self.n), Some(Answer::Waits));
        match self.link.wait(end, done).fetches.get(&self.n) {
            Some(Answer::Is(why)) if why.is_empty() => {}
            Some(Answer::Is(why)) => return Err(why.clone()),
            Some(Answer::Stopped) => return Err(STOPPED.into()),
            _ => return Err("Push Manager did not say how the download ended".into()),
        }
        self.whole = true;
        Ok(())
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        // its word can still come
        let mut asked = self.link.asked();
        if let Some(Answer::Waits | Answer::Stopped) = asked.fetches.remove(&self.n) {
            asked.fetches.insert(self.n, Answer::TooLate);
        }
    }
}

/// {"n": 7, "<text>": "..."}
fn said(message: &Value, text: &str) -> Result<(u64, String), &'static str> {
    let n = message["n"].as_u64().ok_or("no number")?;
    let text = message[text].as_str().ok_or("no text")?;
    Ok((n, text.into()))
}

/// One HTTP connection.
fn stream(fd: OwnedFd) -> Result<UnixStream, &'static str> {
    if socket_domain(&fd) != Ok(AddressFamily::UNIX) || socket_type(&fd) != Ok(SocketType::STREAM) {
        return Err("not a unix stream socket");
    }
    let stream = UnixStream::from(fd);
    stream
        .set_nonblocking(true)
        .map_err(|_| "cannot be made non-blocking")?;
    Ok(stream)
}

#[cfg(test)]
impl Link {
    /// And the end of Go.
    pub fn for_tests() -> (Link, OwnedFd) {
        use rustix::net::{SocketFlags, socketpair};
        let kind = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
        let (ours, go) = socketpair(AddressFamily::UNIX, kind.0, kind.1, None).unwrap();
        let link = Link(Arc::new(Wire {
            socket: ours,
            files: AtomicU64::new(0),
            asked: Mutex::default(),
            heard: Condvar::new(),
        }));
        (link, go)
    }

    /// Each `send` fails after it.
    pub fn close_to_send(&self) {
        rustix::net::shutdown(&self.0.socket, rustix::net::Shutdown::Write).unwrap();
    }
}

impl Hello {
    /// Err: name of the field that is missing or wrong. Fields that we do not know are fine.
    pub fn read(from: &Value) -> Result<Hello, &'static str> {
        let text = |key| from[key].as_str().map(String::from).ok_or(key);
        let yes = |key| from[key].as_bool().ok_or(key);
        // we run in /, a relative path would be another one
        let absolute = |v: &Value| v.as_str().map(PathBuf::from).filter(|p| p.is_absolute());
        let path = |key| absolute(&from[key]).ok_or(key);
        // not there, in a Go before this slice, or null, an empty list in Go
        let list = |key| match &from[key] {
            Value::Null => Ok(Vec::new()),
            all => all.as_array().cloned().ok_or(key),
        };
        let texts = |key| {
            let text = |v: Value| v.as_str().map(String::from).ok_or(key);
            list(key)?.into_iter().map(text).collect::<Result<_, _>>()
        };
        let plugins = match &from["plugins"] {
            Value::Null => None,
            all => Some(Paths::read(|key| absolute(&all[key])).ok_or("plugins")?),
        };
        Ok(Hello {
            version: text("version")?,
            name: text("name")?,
            config_dir: path("config_dir")?,
            roots: match &from["roots"] {
                Value::Null if from.get("roots").is_some() => Some(Vec::new()), // empty list in Go
                roots => roots
                    .as_array()
                    .and_then(|all| all.iter().map(absolute).collect()),
            }
            .ok_or("roots")?,
            show_hidden: yes("show_hidden")?,
            read_only: yes("read_only")?,
            max_upload_mb: from["max_upload_mb"].as_u64().ok_or("max_upload_mb")?,
            quiet: yes("quiet")?,
            files: path("files")?,
            media: path("media")?,
            owns: texts("owns")?,
            plugins,
            updates: match &from["updates"] {
                Value::Null => None,
                all => Some(update::Paths::read(all).ok_or("updates")?),
            },
            presets: match &from["presets"] {
                Value::Null => None,
                all => Some(presets::Paths::read(all).ok_or("presets")?),
            },
            script: match &from["script"] {
                Value::Null => None,
                _ => Some(path("script")?),
            },
            recipes: list("recipes")?,
            environment: texts("environment")?,
            bridge_url: match &from["bridge_url"] {
                Value::Null => String::new(), // a Go before this
                url => url.as_str().map(String::from).ok_or("bridge_url")?,
            },
            // a Go before this never says them
            again: from["again"] == true,
            freed: from["freed"] == true,
        })
    }

    /// May we begin work of this slice by ourselves, without a request?
    #[allow(dead_code)] // plugins need it
    pub fn owns(&self, slice: &str) -> bool {
        self.owns.iter().any(|s| s == slice)
    }
}

impl Paths {
    fn read(path: impl Fn(&str) -> Option<PathBuf>) -> Option<Paths> {
        Some(Paths {
            dir: path("dir")?,
            vst3: path("vst3")?,
            library: path("library")?,
            configs: path("configs")?,
            database: path("database")?,
            folders: path("folders")?,
            racks: path("racks")?,
            push_display: path("push_display")?,
            backup: path("backup")?,
            marker: path("marker")?,
        })
    }
}
