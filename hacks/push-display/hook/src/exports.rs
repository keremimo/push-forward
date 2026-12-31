//! the six functions Push3 calls instead of the real ones, and the way to the real ones.
//!
//! shape of each: hook part inside guard() (panic ends there, errno kept), then the real call,
//! once, with nothing of ours to clean up around it. "C-unwind": a thread that is cancelled inside
//! the real call unwinds through us, as it does through the C hook.
#![allow(unsafe_code)]

use crate::log::logf;
use crate::{plugins, shm, state};
use libc::{RTLD_NEXT, c_char, c_int, c_uchar, c_uint, c_void, mode_t, size_t, ssize_t};
use std::ffi::CStr;
use std::marker::PhantomData;
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};
use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering::*};

type BulkFn = unsafe extern "C-unwind" fn(
    *mut c_void,
    c_uchar,
    *mut c_uchar,
    c_int,
    *mut c_int,
    c_uint,
) -> c_int;
type SubmitFn = unsafe extern "C-unwind" fn(*mut Transfer) -> c_int;
type InputFn = unsafe extern "C-unwind" fn(*mut c_void, *mut *mut c_void) -> c_int;
type OpenFn = unsafe extern "C-unwind" fn(*const c_char, c_int, ...) -> c_int;
type WriteFn = unsafe extern "C-unwind" fn(c_int, *const c_void, size_t) -> ssize_t;

/// struct libusb_transfer, as far as we read it.
#[repr(C)]
pub struct Transfer {
    dev_handle: *mut c_void,
    flags: u8,
    endpoint: c_uchar,
    kind: c_uchar,
    timeout: c_uint,
    status: c_int,
    length: c_int,
    actual_length: c_int,
    callback: *mut c_void,
    user_data: *mut c_void,
    buffer: *mut c_uchar,
}

// --- the real functions ---

/// real function, looked up once. F: its type.
struct Real<F> {
    name: &'static CStr,
    at: AtomicPtr<c_void>,
    kind: PhantomData<F>,
}

impl<F: Copy> Real<F> {
    /// # Safety
    /// F: the C type of the function with this name.
    const unsafe fn new(name: &'static CStr) -> Self {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        Real {
            name,
            at: AtomicPtr::new(ptr::null_mut()),
            kind: PhantomData,
        }
    }

    /// null = nowhere. asked again next time.
    fn find(&self, lib: *mut c_void) -> *mut c_void {
        // SAFETY: lib is RTLD_NEXT or an open library, name ends with 0.
        let p = unsafe { libc::dlsym(lib, self.name.as_ptr()) };
        self.at.store(p, Relaxed);
        p
    }

    #[inline]
    fn get(&self) -> Option<F> {
        let mut p = self.at.load(Relaxed);
        if p.is_null() {
            p = self.find(RTLD_NEXT);
        }
        // SAFETY: not null, came from dlsym for this name, F is its type (new), same size (new).
        (!p.is_null()).then(|| unsafe { std::mem::transmute_copy::<*mut c_void, F>(&p) })
    }

    /// USB: program may load libusb itself, where RTLD_NEXT does not look.
    #[inline]
    fn get_usb(&self) -> Option<F> {
        self.get().or_else(|| {
            let path = c"/opt/push3/lib/libusb-1.0.so";
            // SAFETY: path ends with 0. same library Push3 loads.
            let lib = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
            if lib.is_null() || self.find(lib).is_null() {
                return None;
            }
            self.get()
        })
    }
}

// SAFETY (all five): type = signature in libusb.h, alsa/seq.h, fcntl.h, unistd.h.
static BULK: Real<BulkFn> = unsafe { Real::new(c"libusb_bulk_transfer") };
static SUBMIT: Real<SubmitFn> = unsafe { Real::new(c"libusb_submit_transfer") };
static INPUT: Real<InputFn> = unsafe { Real::new(c"snd_seq_event_input") };
static OPEN: Real<OpenFn> = unsafe { Real::new(c"open64") };
static WRITE: Real<WriteFn> = unsafe { Real::new(c"write") };

/// addresses for the first log line: bulk, submit, input.
pub fn find_real() -> [usize; 3] {
    [
        BULK.find(RTLD_NEXT),
        SUBMIT.find(RTLD_NEXT),
        INPUT.find(RTLD_NEXT),
    ]
    .map(|p| p as usize)
}

/// for hook's own files: past our own export.
pub fn real_open(path: &CStr, flags: c_int, mode: mode_t) -> Option<OwnedFd> {
    let open = OPEN.get()?;
    // SAFETY: path ends with 0. result is a new fd that nobody else has, or negative.
    unsafe { shm::owned(open(path.as_ptr(), flags, mode)) }
}

/// for the log. error: rest of the line is lost.
pub fn real_write_all(fd: &OwnedFd, mut text: &[u8]) {
    let Some(write) = WRITE.get() else { return };
    while !text.is_empty() {
        // SAFETY: kernel reads text.len() bytes of text.
        let n = unsafe { write(fd.as_raw_fd(), text.as_ptr().cast(), text.len()) };
        match usize::try_from(n) {
            Ok(n) if n > 0 => text = text.get(n..).unwrap_or_default(),
            _ => return,
        }
    }
}

// --- guard ---

/// default panic message goes to stderr by write(), so into our own write. silence it.
pub fn quiet_panics() {
    panic::set_hook(Box::new(|_| {}));
}

/// hook part of a call. panic ends here, Push3 goes on. errno as before.
/// a cancelled thread must not unwind through here (abort): what can be cancelled inside `part`
/// (open, read, write, close, sleep, syslog ...) runs under shm::NoCancel.
pub fn guard(name: &str, part: impl FnOnce()) {
    static TOLD: AtomicBool = AtomicBool::new(false);
    // SAFETY: address of this thread's errno, good as long as the thread.
    let errno = unsafe { libc::__errno_location() };
    // SAFETY: same.
    let before = unsafe { *errno };
    let done = panic::catch_unwind(AssertUnwindSafe(|| {
        let call = name != "start";
        if cfg!(feature = "through-test") && call {
            return;
        }
        if cfg!(feature = "panic-test") && call {
            let _put_back = shm::NoCancel::new(); // must come back in a panic too
            panic!("panic-test");
        }
        part();
    }));
    if done.is_err() && !TOLD.swap(true, Relaxed) {
        // log itself may be what panics: catch again
        let _ = panic::catch_unwind(|| logf!("panic in {name}: caught, real call goes on\n"));
    }
    // SAFETY: same.
    unsafe { *errno = before };
}

// --- load ---

#[used]
#[unsafe(link_section = ".init_array")]
static INIT: extern "C" fn() = {
    extern "C" fn init() {
        guard("start", state::start);
    }
    init
};

// --- USB ---

/// # Safety
/// data: null, or length bytes that the caller lets us read and write.
unsafe fn usb_part(name: &str, is_async: bool, endpoint: u8, data: *mut c_uchar, length: c_int) {
    let len = usize::try_from(length).unwrap_or(0);
    if data.is_null() || len == 0 {
        return;
    }
    guard(name, || {
        if endpoint == 0x01 {
            // SAFETY: caller. Push3 waits in this call, so nobody else uses the buffer.
            state::display_out(unsafe { std::slice::from_raw_parts_mut(data, len) });
        } else {
            // SAFETY: caller. first 4 bytes at most.
            let head = unsafe { std::slice::from_raw_parts(data, len.min(4)) };
            state::other_transfer(is_async, endpoint, head, length);
        }
    });
}

/// # Safety
/// as libusb.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn libusb_bulk_transfer(
    dev_handle: *mut c_void,
    endpoint: c_uchar,
    data: *mut c_uchar,
    length: c_int,
    actual_length: *mut c_int,
    timeout: c_uint,
) -> c_int {
    let Some(real) = BULK.get_usb() else {
        return -99; // LIBUSB_ERROR_OTHER
    };
    if state::active() {
        // SAFETY: caller gives length bytes at data, or null.
        unsafe { usb_part("libusb_bulk_transfer", false, endpoint, data, length) };
    }
    // SAFETY: arguments of the caller, unchanged.
    unsafe { real(dev_handle, endpoint, data, length, actual_length, timeout) }
}

/// # Safety
/// as libusb.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn libusb_submit_transfer(transfer: *mut Transfer) -> c_int {
    let Some(real) = SUBMIT.get_usb() else {
        return -99;
    };
    if state::active() && !transfer.is_null() {
        // SAFETY: not null, so a transfer the caller filled in. it has length bytes at buffer, or null.
        unsafe {
            let (endpoint, buffer) = ((*transfer).endpoint, (*transfer).buffer);
            let length = (*transfer).length;
            usb_part("libusb_submit_transfer", true, endpoint, buffer, length);
        }
    }
    // SAFETY: argument of the caller, unchanged.
    unsafe { real(transfer) }
}

// --- MIDI from Push's hardware ---

/// # Safety
/// as alsa-lib.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn snd_seq_event_input(
    seq: *mut c_void,
    ev: *mut *mut c_void,
) -> c_int {
    let Some(real) = INPUT.get() else { return -1 };
    // SAFETY: arguments of the caller, unchanged.
    let ret = unsafe { real(seq, ev) };
    if state::active() {
        guard("snd_seq_event_input", || {
            state::retry_filter();
            if ret < 0 || ev.is_null() {
                return;
            }
            // filter off: event is only read, to note which pads are down
            let filter = shm::filter_on();
            // SAFETY: ev not null and call went well: it holds null or the event alsa-lib gives us,
            // 28 bytes in its own buffer, ours until the next call on this seq.
            unsafe {
                let event = (*ev).cast::<u8>();
                if !event.is_null()
                    && !state::input(filter.as_ref(), &event.cast::<[u8; 28]>().read())
                {
                    event.write(0); // SND_SEQ_EVENT_NONE: RtMidi skips it
                }
            }
        });
    }
    ret
}

// --- open ---

/// # Safety
/// as open(2). mode: junk unless flags ask for it.
#[inline]
unsafe fn hooked_open(path: *const c_char, flags: c_int, mode: mode_t) -> c_int {
    // as C: O_TMPFILE has the O_DIRECTORY bit in it, so folder alone keeps the junk. real open64 drops it.
    let mode = if flags & (libc::O_CREAT | libc::O_TMPFILE) != 0 {
        mode
    } else {
        0
    };
    let Some(real) = OPEN.get() else { return -1 };
    if state::active() && flags & libc::O_ACCMODE == libc::O_RDONLY && !path.is_null() {
        // SAFETY: not null, so a C string, as open needs it.
        let name = unsafe { CStr::from_ptr(path) };
        if plugins::is_logging_file(name.to_bytes()) {
            let mut copy = None;
            guard("open", || copy = state::open_logging(name));
            if let Some(fd) = copy {
                return fd.into_raw_fd();
            }
        } else if plugins::is_browser_file(name.to_bytes()) {
            guard("open", state::browser_opened); // look only
        }
    }
    // SAFETY: path and flags of the caller, unchanged. mode always given: fine for open.
    unsafe { real(path, flags, mode) }
}

// C says `open(path, flags, ...)`. x86-64 and arm64 Linux pass a third argument the same way when it
// is a fixed one. not given = junk in the register, hooked_open drops it.

/// # Safety
/// as open(2).
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn open(path: *const c_char, flags: c_int, mode: mode_t) -> c_int {
    // SAFETY: caller.
    unsafe { hooked_open(path, flags, mode) }
}

/// # Safety
/// as open(2).
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn open64(path: *const c_char, flags: c_int, mode: mode_t) -> c_int {
    // SAFETY: caller.
    unsafe { hooked_open(path, flags, mode) }
}

// --- write: LEDs go straight to /dev/snd/seq ---

/// # Safety
/// as write(2).
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn write(fd: c_int, buf: *const c_void, n: size_t) -> ssize_t {
    let Some(real) = WRITE.get() else { return -1 };
    if state::active() && (28..=isize::MAX as usize).contains(&n) && !buf.is_null() {
        guard("write", || {
            // asked each time: a file number is used again for something else. few writes a second
            if !shm::is_sequencer(fd) {
                return;
            }
            // SAFETY: caller has n bytes at buf. sequencer: buffer of alsa-lib's output, plain
            // memory that is thrown away after this call. we change held events in place, as C.
            let events = unsafe { std::slice::from_raw_parts_mut(buf.cast_mut().cast(), n) };
            state::note_lights(events);
            if let Some(filter) = shm::filter_on() {
                state::led_write(&filter, events);
            }
        });
    }
    // SAFETY: arguments of the caller, unchanged.
    unsafe { real(fd, buf, n) }
}
