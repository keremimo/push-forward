//! shared files, and the few system calls hook needs, made safe for the other modules.
//!
//! push-manager writes the files any time. so: raw pointers only, never a reference into a mapping.
//! a mapping is never unmapped: pointer in a static stays good until Push3 ends.
#![allow(unsafe_code)]

use crate::exports::real_open;
use crate::frame::{Chunk, mirror_seq};
use crate::log::logf;
use libc::{O_CREAT, O_RDONLY, O_RDWR, c_int, mode_t};
use push_shm::*;
use std::ffi::CStr;
use std::mem::{MaybeUninit, size_of};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::*, fence};

macro_rules! dir {
    ($name:literal) => {
        concat!("/data/push-hack/hacks/push-display/", $name)
    };
}
const FRAMEBUF_FILE: &str = dir!("framebuf\0");
const MIRROR_FILE: &str = dir!("mirror\0");
const FILTER_FILE: &str = dir!("midiflt\0");
const PASS_FILE: &str = dir!("midipass\0");
const LIGHTS_FILE: &str = dir!("lights\0");

// null = not there. else: whole mapping of that struct, for ever.
static FRAMEBUF: AtomicPtr<Framebuf> = AtomicPtr::new(ptr::null_mut());
static MIRROR: AtomicPtr<Mirror> = AtomicPtr::new(ptr::null_mut());
static FILTER: AtomicPtr<MidiFilter> = AtomicPtr::new(ptr::null_mut());
static PASS: AtomicPtr<MidiPass> = AtomicPtr::new(ptr::null_mut());
static LIGHTS: AtomicPtr<Lights> = AtomicPtr::new(ptr::null_mut());

fn there<T>(at: &AtomicPtr<T>) -> Option<*mut T> {
    Some(at.load(Acquire)).filter(|p| !p.is_null())
}

// --- system calls ---

fn c_path(path: &'static str) -> &'static CStr {
    CStr::from_bytes_with_nul(path.as_bytes()).unwrap_or_default()
}

fn shown(path: &'static str) -> &'static str {
    path.trim_end_matches('\0')
}

/// no cancel of this thread while it lives. a cancel would unwind through catch_unwind in
/// exports::guard: Rust aborts, whole Push3 gone. it waits, and comes at the next chance after.
/// around own file work only, never around the real call. nested is fine.
pub struct NoCancel(c_int);

unsafe extern "C" {
    fn pthread_setcancelstate(state: c_int, old: *mut c_int) -> c_int;
}
const PTHREAD_CANCEL_DISABLE: c_int = 1;

impl NoCancel {
    pub fn new() -> Self {
        let mut old = 0; // = enabled
        // SAFETY: old has room for the old state. signature as in pthread.h.
        unsafe { pthread_setcancelstate(PTHREAD_CANCEL_DISABLE, &raw mut old) };
        NoCancel(old)
    }
}

impl Drop for NoCancel {
    fn drop(&mut self) {
        // SAFETY: state came from the same function. null = old one not wanted.
        unsafe { pthread_setcancelstate(self.0, ptr::null_mut()) };
    }
}

fn stat_of(fd: c_int) -> Option<libc::stat> {
    let mut st = MaybeUninit::uninit();
    // SAFETY: st has room for one stat. any fd number is allowed, bad one gives an error.
    // 0 = kernel filled st.
    unsafe { (libc::fstat(fd, st.as_mut_ptr()) == 0).then(|| st.assume_init()) }
}

/// /dev/snd/seq = char device 116:1.
pub fn is_sequencer(fd: c_int) -> bool {
    stat_of(fd).is_some_and(|st| {
        st.st_mode & libc::S_IFMT == libc::S_IFCHR
            && libc::major(st.st_rdev) == 116
            && libc::minor(st.st_rdev) == 1
    })
}

pub fn file_size(path: &CStr) -> Option<i64> {
    let mut st = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: path ends with 0, st has room for one stat. 0 = kernel filled st.
    unsafe { (libc::stat(path.as_ptr(), st.as_mut_ptr()) == 0).then(|| st.assume_init().st_size) }
}

pub fn exists(path: &CStr) -> bool {
    // SAFETY: path ends with 0.
    unsafe { libc::access(path.as_ptr(), libc::F_OK) == 0 }
}

/// for this process. read-only disk: no.
pub fn writable(path: &CStr) -> bool {
    // SAFETY: path ends with 0.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

pub fn rename(from: &CStr, to: &CStr) {
    // SAFETY: both end with 0.
    unsafe { libc::rename(from.as_ptr(), to.as_ptr()) };
}

pub fn syslog(text: &CStr) {
    // SAFETY: format has one %s, text ends with 0.
    unsafe { libc::syslog(libc::LOG_INFO, c"push_hook: %s".as_ptr(), text.as_ptr()) };
}

/// whole seconds, as C time(NULL).
pub fn now() -> i64 {
    // SAFETY: null = only return the time.
    unsafe { libc::time(ptr::null_mut()) }
}

pub fn ids() -> (i32, i32) {
    // SAFETY: no pointers, cannot fail.
    unsafe { (libc::getpid(), libc::getuid() as i32) }
}

/// first bytes of a file.
pub fn read_start(fd: &OwnedFd, buf: &mut [u8]) -> usize {
    // SAFETY: kernel writes at most buf.len() bytes into buf.
    let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    usize::try_from(n).unwrap_or(0)
}

/// whole file, if it has 1..=max bytes.
pub fn read_whole(fd: &OwnedFd, max: usize) -> Option<Vec<u8>> {
    let size = usize::try_from(stat_of(fd.as_raw_fd())?.st_size).ok()?;
    if size == 0 || size > max {
        return None;
    }
    let mut data = Vec::new();
    data.try_reserve_exact(size).ok()?; // no memory: no abort
    data.resize(size, 0);
    // SAFETY: kernel writes at most size bytes, data has size.
    let n = unsafe { libc::pread(fd.as_raw_fd(), data.as_mut_ptr().cast(), size, 0) };
    (usize::try_from(n) == Ok(size)).then_some(data)
}

/// file in memory with this content, read place at 0.
pub fn memory_file(data: &[u8]) -> Option<OwnedFd> {
    // SAFETY: name ends with 0. result is a new fd that nobody else has, or negative.
    let fd = unsafe {
        owned(libc::memfd_create(
            c"push-hack-logging".as_ptr(),
            libc::MFD_CLOEXEC,
        ))
    }?;
    // SAFETY: kernel reads data.len() bytes of data.
    let n = unsafe { libc::pwrite(fd.as_raw_fd(), data.as_ptr().cast(), data.len(), 0) };
    (usize::try_from(n) == Ok(data.len())).then_some(fd)
}

/// # Safety
/// fd: negative, or open and nobody else closes it.
pub unsafe fn owned(fd: c_int) -> Option<OwnedFd> {
    // SAFETY: not negative here, and caller gives it to us.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

// --- mapping ---

// ours to make and to write
fn open_shared(path: &'static str) -> Option<OwnedFd> {
    real_open(c_path(path), O_RDWR | O_CREAT, 0o664)
}

// null = failed. file must have the size of T: touch behind the end = SIGBUS.
fn map<T>(fd: &OwnedFd, prot: c_int) -> *mut T {
    // SAFETY: new mapping at a place the kernel picks, touches no memory of ours.
    let m = unsafe {
        libc::mmap(
            ptr::null_mut(),
            size_of::<T>(),
            prot,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        )
    };
    if m == libc::MAP_FAILED {
        return ptr::null_mut();
    }
    m.cast()
}

/// a signal can break it off: again, a few times. 0 = done, else error number.
fn uninterrupted(call: impl Fn() -> c_int) -> c_int {
    let mut why = libc::EINTR;
    for _ in 0..10 {
        why = call();
        if why != libc::EINTR {
            break;
        }
    }
    why
}

/// file has `size` bytes, all with room on disk. a hole on a full disk = SIGBUS at first touch.
/// bytes that are there stay. false: no room, do not map. size is right even then, if it can be:
/// push-manager maps the file too, and dies on a short one. next start fills the holes.
fn make_room(fd: c_int, size: usize) -> bool {
    let size = size as libc::off_t;
    if stat_of(fd).is_some_and(|st| st.st_size < size) {
        // SAFETY: no pointers.
        let done = uninterrupted(|| unsafe { libc::posix_fallocate(fd, 0, size) }) == 0;
        if !done {
            // SAFETY: no pointers.
            unsafe { libc::ftruncate(fd, size) };
        }
        return done;
    }
    // long enough, but may have holes. not posix_fallocate: where the disk cannot do it, glibc
    // writes zeros itself, maybe over what push-manager writes now.
    let why = uninterrupted(|| {
        // SAFETY: no pointers. then errno of this thread.
        unsafe {
            match libc::fallocate(fd, 0, 0, size) {
                0 => 0,
                _ => *libc::__errno_location(),
            }
        }
    });
    // other errors: not a word about room, go on, as C
    !matches!(why, libc::ENOSPC | libc::EDQUOT | libc::EIO | libc::EINTR)
}

/// file full size, everybody may write (push-manager is root, Push3 is not), then map. null = failed.
/// `say`: log a failure.
fn map_shared<T>(tag: &str, fd: OwnedFd, say: bool) -> *mut T {
    let raw = fd.as_raw_fd();
    if !make_room(raw, size_of::<T>()) {
        if say {
            logf!("{tag}: ftruncate failed\n"); // text as C
        }
        return ptr::null_mut();
    }
    // SAFETY: no pointers.
    unsafe { libc::fchmod(raw, 0o666 as mode_t) };
    let m = map::<T>(&fd, libc::PROT_READ | libc::PROT_WRITE);
    if m.is_null() && say {
        logf!("{tag}: mmap failed\n");
    }
    m
}

// --- framebuf ---

/// black picture, mode off: screen is Live's until somebody asks. hook shows nothing of its own.
pub fn framebuf_init() {
    let _whole = NoCancel::new();
    let Some(fd) = open_shared(FRAMEBUF_FILE) else {
        logf!("shm: open failed: {}\n", shown(FRAMEBUF_FILE));
        return;
    };
    let p = map_shared::<Framebuf>("shm", fd, true);
    if p.is_null() {
        return;
    }
    // SAFETY: p = fresh mapping of a whole Framebuf, page aligned, read-write. raw access only,
    // no reference. pixels: plain bytes, all of them inside the mapping.
    let first = unsafe {
        let first = ptr::read_volatile(&raw const (*p).magic) != SHM_MAGIC;
        if first {
            ptr::write_bytes(p, 0, 1);
            ptr::write_volatile(&raw mut (*p).magic, SHM_MAGIC);
            ptr::write_volatile(&raw mut (*p).version, SHM_VERSION);
        }
        // old picture of the last run must not show when a hack takes the screen before it draws
        ptr::write_bytes(&raw mut (*p).pixels, 0, 1);
        word(&raw mut (*p).mode).store(MODE_PASS, Release);
        // 0: push-manager sees a fresh load
        word(&raw mut (*p).frame_seq).store(0, Release);
        first
    };
    logf!(
        "shm: {} at {} — mode=passthrough, frame_seq=0\n",
        if first { "initialized" } else { "re-attached" },
        shown(FRAMEBUF_FILE)
    );
    FRAMEBUF.store(p, Release);
}

/// # Safety
/// p: aligned word inside a mapping of ours (never unmapped).
unsafe fn word(p: *mut u32) -> &'static AtomicU32 {
    // SAFETY: caller. everybody in this process uses the word as an atomic after start.
    unsafe { AtomicU32::from_ptr(p) }
}

fn mode_word() -> Option<&'static AtomicU32> {
    // SAFETY: mapping of a whole Framebuf, mode is aligned (offset 8).
    there(&FRAMEBUF).map(|p| unsafe { word(&raw mut (*p).mode) })
}

/// None: no framebuf.
pub fn mode() -> Option<u32> {
    mode_word().map(|m| m.load(Acquire)) // picture first, then mode
}

pub fn framebuf_address() -> usize {
    FRAMEBUF.load(Acquire) as usize
}

/// out = bytes of the shared picture from `offset` on. false: nothing copied.
pub fn copy_picture(out: &mut [u8], offset: usize) -> bool {
    let Some(p) = there(&FRAMEBUF) else {
        return false;
    };
    let inside = offset
        .checked_add(out.len())
        .is_some_and(|end| end <= TOTAL_BYTES);
    if out.is_empty() || !inside {
        return false;
    }
    // SAFETY: offset + len <= TOTAL_BYTES, checked above. out is Push3's buffer, not the mapping.
    // push-manager may write at the same time: a torn picture, as in C, nothing worse.
    unsafe {
        let from = (&raw const (*p).pixels).cast::<u8>().add(offset);
        ptr::copy_nonoverlapping(from, out.as_mut_ptr(), out.len());
    }
    true
}

// --- mirror ---

/// best effort, one try: no mirror must never cost Push3 anything.
pub fn mirror_init() {
    let _whole = NoCancel::new();
    let Some(fd) = open_shared(MIRROR_FILE) else {
        logf!("mirror: open failed: {}\n", shown(MIRROR_FILE));
        return;
    };
    let p = map_shared::<Mirror>("mirror", fd, true);
    if p.is_null() {
        return;
    }
    // SAFETY: p = fresh mapping of a whole Mirror, page aligned, read-write. raw access only.
    unsafe {
        let magic = ptr::read_volatile(&raw const (*p).magic);
        let version = ptr::read_volatile(&raw const (*p).version);
        if magic != MIRROR_MAGIC || version != MIRROR_VERSION {
            ptr::write_bytes(p, 0, 1);
            ptr::write_volatile(&raw mut (*p).magic, MIRROR_MAGIC);
            ptr::write_volatile(&raw mut (*p).version, MIRROR_VERSION);
        }
        let seq = word(&raw mut (*p).seq);
        let old = seq.load(Relaxed);
        if old & 1 != 0 {
            seq.store(old.wrapping_add(1), Release); // frame cut short by last exit
        }
    }
    MIRROR.store(p, Release);
    logf!("mirror: ready at {}\n", shown(MIRROR_FILE));
}

/// piece that goes to the screen, into the mirror. caller holds the frame lock: one writer.
pub fn mirror_piece(data: &[u8], chunk: Chunk) {
    let Some(p) = there(&MIRROR) else { return };
    if let Chunk::Pixels { offset, mirror, .. } = chunk
        && mirror > 0
        && mirror <= data.len()
        && offset
            .checked_add(mirror)
            .is_some_and(|end| end <= FRAME_BYTES)
    {
        // SAFETY: offset + mirror <= FRAME_BYTES and mirror <= data.len(), checked above.
        // data is Push3's buffer, not the mapping.
        unsafe {
            let to = (&raw mut (*p).pixels).cast::<u8>().add(offset);
            ptr::copy_nonoverlapping(data.as_ptr(), to, mirror);
        }
    }
    // SAFETY: mapping of a whole Mirror, seq is aligned (offset 8).
    let seq = unsafe { word(&raw mut (*p).seq) };
    if let Some(new) = mirror_seq(seq.load(Relaxed), chunk) {
        seq.store(new, Release); // after the pixels
    }
}

// --- MIDI ---

// first failure is logged, retries are not
static FILTER_FAILED: AtomicBool = AtomicBool::new(false);

pub fn filter_init() {
    let _whole = NoCancel::new();
    let Some(fd) = open_shared(FILTER_FILE) else {
        // mostly: root made it 0644 before Push3 came. input path tries again.
        if !FILTER_FAILED.swap(true, Relaxed) {
            logf!(
                "midi_filt: open failed: {} (will retry)\n",
                shown(FILTER_FILE)
            );
        }
        return;
    };
    let p = map_shared::<MidiFilter>("midi_filt", fd, !FILTER_FAILED.load(Relaxed));
    if p.is_null() {
        FILTER_FAILED.store(true, Relaxed); // full disk: not a line every 2 s
        return;
    }
    // SAFETY: p = fresh mapping of a whole MidiFilter, page aligned, read-write. raw access only.
    let enabled = unsafe {
        if ptr::read_volatile(&raw const (*p).magic) != MIDI_FILT_MAGIC {
            ptr::write_bytes(p, 0, 1);
            ptr::write_volatile(&raw mut (*p).magic, MIDI_FILT_MAGIC);
        }
        ptr::read_volatile(&raw const (*p).enabled)
    };
    FILTER.store(p, Release);
    let how = if FILTER_FAILED.swap(false, Relaxed) {
        "recovered"
    } else {
        "initialized"
    };
    logf!(
        "midi_filt: {how} at {} (enabled={enabled})\n",
        shown(FILTER_FILE)
    );
}

pub fn has_filter() -> bool {
    there(&FILTER).is_some()
}

/// copy of midiflt, only when the filter is on.
pub fn filter_on() -> Option<MidiFilter> {
    let p = there(&FILTER)?;
    // SAFETY: mapping of a whole MidiFilter. volatile copy: other process writes any time,
    // every bit pattern is a good value.
    unsafe { (ptr::read_volatile(&raw const (*p).enabled) != 0).then(|| ptr::read_volatile(p)) }
}

/// map midipass if push-manager made it. too short: not safe to map, later again.
pub fn pass_init() {
    let _whole = NoCancel::new();
    let Some(fd) = real_open(c_path(PASS_FILE), O_RDONLY, 0) else {
        return;
    };
    let long_enough = |st: libc::stat| st.st_size as usize >= size_of::<MidiPass>();
    if !stat_of(fd.as_raw_fd()).is_some_and(long_enough) {
        return;
    }
    let p = map::<MidiPass>(&fd, libc::PROT_READ);
    if !p.is_null() {
        PASS.store(p, Release);
        logf!("midi_pass: mapped {}\n", shown(PASS_FILE));
    }
}

/// copy of midipass. magic not checked here.
pub fn pass() -> Option<MidiPass> {
    // SAFETY: read-only mapping of a whole MidiPass. volatile copy, as filter_on.
    there(&PASS).map(|p| unsafe { ptr::read_volatile(p) })
}

// --- lights ---

/// start of boot_id, as a number. 0: cannot read.
fn boot() -> u32 {
    let mut id = [0u8; 8];
    real_open(c"/proc/sys/kernel/random/boot_id", O_RDONLY, 0)
        .filter(|fd| read_start(fd, &mut id) == id.len())
        .and_then(|_| u32::from_str_radix(str::from_utf8(&id).ok()?, 16).ok())
        .unwrap_or(0)
}

/// empty at each start: a new Push3 has sent no light yet. best effort, as mirror.
pub fn lights_init() {
    let _whole = NoCancel::new();
    let Some(fd) = open_shared(LIGHTS_FILE) else {
        logf!("lights: open failed: {}\n", shown(LIGHTS_FILE));
        return;
    };
    let p = map_shared::<Lights>("lights", fd, true);
    if p.is_null() {
        return;
    }
    // SAFETY: p = fresh mapping of a whole Lights, page aligned, read-write. raw access only.
    // magic last: who reads before that sees no lights.
    unsafe {
        word(&raw mut (*p).magic).store(0, SeqCst);
        ptr::write_bytes((&raw mut (*p).all).cast::<u32>(), 0, LIGHT_COUNT);
        ptr::write_volatile(&raw mut (*p).version, LIGHTS_VERSION);
        ptr::write_volatile(&raw mut (*p).pid, ids().0 as u32);
        ptr::write_volatile(&raw mut (*p).boot, boot());
        word(&raw mut (*p).magic).store(LIGHTS_MAGIC, Release);
    }
    LIGHTS.store(p, Release);
    logf!("lights: ready at {}\n", shown(LIGHTS_FILE));
}

/// Push3 sends this light. place: as in push_shm::Lights.
pub fn light(place: usize, channel: u8, value: u8) {
    let Some(p) = there(&LIGHTS).filter(|_| place < LIGHT_COUNT) else {
        return;
    };
    // SAFETY: mapping of a whole Lights, place is inside `all`, checked above. aligned (offset 16).
    let word = unsafe { word((&raw mut (*p).all).cast::<u32>().add(place)) };
    word.store(light_after(word.load(Relaxed), channel, value), Relaxed);
}

/// lights are noted, now look at the filter. push-manager does it the other way round: filter off,
/// then lights. so it never misses one that we still hold back.
pub fn lights_noted() {
    fence(SeqCst);
}
