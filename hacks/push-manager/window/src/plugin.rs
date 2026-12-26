//! The only file with `unsafe`: loads the plugin and speaks VST3 with it. All of it runs on the main
//! thread. Outside, everything is safe to call.
#![allow(unsafe_code, non_snake_case)]

use crate::link::Message;
use crate::screen::Screen;
use rustix::fd::{AsRawFd, BorrowedFd};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vst3::Steinberg::Linux::{
    FileDescriptor, IEventHandler, IEventHandlerTrait, IRunLoop, IRunLoopTrait, ITimerHandler,
    ITimerHandlerTrait, TimerInterval,
};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};

/// Samples of one block. It is never heard.
const FRAMES: usize = 64;
/// Edits that wait: a plugin that never lets us run must not fill the memory.
const EDITS: usize = 100_000;

// ---- what a plugin asks of us ----

/// All that a host is, in one object.
struct Host {
    screen: Rc<Screen>,
    edits: RefCell<Vec<Message>>,
    readers: RefCell<Vec<(ComPtr<IEventHandler>, FileDescriptor)>>,
    timers: RefCell<Vec<Timer>>,
}

#[derive(Clone)]
struct Timer {
    handler: ComPtr<ITimerHandler>,
    every: Duration,
    next: Instant,
}

impl Class for Host {
    type Interfaces = (IHostApplication, IComponentHandler, IPlugFrame, IRunLoop);
}

impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        let name = unsafe { &mut *name };
        name.fill(0);
        for (to, from) in name.iter_mut().zip("Push Manager".encode_utf16()) {
            *to = from;
        }
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        _iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        let wanted = unsafe { *cid.cast::<[u8; 16]>() };
        let made = if wanted == IMessage::IID {
            let message = ComWrapper::new(Note::default()).to_com_ptr::<IMessage>();
            message.map(|m| m.into_raw().cast())
        } else if wanted == IAttributeList::IID {
            let list = ComWrapper::new(List::default()).to_com_ptr::<IAttributeList>();
            list.map(|l| l.into_raw().cast())
        } else {
            None
        };
        unsafe { *obj = made.unwrap_or(null_mut()) };
        if made.is_some() {
            kResultOk
        } else {
            kNoInterface
        }
    }
}

impl Host {
    fn edit(&self, message: Message) -> tresult {
        let mut edits = self.edits.borrow_mut();
        if edits.len() < EDITS {
            edits.push(message);
        }
        kResultOk
    }
}

impl IComponentHandlerTrait for Host {
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        self.edit(Message::Begin(id))
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        self.edit(Message::Change(id, value.clamp(0.0, 1.0)))
    }

    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        self.edit(Message::End(id))
    }

    unsafe fn restartComponent(&self, _flags: int32) -> tresult {
        kResultOk
    }
}

impl IPlugFrameTrait for Host {
    unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        let (Some(view), Some(rect)) =
            (unsafe { ComRef::from_raw(view) }, unsafe { size.as_ref() })
        else {
            return kInvalidArgument;
        };
        self.screen
            .resize(rect.right - rect.left, rect.bottom - rect.top);
        unsafe { view.onSize(size) }
    }
}

impl IRunLoopTrait for Host {
    unsafe fn registerEventHandler(&self, h: *mut IEventHandler, fd: FileDescriptor) -> tresult {
        let Some(handler) = (unsafe { ComRef::from_raw(h) }) else {
            return kInvalidArgument;
        };
        self.readers.borrow_mut().push((handler.to_com_ptr(), fd));
        kResultOk
    }

    unsafe fn unregisterEventHandler(&self, h: *mut IEventHandler) -> tresult {
        // dropped after the borrow: its end can call us
        let gone: Vec<_> = self
            .readers
            .borrow_mut()
            .extract_if(.., |r| r.0.as_ptr() == h)
            .collect();
        if gone.is_empty() {
            kInvalidArgument
        } else {
            kResultOk
        }
    }

    unsafe fn registerTimer(&self, h: *mut ITimerHandler, ms: TimerInterval) -> tresult {
        let Some(handler) = (unsafe { ComRef::from_raw(h) }) else {
            return kInvalidArgument;
        };
        let every = Duration::from_millis(ms.clamp(1, 3_600_000));
        self.timers.borrow_mut().push(Timer {
            handler: handler.to_com_ptr(),
            every,
            next: Instant::now() + every,
        });
        kResultOk
    }

    unsafe fn unregisterTimer(&self, h: *mut ITimerHandler) -> tresult {
        let gone: Vec<_> = self
            .timers
            .borrow_mut()
            .extract_if(.., |t| t.handler.as_ptr() == h)
            .collect();
        if gone.is_empty() {
            kInvalidArgument
        } else {
            kResultOk
        }
    }
}

enum Item {
    Int(i64),
    Float(f64),
    Text(Vec<u16>),
    Bytes(Vec<u8>),
}

/// Attributes of a message between the two halves of a plugin.
#[derive(Default)]
struct List(RefCell<HashMap<CString, Item>>);

impl Class for List {
    type Interfaces = (IAttributeList,);
}

impl List {
    unsafe fn put(&self, id: *const c_char, item: Item) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.0
            .borrow_mut()
            .insert(unsafe { CStr::from_ptr(id) }.into(), item);
        kResultOk
    }

    unsafe fn get(&self, id: *const c_char, take: impl FnOnce(&Item) -> bool) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        let there = self
            .0
            .borrow()
            .get(unsafe { CStr::from_ptr(id) })
            .is_some_and(take);
        if there { kResultOk } else { kResultFalse }
    }
}

impl IAttributeListTrait for List {
    unsafe fn setInt(&self, id: *const c_char, value: int64) -> tresult {
        unsafe { self.put(id, Item::Int(value)) }
    }

    unsafe fn getInt(&self, id: *const c_char, value: *mut int64) -> tresult {
        let take = |item: &Item| match item {
            Item::Int(n) => {
                unsafe { *value = *n };
                true
            }
            _ => false,
        };
        unsafe { self.get(id, take) }
    }

    unsafe fn setFloat(&self, id: *const c_char, value: f64) -> tresult {
        unsafe { self.put(id, Item::Float(value)) }
    }

    unsafe fn getFloat(&self, id: *const c_char, value: *mut f64) -> tresult {
        let take = |item: &Item| match item {
            Item::Float(n) => {
                unsafe { *value = *n };
                true
            }
            _ => false,
        };
        unsafe { self.get(id, take) }
    }

    unsafe fn setString(&self, id: *const c_char, string: *const TChar) -> tresult {
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut n = 0;
        while unsafe { *string.add(n) } != 0 {
            n += 1;
        }
        let text = unsafe { std::slice::from_raw_parts(string, n) }.to_vec();
        unsafe { self.put(id, Item::Text(text)) }
    }

    unsafe fn getString(&self, id: *const c_char, string: *mut TChar, size: uint32) -> tresult {
        let take = |item: &Item| match item {
            Item::Text(text) if size >= 2 => {
                let n = text.len().min(size as usize / 2 - 1);
                unsafe {
                    text.as_ptr().copy_to_nonoverlapping(string, n);
                    *string.add(n) = 0;
                }
                true
            }
            _ => false,
        };
        unsafe { self.get(id, take) }
    }

    unsafe fn setBinary(&self, id: *const c_char, data: *const c_void, size: uint32) -> tresult {
        if data.is_null() && size > 0 {
            return kInvalidArgument;
        }
        let bytes = match size {
            0 => Vec::new(),
            n => unsafe { std::slice::from_raw_parts(data.cast::<u8>(), n as usize) }.to_vec(),
        };
        unsafe { self.put(id, Item::Bytes(bytes)) }
    }

    unsafe fn getBinary(
        &self,
        id: *const c_char,
        data: *mut *const c_void,
        size: *mut uint32,
    ) -> tresult {
        // good until the next setBinary of this name, as with any host
        let take = |item: &Item| match item {
            Item::Bytes(bytes) => {
                unsafe {
                    *data = bytes.as_ptr().cast();
                    *size = bytes.len() as uint32;
                }
                true
            }
            _ => false,
        };
        unsafe { self.get(id, take) }
    }
}

struct Note {
    id: RefCell<CString>,
    list: ComPtr<IAttributeList>,
}

impl Default for Note {
    fn default() -> Note {
        let list = ComWrapper::new(List::default()).to_com_ptr();
        Note {
            id: RefCell::default(),
            list: list.expect("List has it"),
        }
    }
}

impl Class for Note {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Note {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.borrow().as_ptr()
    }

    unsafe fn setMessageID(&self, id: FIDString) {
        if !id.is_null() {
            *self.id.borrow_mut() = unsafe { CStr::from_ptr(id) }.into();
        }
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.list.as_ptr() // not counted, as the SDK says
    }
}

/// A state in memory.
#[derive(Default)]
struct Memory {
    data: RefCell<Vec<u8>>,
    at: Cell<usize>,
}

impl Class for Memory {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for Memory {
    unsafe fn read(&self, to: *mut c_void, most: int32, done: *mut int32) -> tresult {
        let data = self.data.borrow();
        let rest = data.get(self.at.get()..).unwrap_or(&[]);
        let n = rest.len().min(most.max(0) as usize);
        unsafe { rest.as_ptr().copy_to_nonoverlapping(to.cast(), n) };
        self.at.set(self.at.get() + n);
        if let Some(done) = unsafe { done.as_mut() } {
            *done = n as int32;
        }
        kResultOk
    }

    unsafe fn write(&self, from: *mut c_void, size: int32, done: *mut int32) -> tresult {
        let (mut data, at, n) = (self.data.borrow_mut(), self.at.get(), size.max(0) as usize);
        if data.len() < at + n {
            data.resize(at + n, 0);
        }
        unsafe {
            from.cast::<u8>()
                .copy_to_nonoverlapping(data[at..].as_mut_ptr(), n)
        };
        self.at.set(at + n);
        if let Some(done) = unsafe { done.as_mut() } {
            *done = size;
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let from = match mode {
            0 => 0,
            1 => self.at.get() as i64,
            _ => self.data.borrow().len() as i64,
        };
        // no plugin has a state of 1 GB: else a wrong number would take all memory at a write
        let at = from.saturating_add(pos).clamp(0, 1 << 30);
        self.at.set(at as usize);
        if let Some(result) = unsafe { result.as_mut() } {
            *result = at;
        }
        kResultOk
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        unsafe { *pos = self.at.get() as i64 };
        kResultOk
    }
}

fn memory(data: &[u8]) -> (ComWrapper<Memory>, ComPtr<IBStream>) {
    let all = ComWrapper::new(Memory {
        data: RefCell::new(data.into()),
        at: Cell::new(0),
    });
    let stream = all.to_com_ptr().expect("Memory has it");
    (all, stream)
}

/// Host of the hidden copy: hears nothing. Nobody turns a knob there.
struct Deaf;

impl Class for Deaf {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for Deaf {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn performEdit(&self, _: ParamID, _: ParamValue) -> tresult {
        kResultOk
    }

    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn restartComponent(&self, _: int32) -> tresult {
        kResultOk
    }
}

/// Changes of parameters for one block: one value for each.
#[derive(Default)]
struct Changes(RefCell<Vec<ComWrapper<Queue>>>);

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

struct Queue(ParamID, Cell<ParamValue>);

impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl Changes {
    fn add(&self, id: ParamID, value: ParamValue) {
        let mut all = self.0.borrow_mut();
        match all.iter().find(|q| q.0 == id) {
            Some(queue) => queue.1.set(value),
            None => all.push(ComWrapper::new(Queue(id, Cell::new(value)))),
        }
    }
}

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.0.borrow().len() as int32
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        let all = self.0.borrow();
        let queue = usize::try_from(index).ok().and_then(|i| all.get(i));
        queue
            .and_then(|q| q.as_com_ref())
            .map_or(null_mut(), |q| q.as_ptr())
    }

    unsafe fn addParameterData(&self, _: *const ParamID, _: *mut int32) -> *mut IParamValueQueue {
        null_mut() // it is only read
    }
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.0
    }

    unsafe fn getPointCount(&self) -> int32 {
        1
    }

    unsafe fn getPoint(&self, i: int32, at: *mut int32, value: *mut ParamValue) -> tresult {
        if i != 0 {
            return kInvalidArgument;
        }
        unsafe {
            *at = 0;
            *value = self.1.get();
        }
        kResultOk
    }

    unsafe fn addPoint(&self, _: int32, _: ParamValue, _: *mut int32) -> tresult {
        kNotImplemented
    }
}

/// What a plugin reports while it runs, like a meter. We do not need it, but some do not ask if there is a list.
struct Unheard(ComWrapper<UnheardQueue>);

struct UnheardQueue;

impl Class for Unheard {
    type Interfaces = (IParameterChanges,);
}

impl Class for UnheardQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParameterChangesTrait for Unheard {
    unsafe fn getParameterCount(&self) -> int32 {
        0
    }

    unsafe fn getParameterData(&self, _: int32) -> *mut IParamValueQueue {
        null_mut()
    }

    unsafe fn addParameterData(&self, _: *const ParamID, at: *mut int32) -> *mut IParamValueQueue {
        if let Some(at) = unsafe { at.as_mut() } {
            *at = 0;
        }
        self.0.as_com_ref().map_or(null_mut(), |q| q.as_ptr())
    }
}

impl IParamValueQueueTrait for UnheardQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        0
    }

    unsafe fn getPointCount(&self) -> int32 {
        0
    }

    unsafe fn getPoint(&self, _: int32, _: *mut int32, _: *mut ParamValue) -> tresult {
        kInvalidArgument
    }

    unsafe fn addPoint(&self, _: int32, _: ParamValue, at: *mut int32) -> tresult {
        if let Some(at) = unsafe { at.as_mut() } {
            *at = 0;
        }
        kResultOk
    }
}

/// No notes. Some plugins do not ask if there is a list.
struct NoEvents;

impl Class for NoEvents {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for NoEvents {
    unsafe fn getEventCount(&self) -> int32 {
        0
    }

    unsafe fn getEvent(&self, _: int32, _: *mut Event) -> tresult {
        kInvalidArgument
    }

    unsafe fn addEvent(&self, _: *mut Event) -> tresult {
        kNotImplemented
    }
}

// ---- what we ask of a plugin ----

/// Runs a component for one short block: many plugins take a parameter only there.
struct Runner {
    processor: ComPtr<IAudioProcessor>,
    changes: ComWrapper<Changes>,
    events: ComWrapper<NoEvents>,
    unheard: ComWrapper<Unheard>,
    /// channels of each bus: inputs, outputs
    buses: [Vec<usize>; 2],
    at: i64,
}

impl Runner {
    fn start(component: &ComPtr<IComponent>) -> Option<Runner> {
        let processor = component.cast::<IAudioProcessor>()?;
        let mut buses = [Vec::new(), Vec::new()];
        unsafe {
            let mut setup = ProcessSetup {
                processMode: ProcessModes_::kRealtime as int32,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32 as int32,
                maxSamplesPerBlock: FRAMES as int32,
                sampleRate: 48_000.0,
            };
            processor.setupProcessing(&mut setup);
            let audio = MediaTypes_::kAudio as MediaType;
            for (direction, buses) in buses.iter_mut().enumerate() {
                let direction = direction as BusDirection;
                for i in 0..component.getBusCount(audio, direction) {
                    let mut info: BusInfo = std::mem::zeroed();
                    component.getBusInfo(audio, direction, i, &mut info);
                    component.activateBus(audio, direction, i, u8::from(i == 0));
                    buses.push(info.channelCount.clamp(0, 64) as usize);
                }
            }
            component.activateBus(MediaTypes_::kEvent as MediaType, 0, 0, 1);
            component.setActive(1);
            processor.setProcessing(1);
        }
        Some(Runner {
            processor,
            changes: ComWrapper::new(Changes::default()),
            events: ComWrapper::new(NoEvents),
            unheard: ComWrapper::new(Unheard(ComWrapper::new(UnheardQueue))),
            buses,
            at: 0,
        })
    }

    fn run(&mut self) {
        let mut sound = vec![[0f32; FRAMES]; self.buses.iter().flatten().sum()];
        let mut channels: Vec<*mut f32> = sound.iter_mut().map(|c| c.as_mut_ptr()).collect();
        let mut next = channels.as_mut_ptr();
        let mut buffers = self.buses.each_ref().map(|buses| {
            let bus = |n: &usize| {
                let first = next;
                next = unsafe { next.add(*n) }; // inside, or one behind the last
                AudioBusBuffers {
                    numChannels: *n as int32,
                    silenceFlags: 0,
                    __field0: AudioBusBuffers__type0 {
                        channelBuffers32: first,
                    },
                }
            };
            buses.iter().map(bus).collect::<Vec<_>>()
        });
        let [inputs, outputs] = &mut buffers;
        unsafe {
            let mut context: ProcessContext = std::mem::zeroed();
            context.sampleRate = 48_000.0;
            context.tempo = 120.0;
            context.state = ProcessContext_::StatesAndFlags_::kTempoValid as uint32;
            (context.timeSigNumerator, context.timeSigDenominator) = (4, 4);
            context.projectTimeSamples = self.at;
            let changes = self.changes.as_com_ref::<IParameterChanges>();
            let events = self.events.as_com_ref::<IEventList>();
            let unheard = self.unheard.as_com_ref::<IParameterChanges>();
            let mut data = ProcessData {
                processMode: ProcessModes_::kRealtime as int32,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32 as int32,
                numSamples: FRAMES as int32,
                numInputs: inputs.len() as int32,
                numOutputs: outputs.len() as int32,
                inputs: inputs.as_mut_ptr(),
                outputs: outputs.as_mut_ptr(),
                inputParameterChanges: changes.map_or(null_mut(), |c| c.as_ptr()),
                outputParameterChanges: unheard.map_or(null_mut(), |c| c.as_ptr()),
                inputEvents: events.map_or(null_mut(), |e| e.as_ptr()),
                outputEvents: events.map_or(null_mut(), |e| e.as_ptr()),
                processContext: &mut context,
            };
            self.processor.process(&mut data);
        }
        self.at += FRAMES as i64;
        self.changes.0.borrow_mut().clear();
    }
}

struct Component {
    is: ComPtr<IComponent>,
    runner: Option<Runner>,
}

impl Component {
    fn state(&self) -> Vec<u8> {
        let (all, stream) = memory(&[]);
        unsafe { self.is.getState(stream.as_ptr()) };
        all.data.take()
    }

    fn set_state(&self, state: &[u8]) {
        let (_all, stream) = memory(state);
        unsafe { self.is.setState(stream.as_ptr()) };
    }

    fn change(&self, id: u32, value: f64) {
        if let Some(runner) = &self.runner {
            runner.changes.add(id, value);
        }
    }

    fn run(&mut self) {
        if let Some(runner) = &mut self.runner {
            runner.run();
        }
    }
}

pub struct Plugin {
    /// of its window, before we asked for another size
    pub natural: (i32, i32),
    /// Of a new window, before a state came.
    first: (i32, i32),
    /// Its size is not the natural one, because we asked.
    pub scaled: Cell<bool>,
    /// Through yabridge. Windows says how large it draws, in the registry (window/wine.rs in the daemon).
    /// It loses our scale again, and its second start would find a screen too small for it.
    pub windows: bool,
    pub name: String,
    class: TUID,
    factory: ComPtr<IPluginFactory>,
    host: ComWrapper<Host>,
    window: Component,
    /// Gets only parameters, see compare.rs. Only with a link.
    hidden: Option<Component>,
    deaf: ComWrapper<Deaf>,
    controller: ComPtr<IEditController>,
    separate: bool,
    view: Option<ComPtr<IPlugView>>,
    exit: Option<unsafe extern "C" fn() -> bool>,
}

/// From a library that stays until our end. None: not there.
unsafe fn symbol<F: Copy>(library: *mut c_void, name: &CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    let found = unsafe { libc::dlsym(library, name.as_ptr()) };
    (!found.is_null()).then(|| unsafe { std::mem::transmute_copy(&found) })
}

fn open_library(path: &OsStr) -> Result<*mut c_void, String> {
    let path = CString::new(path.as_bytes()).map_err(|e| e.to_string())?;
    let library = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) };
    if !library.is_null() {
        return Ok(library);
    }
    let why = unsafe { libc::dlerror() };
    if why.is_null() {
        return Err("it cannot be loaded".into());
    }
    Err(unsafe { CStr::from_ptr(why) }
        .to_string_lossy()
        .into_owned())
}

unsafe extern "C" fn x_error(_: *mut c_void, _: *mut c_void) -> i32 {
    0
}

unsafe extern "C" fn x_gone(_: *mut c_void) -> i32 {
    unsafe { libc::_exit(0) } // the screen has ended, and so do we
}

/// Without it, libX11 ends us at the first small mistake of the plugin.
fn prepare_x() {
    type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
    type Gone = unsafe extern "C" fn(*mut c_void) -> i32;
    let Ok(x11) = open_library(OsStr::new("libX11.so.6")) else {
        return; // then the plugin does not use it
    };
    unsafe {
        // first of all calls. libX11 before 1.8 does not do it alone, and plugins use more threads
        if let Some(threads) = symbol::<unsafe extern "C" fn() -> i32>(x11, c"XInitThreads") {
            threads();
        }
        if let Some(set) = symbol::<unsafe extern "C" fn(Handler)>(x11, c"XSetErrorHandler") {
            set(x_error);
        }
        if let Some(set) = symbol::<unsafe extern "C" fn(Gone)>(x11, c"XSetIOErrorHandler") {
            set(x_gone);
        }
    }
}

/// Only when nobody else wants the processor. Our children and later threads have it too.
pub fn be_idle() {
    let none = libc::sched_param { sched_priority: 0 };
    unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &none) };
}

/// In the page, in real pixels.
#[derive(Clone, Copy)]
pub struct Room {
    pub width: f64,
    pub height: f64,
    /// real pixels for one of the page
    pub scale: f64,
}

fn size(view: &ComPtr<IPlugView>) -> (i32, i32) {
    let mut size = ViewRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { view.getSize(&mut size) };
    (size.right - size.left, size.bottom - size.top)
}

fn is_empty((width, height): (i32, i32)) -> bool {
    width < 1 || height < 1
}

fn rect((right, bottom): (i32, i32)) -> ViewRect {
    ViewRect {
        left: 0,
        top: 0,
        right,
        bottom,
    }
}

impl Plugin {
    /// `class`: None takes the first one that makes or changes sound.
    pub fn load(so: &Path, class: Option<[u8; 16]>, screen: Rc<Screen>) -> Result<Plugin, String> {
        prepare_x(); // before the plugin can use it
        let library = open_library(so.as_os_str())?;
        unsafe {
            if let Some(entry) =
                symbol::<unsafe extern "C" fn(*mut c_void) -> bool>(library, c"ModuleEntry")
                && !entry(library)
            {
                return Err("the plugin does not start".into());
            }
            let get = symbol::<unsafe extern "C" fn() -> *mut IPluginFactory>(
                library,
                c"GetPluginFactory",
            );
            let factory = get.and_then(|get| ComPtr::from_raw(get()));
            let factory = factory.ok_or("this is no VST3 plugin")?;
            let host = ComWrapper::new(Host {
                screen,
                edits: RefCell::default(),
                readers: RefCell::default(),
                timers: RefCell::default(),
            });
            if let Some(three) = factory.cast::<IPluginFactory3>() {
                three.setHostContext(context(&host));
            }
            let (class, name) = find(&factory, class).ok_or("no such plugin in this file")?;
            let component = create::<IComponent>(&factory, &class).ok_or("it makes no plugin")?;
            if component.initialize(context(&host)) != kResultOk {
                return Err("the plugin refuses to start".into());
            }
            let one = component.cast::<IEditController>();
            let separate = one.is_none();
            let controller = match one {
                Some(controller) => controller,
                None => other_half(&factory, &component, &host)?,
            };
            let handler = host.as_com_ref::<IComponentHandler>();
            controller.setComponentHandler(handler.map_or(null_mut(), |h| h.as_ptr()));
            let window = Component {
                is: component,
                runner: None,
            };
            Ok(Plugin {
                name,
                class,
                factory,
                host,
                window,
                hidden: None,
                deaf: ComWrapper::new(Deaf),
                controller,
                separate,
                scaled: Cell::new(false),
                windows: false,
                natural: (0, 0),
                first: (0, 0),
                view: None,
                exit: symbol(library, c"ModuleExit"),
            })
        }
    }

    /// The states of the plugin in Live, and the hidden copy.
    pub fn link(&mut self, state: &[u8], controller: &[u8]) {
        if self.windows {
            // Valhalla keep the size of their window in the state. Never open in Live: 0 x 0, all black
            let view = unsafe { ComPtr::from_raw(self.controller.createView(ViewType::kEditor)) };
            self.first = view.as_ref().map(size).unwrap_or_default();
        }
        self.window.set_state(state);
        self.tell_controller(state);
        if !controller.is_empty() {
            let (_all, stream) = memory(controller);
            unsafe { self.controller.setState(stream.as_ptr()) };
        }
        let context = context(&self.host);
        let hidden = unsafe { second(&self.factory, &self.class, context, &self.deaf) };
        self.hidden = hidden.map(|is| {
            let mut hidden = Component { is, runner: None };
            hidden.set_state(state);
            hidden.runner = Runner::start(&hidden.is);
            hidden
        });
        self.window.runner = Runner::start(&self.window.is);
        self.run();
    }

    fn tell_controller(&self, state: &[u8]) {
        let (_all, stream) = memory(state);
        unsafe { self.controller.setComponentState(stream.as_ptr()) };
    }

    /// Makes the window. Gives its size.
    pub fn show(&mut self, room: Option<Room>) -> Result<(i32, i32), String> {
        if self.hidden.is_none() {
            let state = self.window.state();
            self.tell_controller(&state);
        }
        unsafe {
            let view = ComPtr::from_raw(self.controller.createView(ViewType::kEditor));
            let view = view.ok_or("this plugin has no window")?;
            if view.isPlatformTypeSupported(kPlatformTypeX11EmbedWindowID) != kResultOk {
                return Err("this plugin has no window for Linux".into());
            }
            let frame = self.host.as_com_ref::<IPlugFrame>();
            view.setFrame(frame.map_or(null_mut(), |f| f.as_ptr()));
            self.natural = size(&view);
            if is_empty(self.natural) && !is_empty(self.first) {
                self.natural = self.first;
                view.onSize(&mut rect(self.first));
            }
            if let Some(room) = room {
                self.scale(&view, room.scale);
            }
            let (width, height) = match size(&view) {
                now if is_empty(now) => self.natural,
                now => now,
            };
            let screen = &self.host.screen;
            screen
                .make(&self.name, width, height, !self.windows)
                .map_err(|e| e.to_string())?;
            let parent = std::ptr::without_provenance_mut(screen.window as usize);
            let done = view.attached(parent, kPlatformTypeX11EmbedWindowID);
            self.view = Some(view);
            if done != kResultOk {
                return Err("the plugin cannot open its window".into());
            }
            if self.windows
                && let Some(view) = &self.view
            {
                if is_empty(size(view)) && !is_empty(self.natural) {
                    view.onSize(&mut rect(self.natural));
                }
                // yabridge can never draw more than the screen had until now
                let (width, height) = size(view);
                self.host.screen.resize(width, height);
            }
        }
        if let Some(room) = room {
            self.fit(room);
            let now = self.view.as_ref().map(size);
            let other = now.is_some_and(|now| now != self.natural);
            self.scaled.set(other && !self.windows);
        }
        Ok(self.view.as_ref().map(size).unwrap_or_default())
    }

    /// Not every plugin can do it.
    fn scale(&self, view: &ComPtr<IPlugView>, scale: f64) -> bool {
        if self.windows {
            return false;
        }
        let Some(can) = view.cast::<IPlugViewContentScaleSupport>() else {
            return false;
        };
        unsafe { can.setContentScaleFactor(scale as f32) == kResultOk }
    }

    /// As large as the page has room, in the proportions that the plugin wants.
    pub fn fit(&self, room: Room) {
        let Some(view) = &self.view else { return };
        let (width, height) = self.natural;
        if width < 1 || height < 1 {
            return;
        }
        let most = (room.width / f64::from(width)).min(room.height / f64::from(height));
        if unsafe { view.canResize() } != kResultTrue {
            // its size follows only from the scale
            if self.scale(view, most.max(1.0)) {
                let (width, height) = size(view);
                self.host.screen.resize(width, height);
            }
            return;
        }
        self.scale(view, room.scale);
        let mut factor = most;
        for _ in 0..20 {
            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: (f64::from(width) * factor) as i32,
                bottom: (f64::from(height) * factor) as i32,
            };
            unsafe { view.checkSizeConstraint(&mut rect) };
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            let fits = f64::from(w) <= room.width && f64::from(h) <= room.height;
            if fits || factor < 0.2 {
                if w > 0 && h > 0 && (w, h) != size(view) {
                    self.host.screen.resize(w, h);
                    unsafe { view.onSize(&mut rect) };
                }
                return;
            }
            factor *= 0.95; // it has steps
        }
    }

    /// Waits for the plugin, for `others` or for `most`, then runs what is due. Gives which of
    /// `others` have something.
    pub fn wait(&self, others: &[BorrowedFd], most: Duration) -> Vec<bool> {
        let readers = self.host.readers.borrow().clone();
        let next = self.host.timers.borrow().iter().map(|t| t.next).min();
        let now = Instant::now();
        let wait = next.map_or(most, |next| most.min(next.saturating_duration_since(now)));
        let one = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut all: Vec<_> = others.iter().map(|fd| one(fd.as_raw_fd())).collect();
        all.extend(readers.iter().map(|(_, fd)| one(*fd)));
        let wait = wait.as_micros().div_ceil(1000) as i32;
        let n = unsafe { libc::poll(all.as_mut_ptr(), all.len() as libc::nfds_t, wait) };
        if n < 0 {
            all.iter_mut().for_each(|p| p.revents = 0); // interrupted
        }
        let (others, news) = all.split_at(others.len());
        for ((handler, fd), _) in readers.iter().zip(news).filter(|(_, p)| p.revents != 0) {
            unsafe { handler.onFDIsSet(*fd) };
        }
        let now = Instant::now();
        let due: Vec<_> = {
            let mut timers = self.host.timers.borrow_mut();
            let due = timers.iter_mut().filter(|t| t.next <= now);
            due.map(|t| {
                t.next = now + t.every;
                t.handler.clone()
            })
            .collect()
        };
        for handler in due {
            // one before it may have taken it away
            let there = self
                .host
                .timers
                .borrow()
                .iter()
                .any(|t| t.handler.as_ptr() == handler.as_ptr());
            if there {
                unsafe { handler.onTimer() };
            }
        }
        others.iter().map(|p| p.revents != 0).collect()
    }

    /// What the user turned since the last call.
    pub fn edits(&self) -> Vec<Message> {
        self.host.edits.take()
    }

    /// Into both copies, at the next `run`.
    pub fn change(&self, id: u32, value: f64) {
        self.window.change(id, value);
        if let Some(hidden) = &self.hidden {
            hidden.change(id, value);
        }
    }

    /// A value from Live: the window shows it.
    pub fn turn(&self, id: u32, value: f64) {
        unsafe { self.controller.setParamNormalized(id, value) };
        self.change(id, value);
    }

    pub fn run(&mut self) {
        self.window.run();
        if let Some(hidden) = &mut self.hidden {
            hidden.run();
        }
    }

    /// Of the window, and of the hidden copy.
    /// As in a .vstpreset.
    pub fn class_id(&self) -> String {
        self.class
            .iter()
            .map(|c| format!("{:02X}", *c as u8))
            .collect()
    }

    /// The parameter that changes the program, and its steps, if the plugin has one that a user may turn.
    pub fn program(&self) -> Option<(u32, i32)> {
        const READ_ONLY: i32 = 1 << 1;
        const HIDDEN: i32 = 1 << 4;
        const PROGRAM: i32 = 1 << 15;
        unsafe {
            (0..self.controller.getParameterCount()).find_map(|n| {
                let mut info: ParameterInfo = std::mem::zeroed();
                let ok = self.controller.getParameterInfo(n, &mut info) == kResultOk;
                let fits = info.flags & PROGRAM != 0 && info.flags & (READ_ONLY | HIDDEN) == 0;
                (ok && fits && info.stepCount >= 1).then_some((info.id, info.stepCount))
            })
        }
    }

    /// How the plugin writes a value.
    pub fn text(&self, id: u32, value: f64) -> String {
        let mut text: String128 = [0; 128];
        unsafe { self.controller.getParamStringByValue(id, value, &mut text) };
        let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end])
    }

    /// The bits of all parameters, as the plugin shows them now.
    pub fn values(&self) -> Vec<u64> {
        unsafe {
            let all = 0..self.controller.getParameterCount();
            all.map(|n| {
                let mut info: ParameterInfo = std::mem::zeroed();
                match self.controller.getParameterInfo(n, &mut info) == kResultOk {
                    true => self.controller.getParamNormalized(info.id).to_bits(),
                    false => 0,
                }
            })
            .collect()
        }
    }

    pub fn states(&self) -> (Vec<u8>, Vec<u8>) {
        let hidden = self.hidden.as_ref().map(Component::state);
        (self.window.state(), hidden.unwrap_or_default())
    }

    /// Another sound from Live.
    pub fn take(&mut self, state: &[u8]) {
        self.window.set_state(state);
        self.tell_controller(state);
        self.take_hidden(state);
    }

    /// Some plugins take a state in only while they run. Before that their knobs show the old values.
    pub fn show_values(&self) {
        self.tell_controller(&self.window.state());
    }

    pub fn take_hidden(&mut self, state: &[u8]) {
        if let Some(hidden) = &mut self.hidden {
            hidden.set_state(state);
            hidden.run();
        }
    }

    /// Ends the program at once. For a copy that nobody sees: its threads may still run, and some
    /// plugins fall over when they are closed in that state.
    pub fn leave(code: i32) -> ! {
        unsafe { libc::_exit(code) }
    }

    /// The program must end after it: threads of the plugin can still run.
    pub fn close(self) {
        unsafe {
            if let Some(view) = self.view {
                view.removed();
                view.setFrame(null_mut());
            }
            for component in [Some(self.window), self.hidden].into_iter().flatten() {
                if let Some(runner) = component.runner {
                    runner.processor.setProcessing(0);
                    component.is.setActive(0);
                }
                component.is.terminate();
            }
            if self.separate {
                self.controller.terminate();
            }
            drop((self.controller, self.factory));
            if let Some(exit) = self.exit {
                exit();
            }
        }
    }
}

fn context(host: &ComWrapper<Host>) -> *mut FUnknown {
    let app = host.as_com_ref::<IHostApplication>();
    app.map_or(null_mut(), |app| app.as_ptr().cast())
}

unsafe fn create<I: Interface>(
    factory: &ComPtr<IPluginFactory>,
    class: &TUID,
) -> Option<ComPtr<I>> {
    let mut made = null_mut();
    let iid = I::IID.as_ptr().cast();
    let done = unsafe { factory.createInstance(class.as_ptr(), iid, &mut made) };
    if done != kResultOk {
        return None;
    }
    unsafe { ComPtr::from_raw(made.cast()) }
}

/// The hidden copy, ready to take a state in.
unsafe fn second(
    factory: &ComPtr<IPluginFactory>,
    class: &TUID,
    context: *mut FUnknown,
    deaf: &ComWrapper<Deaf>,
) -> Option<ComPtr<IComponent>> {
    let is = unsafe { create::<IComponent>(factory, class) }?;
    if unsafe { is.initialize(context) } != kResultOk {
        return None;
    }
    // Is the controller too: it can tell its host of a new state without asking if one is there
    if let Some(controller) = is.cast::<IEditController>() {
        let deaf = deaf.as_com_ref::<IComponentHandler>();
        unsafe { controller.setComponentHandler(deaf.map_or(null_mut(), |d| d.as_ptr())) };
    }
    Some(is)
}

fn find(factory: &ComPtr<IPluginFactory>, class: Option<[u8; 16]>) -> Option<(TUID, String)> {
    unsafe {
        for i in 0..factory.countClasses() {
            let mut info: PClassInfo = std::mem::zeroed();
            if factory.getClassInfo(i, &mut info) != kResultOk {
                continue;
            }
            let text = |all: &[c_char]| {
                let bytes: Vec<u8> = all
                    .iter()
                    .map(|c| *c as u8)
                    .take_while(|c| *c != 0)
                    .collect();
                String::from_utf8_lossy(&bytes).into_owned()
            };
            let wanted = class.is_none_or(|class| class == info.cid.map(|c| c as u8));
            if wanted && text(&info.category) == "Audio Module Class" {
                return Some((info.cid, text(&info.name)));
            }
        }
    }
    None
}

unsafe fn other_half(
    factory: &ComPtr<IPluginFactory>,
    component: &ComPtr<IComponent>,
    host: &ComWrapper<Host>,
) -> Result<ComPtr<IEditController>, String> {
    unsafe {
        let mut id: TUID = [0; 16];
        if component.getControllerClassId(&mut id) != kResultOk {
            return Err("this plugin has no window".into());
        }
        let controller =
            create::<IEditController>(factory, &id).ok_or("this plugin has no window")?;
        if controller.initialize(context(host)) != kResultOk {
            return Err("the plugin refuses to start".into());
        }
        let halves = (
            component.cast::<IConnectionPoint>(),
            controller.cast::<IConnectionPoint>(),
        );
        if let (Some(a), Some(b)) = halves {
            a.connect(b.as_ptr());
            b.connect(a.as_ptr());
        }
        Ok(controller)
    }
}

#[cfg(test)]
mod tests {
    //! A made-up plugin that is its own controller, and tells its host of each state that it takes in.
    use super::*;

    #[derive(Default)]
    struct Whole {
        host: RefCell<Option<ComPtr<IComponentHandler>>>,
        told: Rc<RefCell<Vec<bool>>>,
    }

    impl Class for Whole {
        type Interfaces = (IComponent, IEditController);
    }

    /// Methods that nobody needs here.
    macro_rules! nothing {
        ($($name:ident($($kind:ty),*) -> $out:ty = $value:expr;)*) => {
            $(unsafe fn $name(&self, $(_: $kind),*) -> $out { $value })*
        };
    }

    impl IPluginBaseTrait for Whole {
        nothing! {
            initialize(*mut FUnknown) -> tresult = kResultOk;
            terminate() -> tresult = kResultOk;
        }
    }

    impl IComponentTrait for Whole {
        nothing! {
            getControllerClassId(*mut TUID) -> tresult = kNotImplemented;
            setIoMode(IoMode) -> tresult = kNotImplemented;
            getBusCount(MediaType, BusDirection) -> int32 = 0;
            getBusInfo(MediaType, BusDirection, int32, *mut BusInfo) -> tresult = kInvalidArgument;
            getRoutingInfo(*mut RoutingInfo, *mut RoutingInfo) -> tresult = kNotImplemented;
            activateBus(MediaType, BusDirection, int32, TBool) -> tresult = kResultOk;
            setActive(TBool) -> tresult = kResultOk;
            getState(*mut IBStream) -> tresult = kResultOk;
        }

        unsafe fn setState(&self, _: *mut IBStream) -> tresult {
            // a real one does not look if there is a host, and crashes
            let host = self.host.borrow();
            let heard = host.as_ref().map(|h| unsafe {
                h.restartComponent(RestartFlags_::kParamValuesChanged as int32)
            });
            self.told.borrow_mut().push(heard == Some(kResultOk));
            kResultOk
        }
    }

    impl IEditControllerTrait for Whole {
        nothing! {
            setComponentState(*mut IBStream) -> tresult = kResultOk;
            setState(*mut IBStream) -> tresult = kResultOk;
            getState(*mut IBStream) -> tresult = kResultOk;
            getParameterCount() -> int32 = 0;
            getParameterInfo(int32, *mut ParameterInfo) -> tresult = kInvalidArgument;
            getParamStringByValue(ParamID, ParamValue, *mut String128) -> tresult = kNotImplemented;
            getParamValueByString(ParamID, *mut TChar, *mut ParamValue) -> tresult = kNotImplemented;
            normalizedParamToPlain(ParamID, ParamValue) -> ParamValue = 0.0;
            plainParamToNormalized(ParamID, ParamValue) -> ParamValue = 0.0;
            getParamNormalized(ParamID) -> ParamValue = 0.0;
            setParamNormalized(ParamID, ParamValue) -> tresult = kResultOk;
            createView(FIDString) -> *mut IPlugView = null_mut();
        }

        unsafe fn setComponentHandler(&self, host: *mut IComponentHandler) -> tresult {
            *self.host.borrow_mut() = unsafe { ComRef::from_raw(host) }.map(|h| h.to_com_ptr());
            kResultOk
        }
    }

    struct Maker(Rc<RefCell<Vec<bool>>>);

    impl Class for Maker {
        type Interfaces = (IPluginFactory,);
    }

    impl IPluginFactoryTrait for Maker {
        nothing! {
            getFactoryInfo(*mut PFactoryInfo) -> tresult = kNotImplemented;
            countClasses() -> int32 = 1;
            getClassInfo(int32, *mut PClassInfo) -> tresult = kNotImplemented;
        }

        unsafe fn createInstance(
            &self,
            _: FIDString,
            _: FIDString,
            made: *mut *mut c_void,
        ) -> tresult {
            let whole = ComWrapper::new(Whole {
                told: self.0.clone(),
                ..Whole::default()
            });
            let is = whole.to_com_ptr::<IComponent>().unwrap();
            unsafe { *made = is.into_raw().cast() };
            kResultOk
        }
    }

    #[test]
    fn the_hidden_copy_has_a_host_to_tell() {
        let told = Rc::default();
        let maker = ComWrapper::new(Maker(Rc::clone(&told)));
        let factory = maker.to_com_ptr::<IPluginFactory>().unwrap();
        let deaf = ComWrapper::new(Deaf);
        let is = unsafe { second(&factory, &[0; 16], null_mut(), &deaf) }.unwrap();
        let hidden = Component { is, runner: None };
        hidden.set_state(b"one");
        hidden.set_state(b"two");
        assert_eq!(*told.borrow(), [true, true]);
    }
}
