//! our calls into the real plugin and into Live.

use crate::com::*;
use crate::lock;
use std::ffi::{CStr, CString, c_void};
use std::mem::MaybeUninit;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::{Builder, JoinHandle};

/// the real plugin's file, open
pub struct Module(*mut c_void);

// SAFETY: a number for dlsym and dlclose, both work from every thread
unsafe impl Send for Module {}

impl Module {
    /// opens it and starts it as Live does
    pub fn open(path: &Path) -> Result<(Module, Com<FactoryV>), String> {
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        // SAFETY: Live loads the same file in the same way without us
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            // SAFETY: text or null, good until the next dl call of this thread
            let why = unsafe { libc::dlerror() };
            if why.is_null() {
                return Err("dlopen failed".into());
            }
            // SAFETY: not null
            return Err(unsafe { CStr::from_ptr(why) }.to_string_lossy().into());
        }
        let module = Module(handle);
        if let Some(entry) = module.find(c"ModuleEntry") {
            // SAFETY: type fixed by VST3
            let started = unsafe {
                let entry: unsafe extern "C-unwind" fn(*mut c_void) -> bool =
                    std::mem::transmute(entry);
                entry(handle)
            };
            if !started {
                module.unload();
                return Err("the plugin refuses to start".into());
            }
        }
        let factory = module.find(c"GetPluginFactory").and_then(|get| {
            // SAFETY: type fixed by VST3, gives us one reference
            unsafe {
                let get: unsafe extern "C-unwind" fn() -> Me = std::mem::transmute(get);
                Com::own(get())
            }
        });
        match factory {
            Some(factory) => Ok((module, factory)),
            None => {
                module.close();
                Err("the plugin has no factory".into())
            }
        }
    }

    fn find(&self, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: handle is open
        let at = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        (!at.is_null()).then_some(at)
    }

    pub fn close(self) {
        if let Some(exit) = self.find(c"ModuleExit") {
            // SAFETY: type fixed by VST3
            unsafe {
                let exit: unsafe extern "C-unwind" fn() -> bool = std::mem::transmute(exit);
                exit();
            }
        }
        self.unload();
    }

    fn unload(self) {
        // SAFETY: opened once, closed once
        unsafe { libc::dlclose(self.0) };
    }
}

/// the file that this code is in. it stays loaded from now on, whatever Live closes
pub fn own_file() -> Option<PathBuf> {
    let mut info = MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: an address in this file. info is filled when the answer is not 0, name is a text
    unsafe {
        if libc::dladdr(
            own_file as fn() -> Option<PathBuf> as *const c_void,
            info.as_mut_ptr(),
        ) == 0
        {
            return None;
        }
        let name = info.assume_init().dli_fname;
        if name.is_null() {
            return None;
        }
        libc::dlopen(
            name,
            libc::RTLD_NOW | libc::RTLD_NOLOAD | libc::RTLD_NODELETE,
        );
        let name = CStr::from_ptr(name).to_bytes().to_vec();
        Some(PathBuf::from(std::ffi::OsString::from_vec(name)))
    }
}

/// a thread that gets none of Live's signals
pub fn thread(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    // SAFETY: only this thread's mask, and it gets its old one back
    unsafe {
        let mut all = MaybeUninit::<libc::sigset_t>::zeroed();
        let mut old = MaybeUninit::<libc::sigset_t>::zeroed();
        libc::sigfillset(all.as_mut_ptr());
        libc::pthread_sigmask(libc::SIG_SETMASK, all.as_ptr(), old.as_mut_ptr());
        let made = Builder::new().name(name.into()).spawn(f);
        libc::pthread_sigmask(libc::SIG_SETMASK, old.as_ptr(), null_mut());
        made
    }
}

pub struct Parameter {
    pub id: u32,
    pub value: f64,
    pub name: String,
}

/// one device in Live: component and controller of the real plugin
pub struct Device {
    pub component: Com<ComponentV>,
    pub controller: Com<ControllerV>,
}

impl Device {
    pub fn state(&self) -> Vec<u8> {
        // SAFETY: living object, own stream
        Stream::filled(|s| unsafe { (self.component.table().get_state)(self.component.me(), s) })
    }

    pub fn controller_state(&self) -> Vec<u8> {
        // SAFETY: living object, own stream
        Stream::filled(|s| unsafe { (self.controller.table().get_state)(self.controller.me(), s) })
    }

    pub fn set_state(&self, state: &[u8]) {
        let stream = Stream::with(state.to_vec());
        // SAFETY: living object, own stream
        unsafe { (self.component.table().set_state)(self.component.me(), stream.me()) };
    }

    /// tells the controller the state of the component
    pub fn show_state(&self, state: &[u8]) {
        let stream = Stream::with(state.to_vec());
        // SAFETY: living object, own stream
        unsafe { (self.controller.table().set_component_state)(self.controller.me(), stream.me()) };
    }

    pub fn set(&self, id: u32, value: f64) {
        // SAFETY: living object
        unsafe { (self.controller.table().set)(self.controller.me(), id, value) };
    }

    fn infos(&self) -> impl Iterator<Item = Box<ParameterInfo>> {
        let (v, me) = (self.controller.table(), self.controller.me());
        // SAFETY: living object
        let count = unsafe { (v.count)(me) };
        (0..count).filter_map(move |n| {
            // SAFETY: numbers and texts, all may be zero. the plugin fills it
            unsafe {
                let mut info = Box::<ParameterInfo>::new_zeroed().assume_init();
                ((v.info)(me, n, &mut *info) == OK).then_some(info)
            }
        })
    }

    fn get(&self, id: u32) -> f64 {
        // SAFETY: living object
        unsafe { (self.controller.table().get)(self.controller.me(), id) }
    }

    /// number and value (its bits, to compare) of all, as the controller has them
    pub fn values(&self) -> Vec<(u32, u64)> {
        self.infos()
            .map(|i| (i.id, self.get(i.id).to_bits()))
            .collect()
    }

    pub fn parameters(&self) -> Vec<Parameter> {
        let name = |title: &[u16; 128]| -> String {
            let end = title.iter().position(|&c| c == 0).unwrap_or(title.len());
            let plain = |&c: &u16| match u8::try_from(c) {
                Ok(c @ 32..=126) => c as char,
                _ => '?',
            };
            title[..end].iter().map(plain).collect()
        };
        self.infos()
            .map(|i| Parameter {
                id: i.id,
                value: self.get(i.id),
                name: name(&i.title),
            })
            .collect()
    }
}

/// the plugin has a parameter with this number
pub fn has(controller: &Com<ControllerV>, id: u32) -> bool {
    let (v, me) = (controller.table(), controller.me());
    // SAFETY: living object. numbers and texts, all may be zero. the plugin fills it
    unsafe {
        let mut info = Box::<ParameterInfo>::new_zeroed().assume_init();
        (0..(v.count)(me)).any(|n| (v.info)(me, n, &mut *info) == OK && info.id == id)
    }
}

/// Live's side of an edit
#[derive(Clone)]
pub struct Host(Com<HandlerV>);

impl Host {
    /// # Safety
    /// `handler`: null or Live's IComponentHandler
    pub unsafe fn new(handler: Me) -> Option<Host> {
        // SAFETY: caller promises
        unsafe { Com::share(handler) }.map(Host)
    }

    pub fn begin(&self, id: u32) {
        // SAFETY: we hold it. Live takes edits from a second thread (seen in Live 12 on the Push)
        unsafe { (self.0.table().begin)(self.0.me(), id) };
    }

    pub fn change(&self, id: u32, value: f64) {
        // SAFETY: as begin
        unsafe { (self.0.table().perform)(self.0.me(), id, value) };
    }

    pub fn end(&self, id: u32) {
        // SAFETY: as begin
        unsafe { (self.0.table().end)(self.0.me(), id) };
    }

    /// Live reads all values again
    pub fn values_changed(&self) {
        // SAFETY: as begin
        unsafe { (self.0.table().restart)(self.0.me(), VALUES_CHANGED) };
    }
}

/// IBStream in memory. counted: a plugin may keep it
#[repr(C)]
struct Stream {
    table: *const StreamV,
    refs: AtomicU32,
    /// bytes, and where we are
    data: Mutex<(Vec<u8>, usize)>,
}

static STREAM_V: StreamV = StreamV {
    query: Stream::query,
    add_ref: Stream::add_ref,
    release: Stream::release,
    read: Stream::read,
    write: Stream::write,
    seek: Stream::seek,
    tell: Stream::tell,
};

impl Stream {
    fn with(data: Vec<u8>) -> Com<StreamV> {
        let it = Stream {
            table: &STREAM_V,
            refs: AtomicU32::new(1),
            data: Mutex::new((data, 0)),
        };
        // SAFETY: starts with its table. the one reference goes to Com
        unsafe { Com::own(Box::into_raw(Box::new(it)).cast()) }.expect("not null")
    }

    /// what `f` writes. nothing if it says no
    fn filled(f: impl FnOnce(Me) -> Res) -> Vec<u8> {
        let stream = Stream::with(Vec::new());
        if f(stream.me()) != OK {
            return Vec::new();
        }
        // SAFETY: made by with(), and we hold it
        std::mem::take(&mut lock(&unsafe { Stream::of(stream.me()) }.data).0)
    }

    /// # Safety
    /// `me` is a living Stream
    unsafe fn of<'a>(me: Me) -> &'a Stream {
        // SAFETY: caller promises
        unsafe { &*me.cast() }
    }

    unsafe extern "C-unwind" fn query(me: Me, id: *const Id, out: *mut Me) -> Res {
        // SAFETY: rules of FUnknown: id and out are good
        unsafe {
            if [STREAM, UNKNOWN].contains(&*id) {
                Stream::add_ref(me);
                *out = me;
                return OK;
            }
            *out = null_mut();
        }
        NO_INTERFACE
    }

    unsafe extern "C-unwind" fn add_ref(me: Me) -> u32 {
        // SAFETY: called on a living Stream
        unsafe { Stream::of(me) }
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }

    unsafe extern "C-unwind" fn release(me: Me) -> u32 {
        // SAFETY: called on a living Stream. the last one frees it
        unsafe {
            let left = Stream::of(me).refs.fetch_sub(1, Ordering::AcqRel) - 1;
            if left == 0 {
                drop(Box::from_raw(me.cast::<Stream>()));
            }
            left
        }
    }

    unsafe extern "C-unwind" fn read(me: Me, to: Me, count: i32, done: *mut i32) -> Res {
        // SAFETY: `to` has room for `count` bytes
        unsafe {
            let mut data = lock(&Stream::of(me).data);
            let (bytes, at) = &mut *data;
            let rest = bytes.get(*at..).unwrap_or_default();
            let n = rest.len().min(usize::try_from(count).unwrap_or(0));
            to.cast::<u8>().copy_from(rest.as_ptr(), n);
            *at += n;
            if !done.is_null() {
                *done = n as i32;
            }
        }
        OK
    }

    unsafe extern "C-unwind" fn write(me: Me, from: Me, count: i32, done: *mut i32) -> Res {
        // SAFETY: `from` has `count` bytes
        unsafe {
            let mut data = lock(&Stream::of(me).data);
            let (bytes, at) = &mut *data;
            let n = usize::try_from(count).unwrap_or(0);
            let end = at.saturating_add(n);
            if end > crate::wire::MOST {
                return FAILED;
            }
            if end > bytes.len() {
                bytes.resize(end, 0);
            }
            bytes.as_mut_ptr().add(*at).copy_from(from.cast(), n);
            *at = end;
            if !done.is_null() {
                *done = count.max(0);
            }
        }
        OK
    }

    unsafe extern "C-unwind" fn seek(me: Me, by: i64, from: i32, now: *mut i64) -> Res {
        // SAFETY: living Stream, `now` is null or good
        unsafe {
            let mut data = lock(&Stream::of(me).data);
            let start = match from {
                0 => 0,
                1 => data.1 as i64,
                2 => data.0.len() as i64,
                _ => return BAD_ARGUMENT,
            };
            let Ok(to) = usize::try_from(start.saturating_add(by)) else {
                return BAD_ARGUMENT;
            };
            data.1 = to;
            if !now.is_null() {
                *now = to as i64;
            }
        }
        OK
    }

    unsafe extern "C-unwind" fn tell(me: Me, now: *mut i64) -> Res {
        if now.is_null() {
            return BAD_ARGUMENT;
        }
        // SAFETY: living Stream
        unsafe { *now = lock(&Stream::of(me).data).1 as i64 };
        OK
    }
}

#[cfg(test)]
pub fn stream(data: Vec<u8>) -> Com<StreamV> {
    Stream::with(data)
}
