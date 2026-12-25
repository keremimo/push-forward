//! Plays Go: starts the program with the control link as its standard input, and talks to it.
#![allow(dead_code)] // each test program uses its part

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::retry_on_intr;
use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, SocketFlags, SocketType, recvmsg, sendmsg, socketpair,
};
use std::fs;
use std::io::{IoSlice, IoSliceMut, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// New empty folder, gone when dropped.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Folder {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let name = format!("push-manager-test-{}-{n}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Go {
    /// None: closed, as after the end of Go
    pub link: Option<OwnedFd>,
    pub child: Child,
    log: PathBuf,
}

impl Go {
    /// The program with nothing said yet. Its log is in `dir`.
    pub fn new(mut command: Command, dir: &Path) -> Go {
        let (link, end) = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        static N: AtomicU32 = AtomicU32::new(0);
        let log = dir.join(format!("log{}", N.fetch_add(1, Ordering::Relaxed)));
        let child = command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", dir)
            .current_dir("/")
            .stdin(end)
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        Go {
            link: Some(link),
            child,
            log,
        }
    }

    /// Up to `ready`.
    pub fn start(command: Command, dir: &Path) -> Go {
        let go = Go::new(command, dir);
        go.send(&hello(dir, false), &[]);
        go
    }

    pub fn send(&self, text: &str, with: &[BorrowedFd]) {
        self.send_bytes(text.as_bytes(), with);
    }

    pub fn send_bytes(&self, text: &[u8], with: &[BorrowedFd]) {
        send_on(self.link.as_ref().unwrap(), text, with);
    }

    /// Next message. None: closed, or nothing in 5 s.
    pub fn receive(&self) -> Option<(String, Vec<OwnedFd>)> {
        receive_on(self.link.as_ref().unwrap())
    }

    #[track_caller]
    pub fn want_ready(&self, text: &str) {
        let got = self.receive().map(|(text, with)| (text, with.len()));
        assert_eq!(got, Some((text.into(), 0)), "log: {}", self.log());
    }

    /// A new connection.
    pub fn connect(&self) -> UnixStream {
        use std::os::fd::AsFd;
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.send(r#"{"conn":true}"#, &[theirs.as_fd()]);
        ours.set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        ours
    }

    /// One GET on a connection of its own: status and body.
    #[track_caller]
    pub fn get(&self, path: &str) -> (u16, String) {
        get_on(&mut self.connect(), path)
    }

    pub fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap()
    }

    /// Until the program has ended.
    #[track_caller]
    pub fn want_end(&mut self, limit: Duration) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(
                start.elapsed() < limit,
                "still there after {limit:?}, log: {}",
                self.log()
            );
            sleep(Duration::from_millis(5));
        }
    }
}

pub fn send_on(link: &OwnedFd, text: &[u8], with: &[BorrowedFd]) {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(253))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    assert!(with.is_empty() || control.push(SendAncillaryMessage::ScmRights(with)));
    let text = [IoSlice::new(text)];
    sendmsg(link, &text, &mut control, SendFlags::NOSIGNAL).unwrap();
}

/// Next message. None: closed, or nothing in 5 s.
pub fn receive_on(link: &OwnedFd) -> Option<(String, Vec<OwnedFd>)> {
    let limit = Timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    let mut on = [PollFd::new(link, PollFlags::IN)];
    // interrupted: happens on an emulated processor
    if retry_on_intr(|| poll(&mut on, Some(&limit))).unwrap() == 0 {
        return None;
    }
    let mut text = vec![0; 64 << 10];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let got = recvmsg(
        link,
        &mut [IoSliceMut::new(&mut text)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )
    .ok()?;
    text.truncate(got.bytes);
    let mut with = Vec::new();
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(files) = message {
            with.extend(files);
        }
    }
    (got.bytes > 0).then(|| (String::from_utf8(text).unwrap(), with))
}

impl Drop for Go {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn hello(dir: &Path, quiet: bool) -> String {
    let dir = dir.to_str().unwrap();
    format!(
        r#"{{"hello":{{"version":"1.2.3","name":"Test","config_dir":"{dir}","roots":["{dir}/a","{dir}/b"],"show_hidden":true,"read_only":false,"max_upload_mb":512,"quiet":{quiet},"files":"/data","media":"/run/media"}}}}"#
    )
}

/// The connection can be used again after it.
#[track_caller]
pub fn get_on(stream: &mut (impl Read + Write), path: &str) -> (u16, String) {
    write!(stream, "GET {path} HTTP/1.1\r\nHost: push\r\n\r\n").unwrap();
    answer(stream)
}

/// Status and body of an answer with a length.
#[track_caller]
pub fn answer(stream: &mut impl Read) -> (u16, String) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut one = [0];
        stream.read_exact(&mut one).expect("no answer");
        head.extend(one);
    }
    let head = String::from_utf8(head).unwrap().to_lowercase();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let length = head
        .split("\r\n")
        .find_map(|l| l.strip_prefix("content-length: "));
    let mut body = vec![0; length.expect("no length").parse().unwrap()];
    stream.read_exact(&mut body).unwrap();
    (status, String::from_utf8(body).unwrap())
}

#[track_caller]
pub fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "never: {what}");
        sleep(Duration::from_millis(5));
    }
}
