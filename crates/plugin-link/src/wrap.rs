//! what Live calls. all goes on to the real plugin. ours: which objects Live gets, and the link.
//!
//! a panic never leaves: `calm`. calls into the plugin stay outside of it.

use crate::com::*;
use crate::link::{self, Link};
use crate::lock;
use crate::real::{Host, Module, own_file};
use std::ffi::{c_char, c_void};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// beside our file. line 1: file of the real plugin. line 2: folder for the sockets
const WHERE: &str = "link.txt";

fn calm<T>(or: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(or)
}

struct Loaded {
    module: Module,
    folder: PathBuf,
    /// ModuleEntry without its ModuleExit: a host may load us more than once
    users: usize,
}

/// the factory's parts: a factory has 2 and 3 only if it says so
struct Parts {
    one: Com<FactoryV>,
    two: Option<Com<FactoryV>>,
    three: Option<Com<FactoryV>>,
}

static LOADED: Mutex<Option<Loaded>> = Mutex::new(None);

fn load() -> Result<(), String> {
    let mut loaded = lock(&LOADED);
    if let Some(loaded) = &mut *loaded {
        loaded.users += 1;
        return Ok(());
    }
    let own = own_file().ok_or("own file not found")?;
    let at = own.with_file_name(WHERE);
    let text = fs::read_to_string(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    let mut lines = text.lines().filter(|l| l.starts_with('/'));
    let (Some(real), Some(folder)) = (lines.next(), lines.next()) else {
        return Err(format!("{}: two paths wanted", at.display()));
    };
    if fs::canonicalize(real).ok() == fs::canonicalize(&own).ok() {
        return Err(format!("{real}: missing, or this file"));
    }
    crate::view::roomy();
    let (module, one) = Module::open(real.as_ref())?;
    let parts = Parts {
        two: one.query(&FACTORY_2),
        three: one.query(&FACTORY_3),
        one,
    };
    *lock(&FACTORY_OBJECT.parts) = Some(Arc::new(parts));
    *loaded = Some(Loaded {
        module,
        folder: folder.into(),
        users: 1,
    });
    Ok(())
}

/// false: Live does not use the plugin
#[unsafe(no_mangle)]
pub(crate) extern "C" fn ModuleEntry(_: *mut c_void) -> bool {
    calm(false, || match load() {
        Ok(()) => true,
        Err(e) => {
            eprintln!("push-link: the plugin does not load: {e}");
            false
        }
    })
}

#[unsafe(no_mangle)]
pub(crate) extern "C" fn ModuleExit() -> bool {
    calm(true, || {
        let mut place = lock(&LOADED);
        let Some(loaded) = &mut *place else {
            return true;
        };
        loaded.users = loaded.users.saturating_sub(1);
        // or a thread is still in the plugin's code: it stays, for the next ModuleEntry too
        if loaded.users > 0 || !link::end_all() {
            return true;
        }
        drop(lock(&FACTORY_OBJECT.parts).take());
        if let Some(loaded) = place.take() {
            loaded.module.close();
        }
        true
    })
}

#[unsafe(no_mangle)]
pub(crate) extern "C" fn GetPluginFactory() -> Me {
    match calm(false, || lock(&FACTORY_OBJECT.parts).is_some()) {
        true => (&raw const FACTORY_OBJECT).cast_mut().cast(),
        false => null_mut(),
    }
}

// ---- factory: one, never freed

#[repr(C)]
struct Factory {
    /// read by Live
    #[allow(dead_code)]
    table: &'static FactoryV,
    parts: Mutex<Option<Arc<Parts>>>,
}

static FACTORY_OBJECT: Factory = Factory {
    table: &FACTORY_V,
    parts: Mutex::new(None),
};

static FACTORY_V: FactoryV = FactoryV {
    query: Factory::query,
    add_ref: Factory::one_more,
    release: Factory::one_more,
    factory_info: Factory::factory_info,
    count: Factory::count,
    class_info: Factory::class_info,
    create: Factory::create,
    class_info_2: Factory::class_info_2,
    class_info_unicode: Factory::class_info_unicode,
    set_host_context: Factory::set_host_context,
};

fn parts() -> Option<Arc<Parts>> {
    calm(None, || lock(&FACTORY_OBJECT.parts).clone())
}

impl Factory {
    unsafe extern "C-unwind" fn one_more(_: Me) -> u32 {
        1
    }

    unsafe extern "C-unwind" fn query(me: Me, id: *const Id, out: *mut Me) -> Res {
        let Some(parts) = parts() else {
            return NO_INTERFACE;
        };
        // SAFETY: rules of FUnknown: id and out are good
        unsafe {
            let ours = match *id {
                UNKNOWN | FACTORY => true,
                FACTORY_2 => parts.two.is_some(),
                FACTORY_3 => parts.three.is_some(),
                _ => return (parts.one.table().query)(parts.one.me(), id, out),
            };
            *out = if ours { me } else { null_mut() };
            if ours { OK } else { NO_INTERFACE }
        }
    }

    unsafe extern "C-unwind" fn factory_info(_: Me, info: Me) -> Res {
        let Some(p) = parts() else { return FAILED };
        // SAFETY: Live's own arguments
        unsafe { (p.one.table().factory_info)(p.one.me(), info) }
    }

    unsafe extern "C-unwind" fn count(_: Me) -> i32 {
        let Some(p) = parts() else { return 0 };
        // SAFETY: living object
        unsafe { (p.one.table().count)(p.one.me()) }
    }

    unsafe extern "C-unwind" fn class_info(_: Me, n: i32, info: Me) -> Res {
        let Some(p) = parts() else { return FAILED };
        // SAFETY: Live's own arguments
        unsafe { (p.one.table().class_info)(p.one.me(), n, info) }
    }

    unsafe extern "C-unwind" fn class_info_2(_: Me, n: i32, info: Me) -> Res {
        let parts = parts();
        let Some(two) = parts.as_ref().and_then(|p| p.two.as_ref()) else {
            return NOT_IMPLEMENTED;
        };
        // SAFETY: Live's own arguments, and it is a factory 2
        unsafe { (two.table().class_info_2)(two.me(), n, info) }
    }

    unsafe extern "C-unwind" fn class_info_unicode(_: Me, n: i32, info: Me) -> Res {
        let parts = parts();
        let Some(three) = parts.as_ref().and_then(|p| p.three.as_ref()) else {
            return NOT_IMPLEMENTED;
        };
        // SAFETY: Live's own arguments, and it is a factory 3
        unsafe { (three.table().class_info_unicode)(three.me(), n, info) }
    }

    unsafe extern "C-unwind" fn set_host_context(_: Me, context: Me) -> Res {
        let parts = parts();
        let Some(three) = parts.as_ref().and_then(|p| p.three.as_ref()) else {
            return NOT_IMPLEMENTED;
        };
        // SAFETY: Live's own arguments, and it is a factory 3
        unsafe { (three.table().set_host_context)(three.me(), context) }
    }

    unsafe extern "C-unwind" fn create(
        _: Me,
        class: *const Id,
        id: *const Id,
        out: *mut Me,
    ) -> Res {
        let Some(p) = parts() else { return FAILED };
        // SAFETY: Live's own arguments. on OK, `out` has one reference, with the table of `id`
        unsafe {
            let res = (p.one.table().create)(p.one.me(), class, id, out);
            if res != OK || (*out).is_null() {
                return res;
            }
            let (class, real) = (*class, *out);
            match *id {
                COMPONENT => *out = calm(real, || Component::wrap(real, sockets(), class)),
                CONTROLLER => *out = calm(real, || Controller::wrap(real, link_for(&class))),
                // Live asks for a component first. another host: the real one, without a link
                _ => {}
            }
            res
        }
    }
}

fn sockets() -> PathBuf {
    let loaded = lock(&LOADED);
    loaded
        .as_ref()
        .map(|l| l.folder.clone())
        .unwrap_or_default()
}

/// the device whose component names this class as its controller
pub(crate) fn link_for(class: &Id) -> Option<Arc<Link>> {
    Link::without_controller(|c| {
        let mut named = Id::default();
        // SAFETY: living object, room for an ID
        unsafe { (c.table().controller_class)(c.me(), &mut named) == OK && named == *class }
    })
}

// ---- component and controller: ours in front, one real object each

#[repr(C)]
pub(crate) struct Front<V: Table, L> {
    /// read by Live
    #[allow(dead_code)]
    table: &'static V,
    refs: AtomicU32,
    real: Com<V>,
    link: L,
}

pub(crate) type Component = Front<ComponentV, Arc<Link>>;
pub(crate) type Controller = Front<ControllerV, Option<Arc<Link>>>;

impl<V: Table, L> Front<V, L> {
    fn give(table: &'static V, real: Com<V>, link: L) -> Me {
        let it = Front {
            table,
            refs: AtomicU32::new(1),
            real,
            link,
        };
        Box::into_raw(Box::new(it)).cast()
    }

    /// # Safety
    /// `me` is a living object of this type
    unsafe fn of<'a>(me: Me) -> &'a Self {
        // SAFETY: caller promises
        unsafe { &*me.cast() }
    }

    unsafe extern "C-unwind" fn add_ref(me: Me) -> u32 {
        // SAFETY: Live calls a living object
        unsafe { Self::of(me) }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// functions that only go on to the real object, and our own ones
macro_rules! table_of {
    ($name:ident: $table:ident for $front:ident, on { $($f:ident($($a:ident: $t:ty),*) -> $r:ty;)* } own { $($own:ident,)* }) => {
        static $name: $table = {
            $(unsafe extern "C-unwind" fn $f(me: Me $(, $a: $t)*) -> $r {
                // SAFETY: Live calls a living object with its own arguments
                unsafe {
                    let real = &$front::of(me).real;
                    (real.table().$f)(real.me() $(, $a)*)
                }
            })*
            $table { $($f,)* $($own: $front::$own,)* }
        };
    };
}

table_of!(COMPONENT_V: ComponentV for Component, on {
    initialize(context: Me) -> Res;
    controller_class(out: *mut Id) -> Res;
    set_io_mode(mode: i32) -> Res;
    bus_count(kind: i32, way: i32) -> i32;
    bus_info(kind: i32, way: i32, n: i32, out: Me) -> Res;
    routing_info(from: Me, out: Me) -> Res;
    activate_bus(kind: i32, way: i32, n: i32, on: u8) -> Res;
    set_active(on: u8) -> Res;
    get_state(stream: Me) -> Res;
} own { query, add_ref, release, terminate, set_state, });

table_of!(CONTROLLER_V: ControllerV for Controller, on {
    initialize(context: Me) -> Res;
    set_component_state(stream: Me) -> Res;
    set_state(stream: Me) -> Res;
    get_state(stream: Me) -> Res;
    count() -> i32;
    info(n: i32, out: *mut ParameterInfo) -> Res;
    text_of(id: u32, value: f64, out: Me) -> Res;
    value_of(id: u32, text: Me, out: *mut f64) -> Res;
    to_plain(id: u32, value: f64) -> f64;
    to_normalized(id: u32, value: f64) -> f64;
    get(id: u32) -> f64;
} own { query, add_ref, release, terminate, set, set_handler, create_view, });

impl Component {
    /// # Safety
    /// `real`: IComponent, its one reference goes to us
    pub(crate) unsafe fn wrap(real: Me, folder: PathBuf, class: Id) -> Me {
        // SAFETY: caller promises
        match unsafe { Com::own(real) } {
            Some(real) => Front::give(&COMPONENT_V, real.clone(), Link::new(folder, class, real)),
            None => null_mut(),
        }
    }

    unsafe extern "C-unwind" fn query(me: Me, id: *const Id, out: *mut Me) -> Res {
        // SAFETY: rules of FUnknown: id and out are good, me is alive
        unsafe {
            if [COMPONENT, PLUGIN_BASE, UNKNOWN].contains(&*id) {
                Self::add_ref(me);
                *out = me;
                return OK;
            }
            let it = Self::of(me);
            let res = (it.real.table().query)(it.real.me(), id, out);
            // one object for both. the audio part goes to Live as it is
            if res == OK && *id == CONTROLLER && !(*out).is_null() {
                let real = *out;
                *out = calm(real, || Controller::wrap(real, Some(it.link.clone())));
            }
            res
        }
    }

    unsafe extern "C-unwind" fn release(me: Me) -> u32 {
        // SAFETY: Live gives back one reference. the last one frees it
        unsafe {
            let left = Self::of(me).refs.fetch_sub(1, Ordering::AcqRel) - 1;
            if left == 0 {
                let it = Box::from_raw(me.cast::<Self>());
                calm(true, || it.link.end());
                drop(it);
            }
            left
        }
    }

    unsafe extern "C-unwind" fn set_state(me: Me, stream: Me) -> Res {
        // SAFETY: living object, Live's own stream
        unsafe {
            let it = Self::of(me);
            let res = (it.real.table().set_state)(it.real.me(), stream);
            calm((), || it.link.live_loaded());
            res
        }
    }

    unsafe extern "C-unwind" fn terminate(me: Me) -> Res {
        // SAFETY: living object
        unsafe {
            let it = Self::of(me);
            calm(true, || it.link.end());
            (it.real.table().terminate)(it.real.me())
        }
    }
}

impl Controller {
    /// # Safety
    /// `real`: IEditController, its one reference goes to us
    pub(crate) unsafe fn wrap(real: Me, link: Option<Arc<Link>>) -> Me {
        // SAFETY: caller promises
        let Some(real) = (unsafe { Com::own(real) }) else {
            return null_mut();
        };
        if let Some(link) = &link {
            link.set_controller(real.clone());
        }
        Front::give(&CONTROLLER_V, real, link)
    }

    fn end(&self) {
        if let Some(link) = &self.link {
            calm(true, || link.end());
        }
    }

    unsafe extern "C-unwind" fn query(me: Me, id: *const Id, out: *mut Me) -> Res {
        // SAFETY: rules of FUnknown: id and out are good, me is alive
        unsafe {
            if [CONTROLLER, PLUGIN_BASE, UNKNOWN].contains(&*id) {
                Self::add_ref(me);
                *out = me;
                return OK;
            }
            let real = &Self::of(me).real;
            (real.table().query)(real.me(), id, out)
        }
    }

    /// the link does not end here: with one object for both, Live can give one back early
    unsafe extern "C-unwind" fn release(me: Me) -> u32 {
        // SAFETY: Live gives back one reference. the last one frees it
        unsafe {
            let left = Self::of(me).refs.fetch_sub(1, Ordering::AcqRel) - 1;
            if left == 0 {
                drop(Box::from_raw(me.cast::<Self>()));
            }
            left
        }
    }

    unsafe extern "C-unwind" fn terminate(me: Me) -> Res {
        // SAFETY: living object
        unsafe {
            let it = Self::of(me);
            it.end();
            (it.real.table().terminate)(it.real.me())
        }
    }

    unsafe extern "C-unwind" fn set(me: Me, id: u32, value: f64) -> Res {
        // SAFETY: living object
        unsafe {
            let it = Self::of(me);
            if let Some(link) = &it.link {
                calm((), || link.live_set(id, value));
            }
            (it.real.table().set)(it.real.me(), id, value)
        }
    }

    unsafe extern "C-unwind" fn set_handler(me: Me, handler: Me) -> Res {
        // SAFETY: living object, handler is null or Live's
        unsafe {
            let it = Self::of(me);
            if handler.is_null()
                && let Some(link) = &it.link
            {
                calm((), || link.set_host(None));
            }
            let res = (it.real.table().set_handler)(it.real.me(), handler);
            if let Some(link) = &it.link {
                calm((), || link.set_host(Host::new(handler)));
            }
            res
        }
    }

    /// no window in Live: it is in the web page
    unsafe extern "C-unwind" fn create_view(_: Me, _: *const c_char) -> Me {
        null_mut()
    }
}
