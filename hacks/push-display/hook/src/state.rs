//! what hook does per call, once it runs inside Push3.
#![forbid(unsafe_code)]

use crate::line::{Addr, Hex4, HexEach};
use crate::log::logf;
use crate::{exports, frame, midi, plugins, shm};
use libc::{O_CLOEXEC, O_RDONLY, c_int, c_void};
use push_shm::{MODE_BAR, MODE_PASS, MODE_TAKEOVER};
use std::ffi::CStr;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// hands off the screen this long after load. taking it at once left the USB-A port dead.
const BOOT_GRACE_SECS: u32 = 8;
const SPLASH_SHOW_SECS: u32 = 3;
/// missing MIDI file: look again this often.
const RETRY_SECS: i64 = 2;
const LED_LOG_SECS: i64 = 10;

/// true only in Push3. children (launcher, web service) inherit LD_PRELOAD: there we only call through.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LOAD_TIME: AtomicI64 = AtomicI64::new(0);

/// a panic while locked: go on with what is there.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[inline]
pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

// --- start ---

fn is_push3() -> bool {
    let _whole = shm::NoCancel::new();
    let mut comm = [0u8; 63];
    let Some(fd) = exports::real_open(c"/proc/self/comm", O_RDONLY, 0) else {
        return false;
    };
    let n = shm::read_start(&fd, &mut comm);
    comm[..n].strip_suffix(b"\n").unwrap_or(&comm[..n]) == b"Push3"
}

pub fn start() {
    LOAD_TIME.store(shm::now(), Relaxed);
    let [bulk, submit, seq_input] = exports::find_real();
    if !is_push3() {
        return;
    }
    exports::quiet_panics();
    ACTIVE.store(true, Relaxed);
    shm::framebuf_init();
    if shm::mode().is_some() {
        shm::start_thread(splash);
    }
    shm::mirror_init();
    shm::filter_init();
    let (pid, uid) = shm::ids();
    logf!(
        "=== push_hook loaded: pid={pid} uid={uid} comm=Push3 bulk={} submit={} shm={} seq_input={} ===\n",
        Addr(bulk),
        Addr(submit),
        Addr(shm::framebuf_address()),
        Addr(seq_input),
    );
}

/// boot splash, after the quiet time. only if push-manager did not take the screen.
extern "C" fn splash(_: *mut c_void) -> *mut c_void {
    exports::guard("splash", || {
        let _whole = shm::NoCancel::new(); // sleep too: nobody has this thread's id anyway
        shm::sleep(BOOT_GRACE_SECS);
        if shm::mode() != Some(MODE_PASS) {
            return;
        }
        shm::set_mode(MODE_TAKEOVER);
        logf!("splash: grace elapsed, showing splash (takeover)\n");
        shm::sleep(SPLASH_SHOW_SECS);
        if shm::mode() == Some(MODE_TAKEOVER) {
            shm::set_mode(MODE_PASS);
            logf!("splash: done, mode=passthrough\n");
        }
    });
    std::ptr::null_mut()
}

// --- USB ---

static FRAME: Mutex<frame::Frame> = Mutex::new(frame::Frame::new());
static DISPLAY_FRAMES: AtomicU32 = AtomicU32::new(0);
static MIDI_IN: AtomicU32 = AtomicU32::new(0);
static MIDI_OUT: AtomicU32 = AtomicU32::new(0);
const MIDI_LOGGED: u32 = 50; // first of each way

/// piece for the screen: paint over it if a hack wants, copy to mirror. never empty.
pub fn display_out(data: &mut [u8]) {
    let mut frame = lock(&FRAME);
    let chunk = frame.next(data);
    if let frame::Chunk::Pixels { offset, .. } = chunk {
        let quiet = shm::now() - LOAD_TIME.load(Relaxed) < i64::from(BOOT_GRACE_SECS);
        match shm::mode() {
            Some(MODE_BAR) if !quiet => frame::overlay_bar(data, offset),
            Some(MODE_TAKEOVER) if !quiet => {
                let n = frame::takeover_len(offset, data.len());
                let ours = &mut data[..n];
                if shm::copy_picture(ours, offset) {
                    frame::shape(ours, offset);
                }
            }
            _ => {}
        }
    }
    shm::mirror_piece(data, chunk); // after paint: what panel shows
    // stops at max. C wraps after days and logs every piece again
    let n = DISPLAY_FRAMES.load(Relaxed);
    DISPLAY_FRAMES.store(n.saturating_add(1), Relaxed);
    let offset = frame.offset();
    drop(frame);

    if n < 3 {
        logf!(
            "DISPLAY ep=0x01 OUT len={:<7} frame={n:<5} offset={offset:<8} mode={} header=[{}]\n",
            data.len(),
            shm::mode().unwrap_or(99),
            HexEach(&data[..data.len().min(16)]),
        );
    }
}

/// not the screen: log the first few. `head`: first bytes, at most 4.
pub fn other_transfer(is_async: bool, endpoint: u8, head: &[u8], len: c_int) {
    let (count, way) = match endpoint {
        0x83 => (&MIDI_IN, "IN "),
        0x03 => (&MIDI_OUT, "OUT"),
        0x84 | 0x04 if !is_async => {
            if DISPLAY_FRAMES.load(Relaxed) < 5 {
                logf!(
                    "VENDOR  ep=0x{endpoint:02x}    len={len:<4} data=[{}]\n",
                    Hex4(head)
                );
            }
            return;
        }
        _ => return,
    };
    let n = count.load(Relaxed);
    if n < MIDI_LOGGED {
        count.store(n + 1, Relaxed);
        let tag = if is_async { "MIDI(async)" } else { "MIDI   " };
        logf!(
            "{tag} ep=0x{endpoint:02x} {way} len={len:<4} data=[{}]\n",
            Hex4(head)
        );
    }
}

// --- MIDI ---

static FILTER_RETRY: AtomicI64 = AtomicI64::new(0);
static PASS_RETRY: AtomicI64 = AtomicI64::new(0);

/// true at most once in RETRY_SECS.
fn due(next: &AtomicI64) -> bool {
    let now = shm::now();
    let at = next.load(Relaxed);
    now >= at
        && next
            .compare_exchange(at, now + RETRY_SECS, Relaxed, Relaxed)
            .is_ok()
}

pub fn retry_filter() {
    if !shm::has_filter() && due(&FILTER_RETRY) {
        shm::filter_init();
    }
}

fn pass(filter: &push_shm::MidiFilter) -> midi::Pass {
    let mut more = shm::pass();
    if more.is_none() && due(&PASS_RETRY) {
        shm::pass_init();
        more = shm::pass();
    }
    midi::Pass::new(filter, more.as_ref())
}

/// event from Push's hardware, filter on: does Live get it?
pub fn input_passes(filter: &push_shm::MidiFilter, event: &[u8; 28]) -> bool {
    midi::input_passes(&pass(filter), event)
}

// --- LEDs ---

const FD_CACHE: usize = 4096;
const SEQ: u8 = 1;
const OTHER: u8 = 2;
static FD_KIND: [AtomicU8; FD_CACHE] = [const { AtomicU8::new(0) }; FD_CACHE]; // 0 = not known
static LED_HELD: AtomicU64 = AtomicU64::new(0);
static LED_LOGGED: AtomicU64 = AtomicU64::new(0);
static LED_NEXT_LOG: AtomicI64 = AtomicI64::new(0);

/// sequencer? answer "no" is kept. "yes" is asked again each time: number may be closed and reused.
pub fn is_sequencer(fd: c_int) -> bool {
    let Some(kind) = usize::try_from(fd).ok().and_then(|fd| FD_KIND.get(fd)) else {
        return false;
    };
    if kind.load(Relaxed) == OTHER {
        return false;
    }
    let yes = shm::is_sequencer(fd);
    kind.store(if yes { SEQ } else { OTHER }, Relaxed);
    yes
}

/// Push3 lights LEDs while a hack owns the surface: hold back what is not left to Live.
pub fn led_write(filter: &push_shm::MidiFilter, events: &mut [u8]) {
    let new = midi::filter_write(&pass(filter), events) as u64;
    let held = LED_HELD.fetch_add(new, Relaxed) + new;
    let now = shm::now();
    if held != LED_LOGGED.load(Relaxed) && now >= LED_NEXT_LOG.load(Relaxed) {
        LED_NEXT_LOG.store(now + LED_LOG_SECS, Relaxed);
        LED_LOGGED.store(held, Relaxed);
        logf!("led_filter: {held} LED events held back so far\n");
    }
}

// --- Plugins category ---

const PLUGINS_FLAG: &CStr = c"/data/push-hack/hacks/push-display/show-plugins";
/// last word in the log about it. files are opened more than once: no line twice.
static PLUGINS_SAID: AtomicU8 = AtomicU8::new(0);
const HANDED_OUT: u8 = 1;
const NO_COPY: u8 = 2;
const NOT_SEEN: u8 = 3;
const WRITABLE: u8 = 4;

/// true: not the last word. now it is.
fn plugins_news(word: u8) -> bool {
    PLUGINS_SAID.swap(word, Relaxed) != word
}

/// Python's logging file with our script at its end, as a file in memory. None: caller opens the
/// real one.
pub fn open_logging(path: &CStr) -> Option<OwnedFd> {
    let _whole = shm::NoCancel::new();
    if !shm::exists(PLUGINS_FLAG) {
        return None;
    }
    // Python would write a compiled copy with our script to the disk
    if !plugins::cache_folders(path.to_bytes()).is_some_and(|f| !f.iter().any(|f| shm::writable(f)))
    {
        if plugins_news(WRITABLE) {
            logf!(
                "browser: Plugins category left alone (folder of Python's logging is writable)\n"
            );
        }
        return None;
    }
    let real = exports::real_open(path, O_RDONLY | O_CLOEXEC, 0)?;
    let copy = shm::read_whole(&real, plugins::LOGGING_MAX)
        .and_then(|code| plugins::with_script(&code))
        .and_then(|code| shm::memory_file(&code));
    drop(real);
    let now = if copy.is_some() { HANDED_OUT } else { NO_COPY };
    if plugins_news(now) {
        if copy.is_some() {
            logf!("browser: waiting for Push's browser\n");
        } else {
            logf!("browser: Plugins category left alone (Python's logging file not usable)\n");
        }
    }
    copy
}

/// Push3 loads its browser code, always the real one. logging came before it, or not at all
/// (other AbletonOS: other path, or a .pyc): say so once.
pub fn browser_opened() {
    let _whole = shm::NoCancel::new();
    if PLUGINS_SAID.load(Relaxed) == 0
        && shm::exists(PLUGINS_FLAG)
        && PLUGINS_SAID.swap(NOT_SEEN, Relaxed) == 0
    {
        logf!("browser: Plugins category left alone (Python's logging file not seen)\n");
    }
}
