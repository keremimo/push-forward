//! Memory shared with the plugin in Live, and what the thread of a device needs from the kernel. The only file with
//! `unsafe`.
#![allow(unsafe_code)]

use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::AtomicU32;
use std::time::Duration;

/// A file in memory, as numbers of 32 bits. The plugin writes there too, so they are atomic: all other code can use them
/// without `unsafe`.
pub(crate) struct Shared {
    start: *mut c_void,
    size: usize,
}

// SAFETY: the memory belongs to no thread, and all reads and writes are atomic.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

impl Shared {
    /// A new file, all zeros. Live runs as another user, so everyone may write.
    pub fn create(path: &Path, size: usize) -> io::Result<Self> {
        let _ = fs::remove_file(path);
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o666)
            .open(path)?;
        let map = || {
            f.set_permissions(Permissions::from_mode(0o666))?; // umask took some
            f.set_len(size as u64)?;
            Self::map(&f, size)
        };
        map().inspect_err(|_| _ = fs::remove_file(path))
    }

    pub fn map(f: &File, size: usize) -> io::Result<Self> {
        if f.metadata()?.len() < size as u64 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // SAFETY: a new place that the kernel picks: no memory of ours changes.
        let start = unsafe {
            mmap(
                std::ptr::null_mut(),
                size,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                f,
                0,
            )?
        };
        Ok(Self { start, size })
    }

    pub fn words(&self) -> &[AtomicU32] {
        // SAFETY: `start` is the start of a page, so aligned, and `size` bytes are mapped until drop, which needs that
        // nobody has this slice. Any bits are an AtomicU32.
        unsafe { std::slice::from_raw_parts(self.start.cast(), self.size / 4) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: from `mmap` with this size, and nobody has a slice of it any more.
        let _ = unsafe { munmap(self.start, self.size) };
    }
}

/// Sleeps while `word` is `value`, at most `time`. Can wake too early.
pub(crate) fn wait(word: &AtomicU32, value: u32, time: Duration) {
    #[cfg(target_os = "linux")]
    {
        use rustix::thread::futex;
        // not PRIVATE: the plugin is another process
        let time = futex::Timespec::try_from(time).ok();
        let _ = futex::wait(word, futex::Flags::empty(), value, time.as_ref());
    }
    #[cfg(not(target_os = "linux"))] // for tests
    if word.load(std::sync::atomic::Ordering::Relaxed) == value {
        std::thread::sleep(time.min(Duration::from_micros(200)));
    }
}

pub(crate) fn wake(word: &AtomicU32) {
    #[cfg(target_os = "linux")]
    let _ =
        rustix::thread::futex::wake(word, rustix::thread::futex::Flags::empty(), i32::MAX as u32);
    #[cfg(not(target_os = "linux"))]
    let _ = word;
}

/// This thread goes before all normal ones. Needs root.
pub(crate) fn realtime(priority: i32) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: the kernel reads one sched_param, and keeps no pointer. 0: this thread. The function of musl with
        // this name always says no, so the call itself.
        let no = unsafe {
            let mut p: libc::sched_param = std::mem::zeroed();
            p.sched_priority = priority;
            libc::syscall(
                libc::SYS_sched_setscheduler,
                0,
                libc::SCHED_FIFO,
                &raw const p,
            )
        };
        if no != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = priority;
    Ok(())
}
