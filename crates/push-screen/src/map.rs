//! One shared file in memory. The only place that touches a mapping.
//!
//! Push3 writes the same bytes any time: never a reference into the mapping, only copies through
//! raw pointers, and atomics for single words and bytes.
#![allow(unsafe_code)]

use rustix::fs::OFlags;
use rustix::io::Errno;
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::*, fence};

/// Which file it is. A mapped file keeps its number, so a new file cannot have the same.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Id(u64, u64);

impl Id {
    pub fn of(st: &Metadata) -> Self {
        Id(st.dev(), st.ino())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// The first `len` bytes of a file. Unmapped on drop.
pub struct Map {
    at: NonNull<u8>,
    len: usize,
    access: Access,
    id: Id,
    file: File, // to ask for its size
}

// SAFETY: `at` belongs to this Map alone and is good in every thread until drop.
unsafe impl Send for Map {}

impl Map {
    /// None also for a pipe, at once: without NONBLOCK we would wait until somebody writes into it.
    pub fn open(path: &Path, len: usize, access: Access) -> Option<Self> {
        let file = File::options()
            .read(true)
            .write(access == Access::Write)
            .custom_flags(OFlags::NONBLOCK.bits() as i32)
            .open(path);
        Map::new(file.ok()?, len, access)
    }

    /// None: no plain file, too short, or no mapping.
    pub fn new(file: File, len: usize, access: Access) -> Option<Self> {
        let st = file.metadata().ok()?;
        if !st.is_file() || len == 0 || st.len() < len as u64 {
            return None; // a touch behind the end is SIGBUS
        }
        let prot = match access {
            Access::Read => ProtFlags::READ,
            Access::Write => ProtFlags::READ | ProtFlags::WRITE,
        };
        let made = match refused() {
            Some(e) => Err(e),
            // SAFETY: a new mapping where the kernel wants it, touches no memory of ours.
            None => unsafe { mmap(ptr::null_mut(), len, prot, MapFlags::SHARED, &file, 0) },
        };
        #[cfg(test)]
        fake::note(fake::Did::Map(
            len,
            prot.bits(),
            made.err().map_or(0, Errno::raw_os_error),
        ));
        let at = match made {
            Ok(at) => NonNull::new(at.cast())?,
            Err(e) => {
                crate::log(format_args!("push-screen: mmap: {e}"));
                return None;
            }
        };
        let id = Id::of(&st);
        Some(Map {
            at,
            len,
            access,
            id,
            file,
        })
    }

    pub fn id(&self) -> Id {
        self.id
    }

    /// The file still has all bytes. Ask before each use.
    pub fn whole(&self) -> bool {
        self.file
            .metadata()
            .is_ok_and(|st| st.len() >= self.len as u64)
    }

    // pointer to n bytes from `offset` on, all inside.
    fn place(&self, offset: usize, n: usize) -> *mut u8 {
        assert!(offset.checked_add(n).is_some_and(|end| end <= self.len));
        // SAFETY: offset <= len, checked above, and the mapping has len bytes.
        unsafe { self.at.as_ptr().add(offset) }
    }

    fn place_to_write(&self, offset: usize, n: usize) -> *mut u8 {
        assert!(self.access == Access::Write);
        #[cfg(test)]
        {
            fake::note(fake::Did::Store(self.id, offset, n));
            fake::now(fake::Now::Store);
        }
        self.place(offset, n)
    }

    pub fn load(&self, offset: usize) -> u32 {
        assert!(offset.is_multiple_of(4));
        let p = self.place(offset, 4).cast();
        // SAFETY: inside the mapping and aligned (page + multiple of 4). from_ptr wants memory that can
        // be written, a read-only mapping cannot. What std::sync::atomic allows there is a Relaxed
        // load of 4 bytes, and that is all we do with it.
        let v = unsafe { AtomicU32::from_ptr(p) }.load(Relaxed);
        fence(Acquire); // in place of an Acquire load
        v
    }

    /// As `load`, but after all copies before it.
    pub fn load_after_copy(&self, offset: usize) -> u32 {
        fence(Acquire);
        self.load(offset)
    }

    /// After all copies before it.
    pub fn store(&self, offset: usize, v: u32) {
        assert!(offset.is_multiple_of(4));
        let p = self.place_to_write(offset, 4).cast();
        // SAFETY: inside the mapping, aligned, writable.
        unsafe { AtomicU32::from_ptr(p) }.store(v, Release);
    }

    /// One more, gives the number before. After all copies before it.
    pub fn count_up(&self, offset: usize) -> u32 {
        assert!(offset.is_multiple_of(4));
        let p = self.place_to_write(offset, 4).cast();
        // SAFETY: inside the mapping, aligned, writable.
        unsafe { AtomicU32::from_ptr(p) }.fetch_add(1, AcqRel)
    }

    /// `to`, but only if it is `from` now.
    pub fn swap(&self, offset: usize, from: u32, to: u32) -> bool {
        assert!(self.access == Access::Write && offset.is_multiple_of(4));
        let p = self.place(offset, 4).cast();
        // SAFETY: inside the mapping, aligned, writable.
        let word = unsafe { AtomicU32::from_ptr(p) };
        let done = word.compare_exchange(from, to, AcqRel, Acquire).is_ok();
        #[cfg(test)]
        if done {
            fake::note(fake::Did::Store(self.id, offset, 4));
        }
        done
    }

    pub fn load_byte(&self, offset: usize) -> u8 {
        let p = self.place(offset, 1);
        // SAFETY: inside the mapping, a byte is always aligned. Relaxed: see `load`.
        let v = unsafe { AtomicU8::from_ptr(p) }.load(Relaxed);
        fence(Acquire);
        v
    }

    /// After all stores before it.
    pub fn store_byte(&self, offset: usize, v: u8) {
        let p = self.place_to_write(offset, 1);
        // SAFETY: inside the mapping, writable, a byte is always aligned.
        unsafe { AtomicU8::from_ptr(p) }.store(v, Release);
    }

    pub fn copy_in(&self, offset: usize, from: &[u8]) {
        let to = self.place_to_write(offset, from.len());
        // SAFETY: from.len() bytes fit, checked in place. `from` is our memory, never the mapping.
        // The hook may read at the same time: a torn picture, nothing worse.
        unsafe { ptr::copy_nonoverlapping(from.as_ptr(), to, from.len()) }
    }

    pub fn copy_out(&self, offset: usize, to: &mut [u8]) {
        let from = self.place(offset, to.len());
        #[cfg(test)]
        fake::now(fake::Now::Copy);
        // SAFETY: to.len() bytes are there, checked in place. `to` is our memory, never the mapping.
        // The hook may write at the same time: a torn copy. Mirror looks at its
        // number, Watch at the other half.
        unsafe { ptr::copy_nonoverlapping(from, to.as_mut_ptr(), to.len()) }
        #[cfg(test)]
        fake::now(fake::Now::Copied);
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: our own mapping of len bytes. No pointer into it ever left this file.
        let _ = unsafe { munmap(self.at.as_ptr().cast(), self.len) };
    }
}

/// Makes the file at least `len` long, with real space on the disk. A longer file alone also works
/// on a full disk, and then the first write into the mapping is SIGBUS. Cuts and changes nothing:
/// the hook can have the file mapped.
pub fn reserve(file: &File, len: usize) -> io::Result<()> {
    loop {
        match allocate(file, len) {
            Err(Errno::INTR) => {}
            Err(e) if [Errno::OPNOTSUPP, Errno::NOTSUP, Errno::NOSYS].contains(&e) => {
                if file.metadata()?.len() < len as u64 {
                    file.set_len(len as u64)?;
                }
                return Ok(());
            }
            done => return Ok(done?),
        }
    }
}

fn allocate(file: &File, len: usize) -> rustix::io::Result<()> {
    #[cfg(test)]
    if let Some(e) = fake::next_allocate(len) {
        return e.map_or(Ok(()), Err);
    }
    // Only Linux: on a Mac rustix cuts a longer file here
    #[cfg(target_os = "linux")]
    let done = rustix::fs::fallocate(file, rustix::fs::FallocateFlags::empty(), 0, len as u64);
    #[cfg(not(target_os = "linux"))]
    let done = {
        let _ = (file, len);
        Err(Errno::NOTSUP)
    };
    done
}

#[cfg(test)]
use fake::refused;
#[cfg(not(test))]
fn refused() -> Option<Errno> {
    None
}
/// What the tests see and make up, for each thread on its own.
#[cfg(test)]
pub mod fake {
    use super::{Errno, Id};
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    #[derive(Clone, PartialEq, Eq)]
    pub enum Did {
        /// length, protection, error
        Map(usize, u32, i32),
        /// length, made-up error
        Allocate(usize, i32),
        /// file, offset, length
        Store(Id, usize, usize),
    }

    type Others = Box<dyn FnMut(Now)>;

    thread_local! {
        static DID: RefCell<Option<Vec<Did>>> = const { RefCell::new(None) };
        static REFUSE: Cell<Option<Errno>> = const { Cell::new(None) };
        static ALLOCATE: RefCell<VecDeque<Option<Errno>>> = const { RefCell::new(VecDeque::new()) };
        static ALLOCATED: Cell<usize> = const { Cell::new(0) };
        static MEANWHILE: RefCell<Option<Others>> = const { RefCell::new(None) };
    }

    /// What this thread is about to do, or has done.
    #[derive(PartialEq, Eq)]
    pub enum Now {
        /// out of a mapping
        Copy,
        Copied,
        Store,
        /// The lock of a mapping is free again.
        Free,
    }

    /// What others do in these moments.
    pub fn meanwhile(f: impl FnMut(Now) + 'static) {
        MEANWHILE.set(Some(Box::new(f)));
    }
    pub fn now(n: Now) {
        MEANWHILE.with_borrow_mut(|f| {
            if let Some(f) = f {
                f(n);
            }
        });
    }

    pub fn watch() {
        DID.set(Some(Vec::new()));
    }
    pub fn note(d: Did) {
        DID.with_borrow_mut(|l| {
            if let Some(l) = l {
                l.push(d);
            }
        });
    }
    /// All since the last call.
    pub fn did() -> Vec<Did> {
        DID.with_borrow_mut(|l| l.as_mut().map(std::mem::take).unwrap_or_default())
    }
    pub fn refuse(e: Option<Errno>) {
        REFUSE.set(e);
    }
    pub fn refused() -> Option<Errno> {
        REFUSE.get()
    }
    /// Answers of the next calls for space, None = it works. The last one stays. Empty: ask the disk.
    pub fn allocate(answers: impl IntoIterator<Item = Option<Errno>>) {
        ALLOCATE.set(answers.into_iter().collect());
        ALLOCATED.set(0);
    }
    /// Calls since then.
    pub fn allocated() -> usize {
        ALLOCATED.get()
    }
    pub fn next_allocate(len: usize) -> Option<Option<Errno>> {
        ALLOCATED.set(ALLOCATED.get() + 1);
        let answer = ALLOCATE.with_borrow_mut(|a| {
            if a.len() > 1 {
                a.pop_front()
            } else {
                a.front().copied()
            }
        });
        let e = answer.flatten().map_or(0, Errno::raw_os_error);
        note(Did::Allocate(len, e));
        answer
    }
}
