//! What we need of Windows.

use crate::com::{Answer, Com, OK, POINTER, Raw, method};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

pub type Window = usize;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

type Proc = unsafe extern "system" fn(Window, u32, usize, isize) -> isize;

#[repr(C)]
struct Class {
    style: u32,
    proc: Proc,
    extra: [i32; 2],
    instance: usize,
    icon: usize,
    cursor: usize,
    brush: usize,
    menu: *const u16,
    name: *const u16,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const Class) -> u16;
    fn CreateWindowExW(
        more: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Window,
        menu: usize,
        instance: usize,
        data: *const c_void,
    ) -> Window;
    fn DestroyWindow(window: Window) -> i32;
    fn DefWindowProcW(window: Window, message: u32, w: usize, l: isize) -> isize;
    fn SendMessageW(window: Window, message: u32, w: usize, l: isize) -> isize;
    fn PostMessageW(window: Window, message: u32, w: usize, l: isize) -> i32;
    fn SetTimer(window: Window, id: usize, every: u32, proc: *const c_void) -> usize;
    fn ClientToScreen(window: Window, point: *mut Point) -> i32;
    fn IsWindow(window: Window) -> i32;
    fn IsWindowVisible(window: Window) -> i32;
    fn GetAncestor(window: Window, which: u32) -> Window;
    fn GetWindowRect(window: Window, rect: *mut Rect) -> i32;
    fn GetWindowThreadProcessId(window: Window, process: *mut u32) -> u32;
    fn GetDpiForWindow(window: Window) -> u32;
    fn EnumWindows(each: unsafe extern "system" fn(Window, isize) -> i32, data: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleExW(flags: u32, name: *const c_void, module: *mut usize) -> i32;
    fn GetCurrentProcessId() -> u32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemAlloc(size: usize) -> *mut c_void;
}

#[link(name = "shlwapi")]
unsafe extern "system" {
    fn SHCreateMemStream(data: *const u8, size: u32) -> Raw;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        window: Window,
        verb: *const u16,
        file: *const u16,
        words: *const u16,
        folder: *const u16,
        show: i32,
    ) -> usize;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// # Safety
/// `text` is null or ends with 0.
pub unsafe fn text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let size = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, size) })
}

/// A copy that the plugin frees.
///
/// # Safety
/// `out` is null or good for a pointer.
pub unsafe fn give(out: *mut *mut u16, text: &str) -> Answer {
    if out.is_null() {
        return POINTER;
    }
    let text = wide(text);
    unsafe {
        let to = CoTaskMemAlloc(text.len() * 2).cast::<u16>();
        if !to.is_null() {
            to.copy_from_nonoverlapping(text.as_ptr(), text.len());
        }
        out.write(to);
    }
    OK
}

/// For a handler that gets a text.
pub fn with_text<T>(text: &str, f: impl FnOnce(*const u16) -> T) -> T {
    f(wide(text).as_ptr())
}

pub fn stream(data: &[u8]) -> Option<Com> {
    // SAFETY: it copies the data. We take over its one count
    unsafe {
        let raw = SHCreateMemStream(data.as_ptr(), data.len().try_into().ok()?);
        let com = Com::of(raw)?;
        method::<unsafe extern "system" fn(Raw) -> u32>(raw, 2)(raw);
        Some(com)
    }
}

/// All of an IStream from its start. More than `most` is cut.
///
/// # Safety
/// `from` is an IStream.
pub unsafe fn read(from: &Com, most: usize) -> Vec<u8> {
    type Read = unsafe extern "system" fn(Raw, *mut u8, u32, *mut u32) -> Answer;
    type Seek = unsafe extern "system" fn(Raw, i64, u32, *mut u64) -> Answer;
    let raw = from.raw();
    let (mut all, mut piece) = (Vec::new(), vec![0; 64 << 10]);
    unsafe {
        method::<Seek>(raw, 5)(raw, 0, 0, null_mut());
        while all.len() < most {
            let mut size = 0;
            let done =
                method::<Read>(raw, 3)(raw, piece.as_mut_ptr(), piece.len() as u32, &mut size);
            if done < 0 || size == 0 {
                break;
            }
            all.extend(&piece[..(size as usize).min(piece.len())]);
        }
    }
    all
}

/// The user's browser, as Wine finds it. Only for the web.
pub fn browse(address: &str) {
    if address.starts_with("https://") || address.starts_with("http://") {
        // SAFETY: both texts end with 0
        unsafe { ShellExecuteW(0, null(), wide(address).as_ptr(), null(), null(), 1) };
    }
}

/// The loader may throw us out when it does not know us. Our threads and windows need us.
pub fn stay() {
    let (mut module, here) = (0, stay as *const c_void);
    // SAFETY: 1: for ever, 4: by an address in it
    unsafe { GetModuleHandleExW(1 | 4, here, &mut module) };
}

const DO: u32 = 0x8001; // WM_APP + 1
const TIMER: u32 = 0x113;
type Job = Box<dyn FnOnce() + Send>;

/// A window that nobody sees: what we send to it runs on its thread, which is the one of the plugin's
/// window.
pub struct Door {
    window: Window,
}

struct Tick(Box<dyn Fn()>);

unsafe extern "system" fn proc(window: Window, message: u32, w: usize, l: isize) -> isize {
    match message {
        DO => {
            // SAFETY: from `on` or `later`, once
            let job = unsafe { Box::from_raw(l as *mut Job) };
            job();
            1
        }
        TIMER if w > 1 => {
            // SAFETY: from `every`, never freed
            unsafe { (*(w as *const Tick)).0() };
            0
        }
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

impl Door {
    /// On this thread.
    pub fn new() -> Door {
        static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
        let name = CLASS.get_or_init(|| {
            let name = wide("PushView");
            let class = Class {
                style: 0,
                proc,
                extra: [0; 2],
                instance: 0,
                icon: 0,
                cursor: 0,
                brush: 0,
                menu: null(),
                name: name.as_ptr(),
            };
            // SAFETY: Windows copies the class
            unsafe { RegisterClassW(&class) };
            name
        });
        const ONLY_MESSAGES: Window = -3_isize as usize;
        // SAFETY: the class is ours
        let window = unsafe {
            let none = null();
            CreateWindowExW(
                0,
                name.as_ptr(),
                none,
                0,
                0,
                0,
                0,
                0,
                ONLY_MESSAGES,
                0,
                0,
                null(),
            )
        };
        Door { window }
    }

    /// Now, and waits. false: its thread has ended.
    pub fn on(&self, job: impl FnOnce() + Send) -> bool {
        let job: Box<dyn FnOnce() + Send + '_> = Box::new(job);
        // SAFETY: we wait until it has run, so what it borrows lives
        let job: Job = unsafe { std::mem::transmute(job) };
        let job = Box::into_raw(Box::new(job));
        let done = unsafe { SendMessageW(self.window, DO, 0, job as isize) } == 1;
        if !done {
            // SAFETY: nobody has taken it
            drop(unsafe { Box::from_raw(job) });
        }
        done
    }

    /// When the thread has nothing else to do.
    pub fn later(&self, job: impl FnOnce() + Send + 'static) {
        let job: Job = Box::new(job);
        let job = Box::into_raw(Box::new(job));
        // SAFETY: as in `on`
        if unsafe { PostMessageW(self.window, DO, 0, job as isize) } == 0 {
            drop(unsafe { Box::from_raw(job) });
        }
    }

    /// Until the window goes.
    pub fn every(&self, milliseconds: u32, f: impl Fn() + 'static) {
        let tick = Box::leak(Box::new(Tick(Box::new(f)))) as *const Tick;
        // SAFETY: no function: a message comes
        unsafe { SetTimer(self.window, tick as usize, milliseconds, null()) };
    }

    pub fn close(&self) {
        // SAFETY: only its own thread can
        unsafe { DestroyWindow(self.window) };
    }
}

/// Where `rect` of `window` is on the screen. None: the window is gone.
pub fn on_screen(window: Window, rect: Rect) -> Option<Rect> {
    let mut at = Point::default();
    // SAFETY: a wrong number is an error
    if unsafe { IsWindow(window) == 0 || ClientToScreen(window, &mut at) == 0 } {
        return None;
    }
    Some(Rect {
        left: rect.left + at.x,
        top: rect.top + at.y,
        right: rect.right + at.x,
        bottom: rect.bottom + at.y,
    })
}

pub fn is_visible(window: Window) -> bool {
    // SAFETY: as above
    unsafe { IsWindowVisible(window) != 0 }
}

/// Points of the screen for each of a page.
pub fn scale(window: Window) -> f64 {
    // SAFETY: as above
    match unsafe { GetDpiForWindow(window) } {
        0 => 1.0,
        dpi => f64::from(dpi) / 96.0,
    }
}

struct Search {
    root: Window,
    process: u32,
    over: Rect,
    found: bool,
}

unsafe extern "system" fn look(window: Window, data: isize) -> i32 {
    // SAFETY: of `is_covered`, which waits for us
    let search = unsafe { &mut *(data as *mut Search) };
    let (mut process, mut rect) = (0, Rect::default());
    unsafe {
        GetWindowThreadProcessId(window, &mut process);
        if window == search.root || process != search.process || IsWindowVisible(window) == 0 {
            return 1;
        }
        GetWindowRect(window, &mut rect);
    }
    let over = &search.over;
    let wide = rect.right.min(over.right) - rect.left.max(over.left);
    let high = rect.bottom.min(over.bottom) - rect.top.max(over.top);
    // smaller ones are helpers that nobody should see
    search.found = wide > 8 && high > 8;
    i32::from(!search.found)
}

/// Does the plugin show another window there: a menu, or to choose a file?
pub fn is_covered(window: Window, over: Rect) -> bool {
    let mut search = Search {
        // SAFETY: a wrong number is an error
        root: unsafe { GetAncestor(window, 2) },
        process: unsafe { GetCurrentProcessId() },
        over,
        found: false,
    };
    // SAFETY: it has ended when this comes back
    unsafe { EnumWindows(look, &raw mut search as isize) };
    search.found
}
