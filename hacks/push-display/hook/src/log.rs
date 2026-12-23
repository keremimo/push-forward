//! log file. through the real open and write: std::fs would land in our own exports.
#![forbid(unsafe_code)]

use crate::{exports, line::Line, shm, state::lock};
use libc::{O_APPEND, O_CREAT, O_WRONLY};
use std::ffi::CStr;
use std::fmt::{self, Write};
use std::os::fd::OwnedFd;
use std::sync::Mutex;

const LOG_PATH: &CStr = c"/data/push-hack/logs/push-hook.log";
const LOG_OLD: &CStr = c"/data/push-hack/logs/push-hook.log.1";
const LOG_FALLBACK: &CStr = c"/tmp/push-hook.log";
const LOG_MAX_BYTES: i64 = 1024 * 1024;

static LOG: Mutex<Option<OwnedFd>> = Mutex::new(None);

fn open() -> Option<OwnedFd> {
    // over 1 MiB: keep one old copy, start fresh
    if shm::file_size(LOG_PATH).is_some_and(|n| n > LOG_MAX_BYTES) {
        shm::rename(LOG_PATH, LOG_OLD);
    }
    // flags as fopen "a"
    let append = |path| exports::real_open(path, O_WRONLY | O_CREAT | O_APPEND, 0o666);
    append(LOG_PATH).or_else(|| append(LOG_FALLBACK))
}

/// never openlog(): it would rename Push3's own syslog lines.
pub fn write(args: fmt::Arguments) {
    let mut line = Line::new();
    let _ = line.write_fmt(args);
    let _whole = shm::NoCancel::new(); // before the lock: lock goes first at the end
    let mut log = lock(&LOG);
    if log.is_none() {
        *log = open();
    }
    match &*log {
        Some(fd) => exports::real_write_all(fd, line.text().to_bytes()),
        None => shm::syslog(line.text()),
    }
}

macro_rules! logf {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}
pub(crate) use logf;
