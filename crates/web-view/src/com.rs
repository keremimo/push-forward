//! COM objects by hand: a table of functions, a count, and our data. The plugin and we use them only on
//! the thread of its window.
//!
//! On 64-bit Windows the caller cleans up. So one function can stand for all methods that we do not
//! have, however many arguments they get.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};

pub type Raw = *mut c_void;
/// S_OK is 0, all below 0 is an error.
pub type Answer = i32;
pub const OK: Answer = 0;
pub const NOT_IMPLEMENTED: Answer = 0x8000_4001_u32 as i32;
pub const NO_INTERFACE: Answer = 0x8000_4002_u32 as i32;
pub const POINTER: Answer = 0x8000_4003_u32 as i32;
pub const NOT_FOUND: Answer = 0x8007_0490_u32 as i32;
pub const INVALID: Answer = 0x8007_0057_u32 as i32;

/// The number of an interface as Windows has it in memory.
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Guid(u32, u16, u16, [u8; 8]);

impl Guid {
    const fn new(n: u128) -> Guid {
        Guid(
            (n >> 96) as u32,
            (n >> 80) as u16,
            (n >> 64) as u16,
            (n as u64).to_be_bytes(),
        )
    }
}

const UNKNOWN: Guid = Guid::new(0x00000000_0000_0000_c000_000000000046);

/// Of one object: its interfaces, and the methods of the newest one after the three of all.
pub struct Names {
    pub ids: &'static [u128],
    pub methods: &'static [&'static str],
}

pub struct Kind {
    ids: Vec<Guid>,
    table: Vec<usize>,
}

/// A method of ours, for `Kind::new`.
#[macro_export]
macro_rules! ours {
    ($($name:literal => $f:expr),* $(,)?) => { &[$(($name, $f as *const () as usize)),*] };
}

impl Kind {
    /// T: the data of its objects.
    pub fn new<T>(names: &Names, ours: &[(&str, usize)]) -> Kind {
        let first = ours!["" => query, "" => add, "" => release::<T>];
        let mut table: Vec<_> = first.iter().map(|(_, f)| *f).collect();
        table.extend(names.methods.iter().map(|name| {
            let own = ours.iter().find(|(n, _)| n == name);
            own.map_or_else(|| other(name), |(_, f)| *f)
        }));
        debug_assert!(ours.iter().all(|(n, _)| names.methods.contains(n)));
        let mut ids: Vec<_> = names.ids.iter().map(|id| Guid::new(*id)).collect();
        ids.push(UNKNOWN);
        Kind { ids, table }
    }
}

/// For a method that we do not have.
fn other(name: &str) -> usize {
    if name.starts_with("add_") {
        listen as *const () as usize
    } else if name.starts_with("put_") || name.starts_with("remove_") {
        nothing as *const () as usize
    } else {
        missing as *const () as usize
    }
}

extern "system" fn nothing() -> Answer {
    OK
}

extern "system" fn missing() -> Answer {
    NOT_IMPLEMENTED
}

/// An event that never comes.
unsafe extern "system" fn listen(_: Raw, _: Raw, token: *mut i64) -> Answer {
    unsafe { put(token, 1) }
}

/// Into an address of the plugin.
///
/// # Safety
/// `to` is null or good for a T.
pub unsafe fn put<T>(to: *mut T, value: T) -> Answer {
    if to.is_null() {
        return POINTER;
    }
    unsafe { to.write(value) };
    OK
}

#[repr(C)]
struct Object<T> {
    table: *const usize,
    count: AtomicU32,
    kind: &'static Kind,
    data: T,
}

/// A new object with one count, which is the caller's.
pub fn make<T>(kind: &'static Kind, data: T) -> Com {
    let object = Object {
        table: kind.table.as_ptr(),
        count: AtomicU32::new(1),
        kind,
        data,
    };
    Com(Box::into_raw(Box::new(object)).cast())
}

/// # Safety
/// `this`: of `make` with the same T, and it lives as long as the answer is used.
pub unsafe fn data<'a, T>(this: Raw) -> &'a T {
    unsafe { &(*this.cast::<Object<T>>()).data }
}

/// Is it one of ours of this kind? A plugin can give back an object of its own.
///
/// # Safety
/// `com` holds a COM object.
pub unsafe fn data_of<'a, T>(com: &'a Com, kind: &'static Kind) -> Option<&'a T> {
    let table = unsafe { *com.0.cast::<*const usize>() };
    (table == kind.table.as_ptr()).then(|| unsafe { data(com.0) })
}

unsafe extern "system" fn query(this: Raw, id: *const Guid, out: *mut Raw) -> Answer {
    if id.is_null() || out.is_null() {
        return POINTER;
    }
    // the head is the same for each T
    let (object, id) = unsafe { (&*this.cast::<Object<()>>(), id.read_unaligned()) };
    if !object.kind.ids.contains(&id) {
        return unsafe { put(out, null_mut()).min(NO_INTERFACE) };
    }
    object.count.fetch_add(1, Ordering::Relaxed);
    unsafe { put(out, this) }
}

unsafe extern "system" fn add(this: Raw) -> u32 {
    let object = unsafe { &*this.cast::<Object<()>>() };
    object.count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release<T>(this: Raw) -> u32 {
    let object = this.cast::<Object<T>>();
    let left = unsafe { (*object).count.fetch_sub(1, Ordering::AcqRel) } - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(object) });
    }
    left
}

/// One count on an object, ours or the plugin's.
pub struct Com(Raw);

// SAFETY: other threads only carry it to the window's thread
unsafe impl Send for Com {}
unsafe impl Sync for Com {}

impl Com {
    /// # Safety
    /// `raw` is null or a COM object.
    pub unsafe fn of(raw: Raw) -> Option<Com> {
        (!raw.is_null()).then(|| {
            unsafe { method::<unsafe extern "system" fn(Raw) -> u32>(raw, 1)(raw) };
            Com(raw)
        })
    }

    pub fn raw(&self) -> Raw {
        self.0
    }

    /// For an answer: the plugin gets a count.
    pub fn give(self) -> Raw {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }

    /// Of a handler: its only method. Both arguments are pointers or numbers.
    ///
    /// # Safety
    /// It is a handler, and the arguments are what it wants.
    pub unsafe fn invoke(&self, a: Raw, b: Raw) -> Answer {
        type Invoke = unsafe extern "system" fn(Raw, Raw, Raw) -> Answer;
        unsafe { method::<Invoke>(self.0, 3)(self.0, a, b) }
    }
}

impl Clone for Com {
    fn clone(&self) -> Com {
        // SAFETY: we have a count on it
        unsafe { Com::of(self.0) }.unwrap_or(Com(null_mut()))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this count is ours
            unsafe { method::<unsafe extern "system" fn(Raw) -> u32>(self.0, 2)(self.0) };
        }
    }
}

/// # Safety
/// `object` is a COM object, and F the type of its method `number`.
pub unsafe fn method<F: Copy>(object: Raw, number: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    unsafe {
        let table = *object.cast::<*const F>();
        *table.add(number)
    }
}
