//! sync_file_range: writes a part of a file out, and nothing else of the disk. rustix has no safe one.
//! it is no promise: size and place of the file can still be missing after a power cut.
//! a kernel or disk that refuses it: uploads to /data fail. not possible on the Push (ext4, 5.15).
#![allow(unsafe_code)]

use libc::{SYNC_FILE_RANGE_WAIT_AFTER, SYNC_FILE_RANGE_WAIT_BEFORE, SYNC_FILE_RANGE_WRITE};
use rustix::io::Errno;
use std::os::fd::{AsRawFd, BorrowedFd};

/// The disk begins to write it.
pub fn start(on: BorrowedFd, from: u64, len: u64) -> Result<(), Errno> {
    call(on, from, len, SYNC_FILE_RANGE_WRITE)
}

/// Until it is written, also what `start` left out because it was in use.
pub fn wait(on: BorrowedFd, from: u64, len: u64) -> Result<(), Errno> {
    let all = SYNC_FILE_RANGE_WAIT_BEFORE | SYNC_FILE_RANGE_WRITE | SYNC_FILE_RANGE_WAIT_AFTER;
    call(on, from, len, all)
}

fn call(on: BorrowedFd, from: u64, len: u64, what: libc::c_uint) -> Result<(), Errno> {
    if len == 0 {
        return Ok(()); // the kernel would take all of the file
    }
    let (Ok(from), Ok(len)) = (from.try_into(), len.try_into()) else {
        return Err(Errno::INVAL);
    };
    loop {
        // SAFETY: only numbers go in, and `on` is open
        if unsafe { libc::sync_file_range(on.as_raw_fd(), from, len, what) } == 0 {
            return Ok(());
        }
        let e = Errno::from_io_error(&std::io::Error::last_os_error()).unwrap_or(Errno::IO);
        if e != Errno::INTR {
            return Err(e);
        }
    }
}
