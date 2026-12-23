//! control link to Go: standard input, SOCK_SEQPACKET. one JSON object for each message, at most one
//! descriptor with it.

use crate::log;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::sockopt::{socket_domain, socket_type};
use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags,
    SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketType, recvmsg, sendmsg,
};
use serde_json::{Map, Value};
use std::fs::File;
use std::io::{self, ErrorKind, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// One message.
const MOST: usize = 64 << 10;
/// Until Go must have read something, when the link is full.
const FULL_WAIT: Duration = Duration::from_secs(1);

pub struct Link {
    socket: OwnedFd,
    files: AtomicU64,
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
}

/// After hello.
pub enum Message {
    Conn(UnixStream),
    Quiet(bool),
}

impl Link {
    /// Waits for hello.
    pub fn from_stdin() -> io::Result<(Link, Hello)> {
        let stdin = io::stdin();
        if socket_type(&stdin) != Ok(SocketType::SEQPACKET) {
            return Err(io::Error::other("only Push Manager starts this"));
        }
        let link = Link {
            socket: stdin.as_fd().try_clone_to_owned()?, // close-on-exec
            files: AtomicU64::new(0),
        };
        // programs that we start must not get the link
        rustix::stdio::dup2_stdin(File::open("/dev/null")?)?;
        rustix::io::ioctl_fionbio(&link.socket, false)?;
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
        self.send(&serde_json::json!({ "ready": slices }), None)
    }

    /// Gives Go an open file, to send it. The number goes into the header `Push-Part-File`.
    /// Can wait 1 s when Go does not read: call it from `web::work`.
    #[allow(dead_code)] // downloads need it
    pub fn hand_over(&self, file: &File) -> io::Result<u64> {
        let n = self.files.fetch_add(1, Ordering::Relaxed) + 1;
        self.send(&serde_json::json!({ "file": n }), Some(file.as_fd()))?;
        Ok(n)
    }

    /// As if Go had closed it.
    pub fn close(&self) {
        let _ = rustix::net::shutdown(&self.socket, rustix::net::Shutdown::Both);
    }

    /// Each good message, until Go closes the link. Err: it broke.
    pub fn listen(&self, mut take: impl FnMut(Message)) -> io::Result<()> {
        let mut space = vec![0; MOST];
        while let Some((key, value, mut with)) = self.receive(&mut space)? {
            let message = match (key.as_str(), &value, with.pop()) {
                ("conn", Value::Bool(true), Some(fd)) if with.is_empty() => {
                    stream(fd).map(Message::Conn)
                }
                ("conn", _, _) => Err("not one connection with it"),
                ("quiet", Value::Bool(on), None) => Ok(Message::Quiet(*on)),
                _ => Err("not known"),
            };
            match message {
                Ok(message) => take(message),
                Err(why) => log::line(&format!("control link: {key} ignored: {why}")),
            }
        }
        Ok(())
    }

    /// Next message with one key. None: closed.
    fn receive(&self, space: &mut [u8]) -> io::Result<Option<(String, Value, Vec<OwnedFd>)>> {
        loop {
            // room for more than one: else a wrong message could look like a good one
            let mut room = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
            let mut control = RecvAncillaryBuffer::new(&mut room);
            let into = &mut [IoSliceMut::new(space)];
            let got = match recvmsg(&self.socket, into, &mut control, RecvFlags::CMSG_CLOEXEC) {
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
                &self.socket,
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
                        &mut [PollFd::new(&self.socket, PollFlags::OUT)],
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

impl Hello {
    /// Err: name of the field that is missing or wrong. Fields that we do not know are fine.
    fn read(from: &Value) -> Result<Hello, &'static str> {
        let text = |key| from[key].as_str().map(String::from).ok_or(key);
        let yes = |key| from[key].as_bool().ok_or(key);
        // we run in /, a relative path would be another one
        let absolute = |v: &Value| v.as_str().map(PathBuf::from).filter(|p| p.is_absolute());
        let path = |key| absolute(&from[key]).ok_or(key);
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
        })
    }
}
