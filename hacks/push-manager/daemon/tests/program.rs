//! The real program, started as Go does it: from memory.
#![cfg(target_os = "linux")]

#[path = "../src/tests/go.rs"]
mod go;

use go::{Folder, Go};
use rustix::fs::{MemfdFlags, memfd_create};
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_push-manager");

#[test]
fn runs_from_memory() {
    let t = Folder::new();
    let memory = File::from(memfd_create("pm-parts", MemfdFlags::CLOEXEC).unwrap());
    std::io::copy(&mut File::open(PROGRAM).unwrap(), &mut &memory).unwrap();
    let mut command = Command::new(format!("/proc/self/fd/{}", memory.as_raw_fd()));
    command.arg0("pm-parts");
    let start = Instant::now();
    let mut go = Go::start(command, &t.0);
    drop(memory);
    let (text, with) = go.receive().expect("no ready");
    println!("ready after {:?}", start.elapsed());
    assert!(
        text.starts_with(r#"{"ready":["#) && with.is_empty(),
        "{text}"
    );
    assert_eq!(go.get("/ping"), (200, "ok\n".into()));
    let comm = fs::read_to_string(format!("/proc/{}/comm", go.child.id())).unwrap();
    assert_eq!(comm, "pm-parts\n");
    go.link = None;
    assert_eq!(go.want_end(Duration::from_secs(1)).code(), Some(0));
    let lines = usize::from(text != r#"{"ready":[]}"#); // nothing to say then
    assert_eq!(go.log().lines().count(), lines, "{}", go.log());
}

#[test]
fn started_by_hand_it_says_so() {
    let run = Command::new(PROGRAM)
        .stdin(File::open("/dev/null").unwrap())
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    let said = String::from_utf8(run.stderr).unwrap();
    assert!(said.contains("only Push Manager starts this"), "{said}");
}
