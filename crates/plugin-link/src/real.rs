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
        x_for_threads();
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

/// the plugin's window runs on our thread, and many plugins draw in one of their own (JUCE with OpenGL).
/// libX11 before 1.8 then ends Live, if nobody has told it before the plugin opens its connection. Live
/// does not. a connection that is open already stays as it was. more than once does nothing
fn x_for_threads() {
    // SAFETY: the system's own library, it stays open. XInitThreads takes nothing and gives a number
    unsafe {
        let x11 = libc::dlopen(c"libX11.so.6".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if x11.is_null() {
            return; // then the plugin does not use it
        }
        let init = libc::dlsym(x11, c"XInitThreads".as_ptr());
        if !init.is_null() {
            let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(init);
            init();
        }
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

/// the plugin's own window
pub struct View(Com<ViewV>);

const X11: &CStr = c"X11EmbedWindowID";

impl View {
    /// None: it has none, or none for X
    pub fn of(device: &Device) -> Option<View> {
        let c = &device.controller;
        // SAFETY: living object and a text. gives one reference or null. then a text again
        unsafe {
            let view = Com::<ViewV>::own((c.table().create_view)(c.me(), c"editor".as_ptr()))?;
            let fits = (view.table().supported)(view.me(), X11.as_ptr()) == OK;
            fits.then_some(View(view))
        }
    }

    pub fn size(&self) -> Option<(i32, i32)> {
        let mut rect = Rect::default();
        // SAFETY: living object, room for a rect
        let ok = unsafe { (self.0.table().get_size)(self.0.me(), &mut rect) } == OK;
        ok.then_some((rect.right - rect.left, rect.bottom - rect.top))
    }

    /// its window has this size now
    pub fn set_size(&self, width: i32, height: i32) {
        let mut rect = Rect {
            right: width,
            bottom: height,
            ..Rect::default()
        };
        // SAFETY: living object, a rect of ours
        unsafe { (self.0.table().on_size)(self.0.me(), &mut rect) };
    }

    pub fn set_frame(&self, frame: Option<&Frame>) {
        let frame = frame.map_or(null_mut(), |f| f.0.me());
        // SAFETY: living object. the frame is ours, or null
        unsafe { (self.0.table().set_frame)(self.0.me(), frame) };
    }

    /// false: it draws for one size only
    pub fn set_scale(&self, scale: f32) -> bool {
        let Some(sizes) = self.0.query::<ScaleV>(&SCALE) else {
            return false;
        };
        // SAFETY: living object
        unsafe { (sizes.table().set)(sizes.me(), scale) == OK }
    }

    /// `window`: of X, on the screen that the plugin itself draws on
    pub fn attach(&self, window: u32) -> bool {
        // SAFETY: living object. for X the parent is the number of a window, not an address
        unsafe { (self.0.table().attached)(self.0.me(), window as usize as Me, X11.as_ptr()) == OK }
    }

    pub fn remove(&self) {
        // SAFETY: living object
        unsafe { (self.0.table().removed)(self.0.me()) };
    }
}

/// what the plugin has asked our run loop for. its handlers are called on the link's thread only
pub trait Jobs: Send + Sync {
    fn add_fd(&self, fd: i32, handler: Com<FdHandlerV>);
    fn remove_fd(&self, handler: Me);
    fn add_timer(&self, handler: Com<TimerHandlerV>, ms: u64);
    fn remove_timer(&self, handler: Me);
    /// the plugin wants its window in this size
    fn want(&self, width: i32, height: i32);
}

pub fn fd_ready(handler: &Com<FdHandlerV>, fd: i32) {
    // SAFETY: living object of the plugin, on the thread that runs its window
    unsafe { (handler.table().ready)(handler.me(), fd) };
}

pub fn timer_fire(handler: &Com<TimerHandlerV>) {
    // SAFETY: as fd_ready
    unsafe { (handler.table().fire)(handler.me()) };
}

/// waits until one of `fds` has something, `most` at the longest. gives what poll says of each
pub fn wait(fds: &[i32], most: Option<std::time::Duration>) -> Vec<i16> {
    let one = |fd: &i32| libc::pollfd {
        fd: *fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut all: Vec<_> = fds.iter().map(one).collect();
    // up: a wait of 0 for a time that is not there yet would spin
    let ms = most.map_or(-1, |t| {
        i32::try_from(t.as_micros().div_ceil(1000)).unwrap_or(i32::MAX)
    });
    // SAFETY: `all` is ours and has that many entries
    let n = unsafe { libc::poll(all.as_mut_ptr(), all.len() as libc::nfds_t, ms) };
    if n < 0 {
        return vec![0; fds.len()]; // a signal
    }
    all.iter().map(|fd| fd.revents).collect()
}

pub const GONE: i16 = libc::POLLNVAL;

/// true: `fd` is a connection to an X screen
pub fn to_screen(fd: i32) -> bool {
    // SAFETY: zeroed is a valid sockaddr_un, and the kernel writes at most `size` bytes into it
    let (name, size) = unsafe {
        let mut name: libc::sockaddr_un = std::mem::zeroed();
        let mut size = size_of::<libc::sockaddr_un>() as libc::socklen_t;
        if libc::getpeername(fd, (&raw mut name).cast(), &raw mut size) != 0 {
            return false;
        }
        (name, size)
    };
    if i32::from(name.sun_family) != libc::AF_UNIX {
        return false;
    }
    let most = (size as usize).saturating_sub(size_of::<libc::sa_family_t>());
    let path: Vec<u8> = name.sun_path.iter().take(most).map(|c| *c as u8).collect();
    // also the one without a file: it starts with a 0
    let path = path.strip_prefix(&[0]).unwrap_or(&path);
    path.starts_with(b"/tmp/.X11-unix/X")
}

/// IPlugFrame and IRunLoop in one object: the plugin asks the frame for the loop
#[repr(C)]
struct FrameObject {
    frame: *const FrameV,
    run: *const RunLoopV,
    refs: AtomicU32,
    jobs: std::sync::Arc<dyn Jobs>,
}

static FRAME_V: FrameV = FrameV {
    query: FrameObject::query,
    add_ref: FrameObject::add_ref,
    release: FrameObject::release,
    resize: FrameObject::resize,
};

static RUN_LOOP_V: RunLoopV = RunLoopV {
    query: FrameObject::loop_query,
    add_ref: FrameObject::loop_add_ref,
    release: FrameObject::loop_release,
    add_fd: FrameObject::add_fd,
    remove_fd: FrameObject::remove_fd,
    add_timer: FrameObject::add_timer,
    remove_timer: FrameObject::remove_timer,
};

/// our side of the plugin's window
pub struct Frame(Com<FrameV>);

impl Frame {
    pub fn new(jobs: std::sync::Arc<dyn Jobs>) -> Frame {
        let it = FrameObject {
            frame: &FRAME_V,
            run: &RUN_LOOP_V,
            refs: AtomicU32::new(1),
            jobs,
        };
        // SAFETY: starts with its table. the one reference goes to Com
        Frame(unsafe { Com::own(Box::into_raw(Box::new(it)).cast()) }.expect("not null"))
    }
}

impl FrameObject {
    /// # Safety
    /// `me` is a living FrameObject
    unsafe fn of<'a>(me: Me) -> &'a FrameObject {
        // SAFETY: caller promises
        unsafe { &*me.cast() }
    }

    /// # Safety
    /// `me` is the run loop of a living FrameObject: the address of its second field
    unsafe fn whole(me: Me) -> Me {
        // SAFETY: repr(C), so the object starts one pointer before
        unsafe { me.cast::<*const RunLoopV>().sub(1).cast() }
    }

    unsafe extern "C-unwind" fn query(me: Me, id: *const Id, out: *mut Me) -> Res {
        // SAFETY: rules of FUnknown: id and out are good, me is alive
        unsafe {
            *out = match *id {
                FRAME | UNKNOWN => me,
                RUN_LOOP => (&raw const FrameObject::of(me).run).cast_mut().cast(),
                _ => {
                    *out = null_mut();
                    return NO_INTERFACE;
                }
            };
            FrameObject::add_ref(me);
        }
        OK
    }

    unsafe extern "C-unwind" fn add_ref(me: Me) -> u32 {
        // SAFETY: called on a living object
        unsafe { FrameObject::of(me) }
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }

    unsafe extern "C-unwind" fn release(me: Me) -> u32 {
        // SAFETY: called on a living object. the last one frees it
        unsafe {
            let left = FrameObject::of(me).refs.fetch_sub(1, Ordering::AcqRel) - 1;
            if left == 0 {
                drop(Box::from_raw(me.cast::<FrameObject>()));
            }
            left
        }
    }

    unsafe extern "C-unwind" fn resize(me: Me, _view: Me, rect: *mut Rect) -> Res {
        // SAFETY: me is alive, rect is null or good
        unsafe {
            let Some(rect) = rect.as_ref() else {
                return BAD_ARGUMENT;
            };
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            FrameObject::of(me).jobs.want(width, height);
        }
        OK
    }

    unsafe extern "C-unwind" fn loop_query(me: Me, id: *const Id, out: *mut Me) -> Res {
        // SAFETY: me is our run loop
        unsafe { FrameObject::query(FrameObject::whole(me), id, out) }
    }

    unsafe extern "C-unwind" fn loop_add_ref(me: Me) -> u32 {
        // SAFETY: me is our run loop
        unsafe { FrameObject::add_ref(FrameObject::whole(me)) }
    }

    unsafe extern "C-unwind" fn loop_release(me: Me) -> u32 {
        // SAFETY: me is our run loop
        unsafe { FrameObject::release(FrameObject::whole(me)) }
    }

    unsafe extern "C-unwind" fn add_fd(me: Me, handler: Me, fd: i32) -> Res {
        // SAFETY: me is our run loop. handler: null or the plugin's IEventHandler
        unsafe {
            let Some(handler) = Com::share(handler) else {
                return BAD_ARGUMENT;
            };
            FrameObject::of(FrameObject::whole(me))
                .jobs
                .add_fd(fd, handler);
        }
        OK
    }

    unsafe extern "C-unwind" fn remove_fd(me: Me, handler: Me) -> Res {
        // SAFETY: me is our run loop. the handler is only compared
        unsafe { FrameObject::of(FrameObject::whole(me)) }
            .jobs
            .remove_fd(handler);
        OK
    }

    unsafe extern "C-unwind" fn add_timer(me: Me, handler: Me, ms: u64) -> Res {
        // SAFETY: me is our run loop. handler: null or the plugin's ITimerHandler
        unsafe {
            let Some(handler) = Com::share(handler) else {
                return BAD_ARGUMENT;
            };
            FrameObject::of(FrameObject::whole(me))
                .jobs
                .add_timer(handler, ms);
        }
        OK
    }

    unsafe extern "C-unwind" fn remove_timer(me: Me, handler: Me) -> Res {
        // SAFETY: me is our run loop. the handler is only compared
        unsafe { FrameObject::of(FrameObject::whole(me)) }
            .jobs
            .remove_timer(handler);
        OK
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
