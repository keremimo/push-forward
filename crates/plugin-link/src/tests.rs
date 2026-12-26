//! a made-up plugin and a made-up Live around the real wrapper. the plugin takes a state in late, as
//! Surge XT does, and has one parameter: number 7.

use crate::com::*;
use crate::lock;
use crate::presets::{ID, Presets};
use crate::wire::{change, message};
use crate::wrap::{Component, Controller, link_for};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const KNOB: u32 = 7;
const LATE: Duration = Duration::from_millis(40);
const CLASS: Id = *b"class of control";

/// component, controller or handler of Live: which one says the table
#[repr(C)]
struct Fake<V: 'static> {
    table: &'static V,
    refs: AtomicU32,
    world: &'static World,
}

#[derive(Default)]
struct World {
    /// state that waits, and since when
    coming: Mutex<Option<(u8, Instant)>>,
    state: Mutex<u8>,
    shown: Mutex<f64>,
    said: Mutex<Vec<String>>,
    /// what Live has read after it was told
    knob: Mutex<f64>,
    hang: Mutex<Duration>,
}

impl World {
    fn say(&self, what: impl Into<String>) {
        lock(&self.said).push(what.into());
    }

    fn now(&self) -> u8 {
        let mut coming = lock(&self.coming);
        if let Some((new, _)) = coming.filter(|(_, since)| since.elapsed() > LATE) {
            *lock(&self.state) = new;
            *coming = None;
        }
        *lock(&self.state)
    }
}

fn fake<V>(table: &'static V, world: &'static World) -> &'static Fake<V> {
    Box::leak(Box::new(Fake {
        table,
        refs: AtomicU32::new(1),
        world,
    }))
}

fn me<V>(it: &'static Fake<V>) -> Me {
    (&raw const *it).cast_mut().cast()
}

/// all three begin the same
unsafe fn it<'a>(me: Me) -> &'a Fake<()> {
    unsafe { &*me.cast() }
}

unsafe extern "C-unwind" fn query(_: Me, _: *const Id, out: *mut Me) -> Res {
    unsafe { *out = null_mut() };
    NO_INTERFACE
}
unsafe extern "C-unwind" fn add_ref(me: Me) -> u32 {
    unsafe { it(me) }.refs.fetch_add(1, Ordering::SeqCst) + 1
}
unsafe extern "C-unwind" fn release(me: Me) -> u32 {
    unsafe { it(me) }.refs.fetch_sub(1, Ordering::SeqCst) - 1
}
unsafe extern "C-unwind" fn initialize(_: Me, _: Me) -> Res {
    OK
}
unsafe extern "C-unwind" fn terminate(me: Me) -> Res {
    unsafe { it(me) }.world.say("terminate");
    OK
}
unsafe extern "C-unwind" fn give(me: Me, stream: Me) -> Res {
    unsafe {
        let stream = Com::<StreamV>::share(stream).unwrap();
        let mut byte = it(me).world.now();
        (stream.table().write)(stream.me(), (&raw mut byte).cast(), 1, null_mut())
    }
}
unsafe extern "C-unwind" fn no_stream(_: Me, _: Me) -> Res {
    NOT_IMPLEMENTED
}

static COMPONENT_F: ComponentV = {
    unsafe extern "C-unwind" fn class(_: Me, out: *mut Id) -> Res {
        unsafe { *out = CLASS };
        OK
    }
    unsafe extern "C-unwind" fn mode(_: Me, _: i32) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn count(_: Me, kind: i32, way: i32) -> i32 {
        kind * 10 + way
    }
    unsafe extern "C-unwind" fn info(_: Me, _: i32, _: i32, _: i32, _: Me) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn activate(_: Me, _: i32, _: i32, _: i32, _: u8) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn routing(_: Me, _: Me, _: Me) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn active(_: Me, _: u8) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn take(me: Me, stream: Me) -> Res {
        let (mut byte, mut n) = (0u8, 0);
        unsafe {
            let stream = Com::<StreamV>::share(stream).unwrap();
            (stream.table().read)(stream.me(), (&raw mut byte).cast(), 1, &mut n);
            *lock(&it(me).world.coming) = Some((byte, Instant::now()));
        }
        OK
    }
    ComponentV {
        query,
        add_ref,
        release,
        initialize,
        terminate,
        controller_class: class,
        set_io_mode: mode,
        bus_count: count,
        bus_info: info,
        routing_info: routing,
        activate_bus: activate,
        set_active: active,
        set_state: take,
        get_state: give,
    }
};

static CONTROLLER_F: ControllerV = {
    // the state of the component now, not the one in the stream, and "not implemented"
    unsafe extern "C-unwind" fn show(me: Me, _: Me) -> Res {
        let world = unsafe { it(me) }.world;
        *lock(&world.shown) = f64::from(world.now()) / 100.0;
        NOT_IMPLEMENTED
    }
    unsafe extern "C-unwind" fn count(_: Me) -> i32 {
        1
    }
    unsafe extern "C-unwind" fn info(_: Me, _: i32, out: *mut ParameterInfo) -> Res {
        unsafe {
            let out = &mut *out;
            out.id = KNOB;
            out.title[..2].copy_from_slice(&[u16::from(b'K'), 0xe9]);
        }
        OK
    }
    unsafe extern "C-unwind" fn text(_: Me, _: u32, _: f64, _: Me) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn value(_: Me, _: u32, _: Me, _: *mut f64) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn same(_: Me, _: u32, value: f64) -> f64 {
        value
    }
    unsafe extern "C-unwind" fn get(me: Me, _: u32) -> f64 {
        *lock(&unsafe { it(me) }.world.shown)
    }
    unsafe extern "C-unwind" fn set(me: Me, _: u32, value: f64) -> Res {
        *lock(&unsafe { it(me) }.world.shown) = value;
        OK
    }
    unsafe extern "C-unwind" fn handler(_: Me, _: Me) -> Res {
        OK
    }
    unsafe extern "C-unwind" fn view(_: Me, _: *const std::ffi::c_char) -> Me {
        panic!("Live gets no window")
    }
    ControllerV {
        query,
        add_ref,
        release,
        initialize,
        terminate,
        set_component_state: show,
        set_state: no_stream,
        get_state: no_stream,
        count,
        info,
        text_of: text,
        value_of: value,
        to_plain: same,
        to_normalized: same,
        get,
        set,
        set_handler: handler,
        create_view: view,
    }
};

static HANDLER_F: HandlerV = {
    unsafe extern "C-unwind" fn begin(me: Me, id: u32) -> Res {
        unsafe { it(me) }.world.say(format!("begin {id}"));
        OK
    }
    unsafe extern "C-unwind" fn perform(me: Me, id: u32, value: f64) -> Res {
        let world = unsafe { it(me) }.world;
        world.say(format!("change {id} {value}"));
        let hang = *lock(&world.hang);
        std::thread::sleep(hang);
        OK
    }
    unsafe extern "C-unwind" fn end(me: Me, id: u32) -> Res {
        unsafe { it(me) }.world.say(format!("end {id}"));
        OK
    }
    unsafe extern "C-unwind" fn restart(me: Me, flags: i32) -> Res {
        let world = unsafe { it(me) }.world;
        assert_eq!(flags, VALUES_CHANGED);
        *lock(&world.knob) = *lock(&world.shown);
        OK
    }
    HandlerV {
        query,
        add_ref,
        release,
        begin,
        perform,
        end,
        restart,
    }
};

/// a device in the made-up Live
struct Live {
    world: &'static World,
    real: (
        &'static Fake<ComponentV>,
        &'static Fake<ControllerV>,
        &'static Fake<HandlerV>,
    ),
    component: Com<ComponentV>,
    controller: Com<ControllerV>,
    folder: PathBuf,
}

impl Live {
    fn new(name: &str) -> Live {
        Live::with(name, None)
    }

    fn with(name: &str, list: Option<Presets>) -> Live {
        let folder =
            std::env::temp_dir().join(format!("plugin-link-{}-{name}", std::process::id()));
        let world: &World = Box::leak(Box::default());
        let real = (
            fake(&COMPONENT_F, world),
            fake(&CONTROLLER_F, world),
            fake(&HANDLER_F, world),
        );
        static ONE: Mutex<()> = Mutex::new(());
        let _one = lock(&ONE); // Live makes one device after the other
        // SAFETY: made-up objects live for ever
        unsafe {
            let component = Com::own(Component::wrap(me(real.0), folder.clone(), list)).unwrap();
            let link = link_for(&CLASS).unwrap();
            assert!(link_for(b"another class of").is_none());
            let controller: Com<ControllerV> =
                Com::own(Controller::wrap(me(real.1), Some(link))).unwrap();
            assert_eq!(
                (controller.table().set_handler)(controller.me(), me(real.2)),
                OK
            );
            Live {
                world,
                real,
                component,
                controller,
                folder,
            }
        }
    }

    fn window(&self) -> UnixStream {
        let mut found = None;
        until(|| {
            let mut all = std::fs::read_dir(&self.folder)
                .into_iter()
                .flatten()
                .flatten();
            found = all.find_map(|e| UnixStream::connect(e.path()).ok());
            found.is_some()
        });
        let mut window = found.unwrap();
        window
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(get(&mut window).0, b'S');
        assert_eq!(get(&mut window), (b'K', vec![]));
        window
    }

    fn said(&self) -> Vec<String> {
        lock(&self.world.said).clone()
    }

    /// Live deletes the device
    fn end(self) {
        // SAFETY: living objects, in Live's order
        unsafe {
            (self.controller.table().set_handler)(self.controller.me(), null_mut());
            (self.controller.table().terminate)(self.controller.me());
            (self.component.table().terminate)(self.component.me());
        }
        drop((self.controller, self.component));
        let _ = std::fs::remove_dir(&self.folder);
        assert!(!self.folder.exists(), "a socket is left");
    }
}

fn until(mut f: impl FnMut() -> bool) {
    let from = Instant::now();
    while !f() {
        assert!(from.elapsed() < Duration::from_secs(5), "too late");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn get(window: &mut UnixStream) -> (u8, Vec<u8>) {
    let mut head = [0; 5];
    window.read_exact(&mut head).unwrap();
    let mut data = vec![0; u32::from_le_bytes(*head.first_chunk().unwrap()) as usize];
    window.read_exact(&mut data).unwrap();
    (head[4], data)
}

#[test]
fn edits_go_through_live_and_none_stays_open() {
    let live = Live::new("edits");
    let mut window = live.window();
    let id = KNOB.to_le_bytes();
    window.write_all(&message(b'B', &id)).unwrap();
    window.write_all(&change(KNOB, 0.5)).unwrap();
    window.write_all(&change(8, 0.5)).unwrap(); // the plugin does not have it
    window.write_all(&message(b'L', b"")).unwrap();
    assert_eq!(get(&mut window), (b'N', b"7\t0.500000\tK?\n".to_vec()));
    drop(window); // killed
    until(|| live.said().len() == 3);
    assert_eq!(live.said(), ["begin 7", "change 7 0.5", "end 7"]);

    // the next window hears what Live changes
    let mut window = live.window();
    // SAFETY: living object
    unsafe {
        (live.controller.table().set)(live.controller.me(), KNOB, 0.25);
        assert!(
            (live.controller.table().create_view)(live.controller.me(), c"editor".as_ptr())
                .is_null()
        );
        assert_eq!(
            (live.component.table().bus_count)(live.component.me(), 1, 1),
            11
        );
    }
    assert_eq!(get(&mut window), (b'P', change(KNOB, 0.25)[5..].to_vec()));
    let real = live.real;
    live.end();
    assert_eq!(window.read(&mut [0; 9]).unwrap(), 0);
    let refs = [&real.0.refs, &real.1.refs, &real.2.refs].map(|r| r.load(Ordering::SeqCst));
    assert_eq!(refs, [0, 0, 1]); // the last is Live's own
}

#[test]
fn live_gets_the_values_of_a_late_state() {
    let live = Live::new("state");
    let mut window = live.window();
    window.write_all(&message(b'S', &[60])).unwrap();
    until(|| *lock(&live.world.knob) == 0.6);
    live.end();
}

/// Live loads a preset: the window gets that state once, not the one before it
#[test]
fn the_window_gets_a_state_that_live_loads() {
    let live = Live::new("loads");
    let mut window = live.window();
    let stream = crate::real::stream(vec![60]);
    // SAFETY: living objects
    let res = unsafe { (live.component.table().set_state)(live.component.me(), stream.me()) };
    assert_eq!(res, OK);
    assert_eq!(get(&mut window), (b'S', vec![60]));
    let more = Some(Duration::from_millis(400));
    window.set_read_timeout(more).unwrap();
    assert!(window.read(&mut [0]).is_err());
    live.end();
}

/// the Preset knob: one more parameter with the names of the list. a turn loads the sound where the
/// knob rests, tells Live and a window, and never reaches the plugin as a parameter
#[test]
fn the_preset_knob_loads_the_sound_where_it_rests() {
    let list = std::env::temp_dir().join(format!("plugin-link-{}-list", std::process::id()));
    std::fs::create_dir_all(&list).unwrap();
    std::fs::write(list.join("names"), "Soft\n\nLoud \u{1}\n").unwrap();
    for (n, state) in [10u8, 20, 30].iter().enumerate() {
        std::fs::write(list.join(format!("{n}.state")), [*state]).unwrap();
    }
    std::fs::write(list.join("one"), "Alone\n").unwrap();
    assert!(Presets::open(&list.join("none")).is_none());
    let live = Live::with("knob", Presets::open(&list));
    let mut window = live.window();
    let (v, c) = (live.controller.table(), live.controller.me());
    // SAFETY: living objects, own room
    unsafe {
        assert_eq!((v.count)(c), 2);
        let mut info = Box::<ParameterInfo>::new_zeroed().assume_init();
        assert_eq!((v.info)(c, 0, &mut *info), OK);
        assert_eq!(info.id, KNOB);
        assert_eq!((v.info)(c, 1, &mut *info), OK);
        assert_eq!((info.id, info.steps), (ID, 2));
        assert_eq!(String::from_utf16_lossy(&info.title[..7]), "Preset\0");
        let mut text = [1u16; 128];
        for (value, name) in [(0.0, "Soft\0"), (0.5, "Preset 2\0"), (1.0, "Loud\0")] {
            assert_eq!((v.text_of)(c, ID, value, text.as_mut_ptr().cast()), OK);
            assert_eq!(String::from_utf16_lossy(&text[..name.len()]), name);
        }
        let mut value = 0.0;
        assert_eq!(
            (v.value_of)(c, ID, text.as_mut_ptr().cast(), &mut value),
            OK
        );
        assert_eq!(value, 1.0);
        assert_eq!((v.to_plain)(c, ID, 0.6), 1.0);
        assert_eq!((v.to_normalized)(c, ID, 1.0), 0.5);
        // a turn over the middle one, to the last
        assert_eq!((v.set)(c, ID, 0.5), OK);
        assert_eq!((v.set)(c, ID, 1.0), OK);
        assert_eq!((v.get)(c, ID), 1.0);
        assert_eq!(
            *lock(&live.world.shown),
            0.0,
            "the plugin got our parameter"
        );
    }
    until(|| *lock(&live.world.knob) == 0.3);
    assert_eq!(
        get(&mut window),
        (b'S', vec![30]),
        "the middle one was loaded"
    );
    live.end();
    std::fs::remove_dir_all(&list).unwrap();
}

/// our call into Live does not come back while Live deletes the device
#[test]
fn a_call_that_hangs_does_not_hold_live() {
    let live = Live::new("hangs");
    *lock(&live.world.hang) = Duration::from_secs(5);
    let mut window = live.window();
    window.write_all(&change(KNOB, 0.5)).unwrap();
    until(|| !live.said().is_empty());
    let (real, folder, from) = (live.real, live.folder.clone(), Instant::now());
    // SAFETY: living object
    unsafe { (live.controller.table().terminate)(live.controller.me()) };
    let took = from.elapsed();
    assert!(
        took > Duration::from_secs(2) && took < Duration::from_secs(4),
        "{took:?}"
    );
    drop((live.component, live.controller));
    assert!(real.0.refs.load(Ordering::SeqCst) > 0); // the thread still needs it
    until(|| !folder.join("x").exists() && std::fs::read_dir(&folder).unwrap().count() == 0);
    let _ = std::fs::remove_dir(folder);
}

/// a plugin's file: says when it starts and ends
const PLUGIN: &str = r#"
#include <stdio.h>
static void say(const char *what) { FILE *f = fopen(SAID, "a"); fputs(what, f); fclose(f); }
static int no(void *me, const void *id, void **out) { *out = 0; return -1; }
static unsigned one(void *me) { return 1; }
static int info(void *me, void *out) { return 0; }
static int count(void *me) { return 42; }
static void *table[] = { no, one, one, info, count };
static void *factory = table;
int ModuleEntry(void *h) { say("in "); return 1; }
int ModuleExit(void) { say("out "); return 1; }
void *GetPluginFactory(void) { return &factory; }
"#;

/// ModuleExit ends all links, so these two run in processes of their own
fn alone(test: &str) {
    let folder = std::env::temp_dir().join(format!("plugin-link-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let at = |name: &str| folder.join(name);
    std::fs::write(at("p.c"), PLUGIN).unwrap();
    let cc = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(at("p.so"))
        .arg(format!("-DSAID=\"{}\"", at("said").display()))
        .arg(at("p.c"))
        .status();
    assert!(cc.unwrap().success());
    let text = format!("{}\n{}\n", at("p.so").display(), folder.display());
    std::fs::write(at("link.txt"), text).unwrap();
    std::fs::write(at("said"), "").unwrap();
    // link.txt is looked for beside the program
    std::fs::copy(std::env::current_exe().unwrap(), at("tests")).unwrap();
    let done = std::process::Command::new(at("tests"))
        .args([&format!("tests::{test}"), "--exact", "--ignored"])
        .env("SAID", at("said"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&done.stdout).into_owned();
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(done.status.success() && text.contains("1 passed"), "{text}");
}

fn module_said() -> String {
    std::fs::read_to_string(std::env::var_os("SAID").unwrap()).unwrap()
}

/// the plugin behind ours answers
fn plays() -> bool {
    // SAFETY: the factory is never freed
    unsafe {
        Com::<FactoryV>::share(crate::wrap::GetPluginFactory())
            .is_some_and(|f| (f.table().count)(f.me()) == 42)
    }
}

#[test]
fn only_the_last_exit_closes() {
    alone("entry_entry_exit_exit");
}

#[test]
#[ignore = "alone() runs it"]
fn entry_entry_exit_exit() {
    use crate::wrap::{ModuleEntry, ModuleExit};
    assert!(ModuleEntry(null_mut()) && ModuleEntry(null_mut()));
    assert!(ModuleExit() && plays());
    assert_eq!(module_said(), "in ");
    assert!(ModuleExit() && !plays());
    assert_eq!(module_said(), "in out ");
    assert!(ModuleEntry(null_mut()) && plays() && ModuleExit());
    assert_eq!(module_said(), "in out in out ");
}

#[test]
fn a_plugin_stays_under_a_call_that_hangs() {
    alone("exit_while_a_call_hangs");
}

#[test]
#[ignore = "alone() runs it"]
fn exit_while_a_call_hangs() {
    use crate::wrap::{ModuleEntry, ModuleExit};
    assert!(ModuleEntry(null_mut()));
    let live = Live::new("exit");
    *lock(&live.world.hang) = Duration::from_secs(5);
    let mut window = live.window();
    window.write_all(&change(KNOB, 0.5)).unwrap();
    until(|| !live.said().is_empty());
    let from = Instant::now();
    // SAFETY: living objects, in Live's order. the first waits, and gives up
    unsafe {
        (live.controller.table().terminate)(live.controller.me());
        (live.component.table().terminate)(live.component.me());
    }
    drop((live.component, live.controller));
    assert!(ModuleExit());
    assert!(from.elapsed() < Duration::from_secs(4));
    assert_eq!(module_said(), "in ");
    // the call has come back: now it can go
    std::thread::sleep(Duration::from_secs(6).saturating_sub(from.elapsed()));
    assert!(ModuleEntry(null_mut()) && ModuleExit());
    assert_eq!(module_said(), "in out ");
    let _ = std::fs::remove_dir(&live.folder);
}
