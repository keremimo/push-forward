//! VST3 interfaces as they lie in memory on Linux: first word of an object = its table of functions.
//! "C-unwind": an exception of the plugin in a call from Live goes on to Live, as without us. On our own
//! thread (link.rs) nobody catches it: it ends Live. A known limit.

use std::ffi::{c_char, c_void};
use std::ptr::NonNull;

pub type Id = [u8; 16];
pub type Me = *mut c_void;
pub type Res = i32;

pub const OK: Res = 0;
pub const NO_INTERFACE: Res = -1;
pub const BAD_ARGUMENT: Res = 2;
pub const NOT_IMPLEMENTED: Res = 3;
pub const FAILED: Res = 4;
/// restartComponent: values of parameters changed
pub const VALUES_CHANGED: i32 = 1 << 2;

pub const UNKNOWN: Id = id(0, 0, 0xC0000000, 0x46);
pub const PLUGIN_BASE: Id = id(0x22888DDB, 0x156E45AE, 0x8358B348, 0x08190625);
pub const FACTORY: Id = id(0x7A4D811C, 0x52114A1F, 0xAED9D2EE, 0x0B43BF9F);
pub const FACTORY_2: Id = id(0x0007B650, 0xF24B4C0B, 0xA464EDB9, 0xF00B2ABB);
pub const FACTORY_3: Id = id(0x4555A2AB, 0xC1234E57, 0x9B122910, 0x36878931);
pub const COMPONENT: Id = id(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
pub const CONTROLLER: Id = id(0xDCD7BBE3, 0x7742448D, 0xA874AACC, 0x979C759E);
pub const STREAM: Id = id(0xC3BF6EA2, 0x30994752, 0x9B6BF990, 0x1EE33E9B);
pub const FRAME: Id = id(0x367FAF01, 0xAFA94693, 0x8D4DA2A0, 0xED0882A3);
pub const RUN_LOOP: Id = id(0x18C35366, 0x97764F1A, 0x9C5B8385, 0x7A871389);
pub const SCALE: Id = id(0x65ED9690, 0x8AC44525, 0x8AADEF7A, 0x72EA703F);

const fn id(a: u32, b: u32, c: u32, d: u32) -> Id {
    let (a, b, c, d) = (
        a.to_be_bytes(),
        b.to_be_bytes(),
        c.to_be_bytes(),
        d.to_be_bytes(),
    );
    [
        a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3], c[0], c[1], c[2], c[3], d[0], d[1], d[2],
        d[3],
    ]
}

macro_rules! table {
    ($(#[$doc:meta])* $name:ident { $($f:ident($($t:ty),*) -> $r:ty;)* }) => {
        $(#[$doc])*
        #[repr(C)]
        pub struct $name {
            pub query: unsafe extern "C-unwind" fn(Me, *const Id, *mut Me) -> Res,
            pub add_ref: unsafe extern "C-unwind" fn(Me) -> u32,
            pub release: unsafe extern "C-unwind" fn(Me) -> u32,
            $(pub $f: unsafe extern "C-unwind" fn(Me $(, $t)*) -> $r,)*
        }
        // SAFETY: $name starts with the three functions of FUnknown
        unsafe impl Table for $name {}
    };
}

/// # Safety
/// repr(C), and the first three functions are those of FUnknown.
pub unsafe trait Table: 'static {}

table!(UnknownV {});
table!(
    /// IPluginFactory3. a factory without 2 or 3 has only the first part: see `wrap::Factory`
    FactoryV {
        factory_info(Me) -> Res;
        count() -> i32;
        class_info(i32, Me) -> Res;
        create(*const Id, *const Id, *mut Me) -> Res;
        class_info_2(i32, Me) -> Res;
        class_info_unicode(i32, Me) -> Res;
        set_host_context(Me) -> Res;
    }
);
table!(ComponentV {
    initialize(Me) -> Res;
    terminate() -> Res;
    controller_class(*mut Id) -> Res;
    set_io_mode(i32) -> Res;
    bus_count(i32, i32) -> i32;
    bus_info(i32, i32, i32, Me) -> Res;
    routing_info(Me, Me) -> Res;
    activate_bus(i32, i32, i32, u8) -> Res;
    set_active(u8) -> Res;
    set_state(Me) -> Res;
    get_state(Me) -> Res;
});
table!(ControllerV {
    initialize(Me) -> Res;
    terminate() -> Res;
    set_component_state(Me) -> Res;
    set_state(Me) -> Res;
    get_state(Me) -> Res;
    count() -> i32;
    info(i32, *mut ParameterInfo) -> Res;
    text_of(u32, f64, Me) -> Res;
    value_of(u32, Me, *mut f64) -> Res;
    to_plain(u32, f64) -> f64;
    to_normalized(u32, f64) -> f64;
    get(u32) -> f64;
    set(u32, f64) -> Res;
    set_handler(Me) -> Res;
    create_view(*const c_char) -> Me;
});
table!(HandlerV {
    begin(u32) -> Res;
    perform(u32, f64) -> Res;
    end(u32) -> Res;
    restart(i32) -> Res;
});
table!(StreamV {
    read(Me, i32, *mut i32) -> Res;
    write(Me, i32, *mut i32) -> Res;
    seek(i64, i32, *mut i64) -> Res;
    tell(*mut i64) -> Res;
});

table!(
    /// IPlugView: the plugin's window
    ViewV {
        supported(*const c_char) -> Res;
        attached(Me, *const c_char) -> Res;
        removed() -> Res;
        wheel(f32) -> Res;
        key_down(u16, i16, i16) -> Res;
        key_up(u16, i16, i16) -> Res;
        get_size(*mut Rect) -> Res;
        on_size(*mut Rect) -> Res;
        on_focus(u8) -> Res;
        set_frame(Me) -> Res;
        can_resize() -> Res;
        check_size(*mut Rect) -> Res;
    }
);
table!(ScaleV {
    set(f32) -> Res;
});
table!(
    /// IPlugFrame: ours, the plugin calls it
    FrameV {
        resize(Me, *mut Rect) -> Res;
    }
);
table!(
    /// IRunLoop: ours too. on Linux a plugin's window lives from it
    RunLoopV {
        add_fd(Me, i32) -> Res;
        remove_fd(Me) -> Res;
        add_timer(Me, u64) -> Res;
        remove_timer(Me) -> Res;
    }
);
table!(FdHandlerV {
    ready(i32) -> ();
});
table!(TimerHandlerV {
    fire() -> ();
});

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
pub struct ParameterInfo {
    pub id: u32,
    pub title: [u16; 128],
    pub short_title: [u16; 128],
    pub units: [u16; 128],
    pub steps: i32,
    pub default: f64,
    pub unit: i32,
    pub flags: i32,
}

/// one counted reference to an object of the plugin or of Live
pub struct Com<V: Table>(NonNull<*const V>);

// SAFETY: a pointer. counting is thread-safe in VST3. what else may be called from a second thread
// is decided in real.rs
unsafe impl<V: Table> Send for Com<V> {}
// SAFETY: as above
unsafe impl<V: Table> Sync for Com<V> {}

impl<V: Table> Com<V> {
    /// # Safety
    /// `p`: null or an object with this table. takes over one reference.
    pub unsafe fn own(p: Me) -> Option<Com<V>> {
        NonNull::new(p.cast()).map(Com)
    }

    /// # Safety
    /// `p`: null or an object with this table. adds a reference.
    pub unsafe fn share(p: Me) -> Option<Com<V>> {
        // SAFETY: caller promises
        let it = unsafe { Com::own(p) }?;
        // the one of the caller stays his
        std::mem::forget(it.clone());
        Some(it)
    }

    pub fn me(&self) -> Me {
        self.0.as_ptr().cast()
    }

    pub fn table(&self) -> &V {
        // SAFETY: we hold a reference, so object and table are there
        unsafe { &**self.0.as_ptr() }
    }

    pub fn query<W: Table>(&self, id: &Id) -> Option<Com<W>> {
        let mut out = std::ptr::null_mut();
        // SAFETY: every table starts with FUnknown. on OK, `out` is ours, with the table of `id`
        unsafe {
            if (self.unknown().query)(self.me(), id, &mut out) != OK {
                return None;
            }
            Com::own(out)
        }
    }

    fn unknown(&self) -> &UnknownV {
        // SAFETY: every table starts with FUnknown (Table)
        unsafe { &**self.0.as_ptr().cast::<*const UnknownV>() }
    }
}

impl<V: Table> Clone for Com<V> {
    fn clone(&self) -> Self {
        // SAFETY: a living object
        unsafe { (self.unknown().add_ref)(self.me()) };
        Com(self.0)
    }
}

impl<V: Table> Drop for Com<V> {
    fn drop(&mut self) {
        // SAFETY: gives back our own reference, once
        unsafe { (self.unknown().release)(self.me()) };
    }
}
