//! For all tests: a folder, settings, and one HTTP request.
#![allow(dead_code)] // tests/program.rs uses its part

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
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
