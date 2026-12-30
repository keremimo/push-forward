//! All that draws on the screen of the Push, reads its buttons and lights them. One owner for all of it.
//!
//! Locks: `surface` first, then all others. Who draws or reads buttons never waits for the network.

mod ask;
mod config;
mod decode;
mod desk;
mod devview;
mod display_http;
mod hacks;
mod home;
mod http;
mod lights;
mod list;
mod live;
mod midi;
mod midi_http;
mod osd;
mod power;
mod remap;
mod splash;
mod stars;
mod stream;
mod surface;
mod surface_http;
mod tabs;
#[cfg(test)]
mod tests;
mod window;

use crate::web::App;
use crate::{link, picture};
use ask::{Ask, Inside};
use axum::Router;
use push_draw::{Frame, new_frame};
use push_midi::Port;
use push_midi::buttons::CC_SAVE;
use push_screen::{DIR, FRAMEBUF, Filter, Mirror, Pass, Screen, Usb};
use std::io;
use std::net::SocketAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};
use surface::{Io, Surface};

const QUIET: &str = concat!(env!("PRODUCT"), "'s screen is off for a system update.");

/// Modes of the shared file: Push3 draws, or we.
const LIVE: u32 = 0;
const OURS: u32 = 2;
/// Only at power on, see splash.rs. No request can set it.
const SPLASH: u32 = 3;

/// Screen files that are new, see `shared`.
const LOOK: Duration = Duration::from_secs(5);
/// Of threads that only wait and send.
const STACK: usize = 256 << 10;

macro_rules! log {
    ($($t:tt)*) => { crate::log::line(&format!($($t)*)) };
}
use log;

/// A panic of another thread is logged already, and what the lock holds can still be used.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Places on the Push. Tests have their own.
pub struct At {
    /// midi.json, ui_tabs.json
    pub own: PathBuf,
    /// framebuf, midiflt, midipass, lights
    pub display: PathBuf,
    /// /proc
    pub proc: PathBuf,
    pub hacks: PathBuf,
    /// init.d and rc*.d
    pub etc: PathBuf,
    /// Live's Remote Scripts
    pub scripts: PathBuf,
    pub vst3: PathBuf,
    /// Pictures of Push's own browser.
    pub icons: PathBuf,
    /// Our Remote Script in Live.
    pub bridge: SocketAddr,
    /// Port of the catalog.
    pub catalog: u16,
    pub ports: fn() -> io::Result<Vec<Port>>,
}

impl At {
    fn push(app: &App) -> At {
        At {
            own: app.hello.config_dir.clone(),
            display: DIR.into(),
            proc: "/proc".into(),
            hacks: "/data/push-hack/hacks".into(),
            etc: "/etc".into(),
            scripts: "/data/Music/Ableton/User Library/Remote Scripts".into(),
            vst3: "/data/.vst3".into(),
            icons: "/opt/push3/products/push3/assets/Images/Browser".into(),
            bridge: SocketAddr::from(([127, 0, 0, 1], 7704)),
            catalog: 7702,
            ports: push_midi::ports,
        }
    }
}

type Work = Box<dyn FnOnce(&Arc<Push>) + Send>;

pub struct Push {
    me: Weak<Push>,
    app: Arc<App>,
    at: At,
    ask: Box<dyn Ask>,
    filter: Filter,
    screen: Screen,
    /// What Live's own lights are.
    wants: push_screen::Lights,
    /// We drive the screen ourselves: Push3 does not run.
    usb: Mutex<Option<Usb>>,
    midi: midi::Midi,
    config: config::Config,
    lights: lights::Lights,
    remap: remap::Remap,
    power: power::Power,
    osd: osd::Osd,
    surface: Mutex<Surface>,
    desk: desk::Desk,
    tabs: tabs::Tabs,
    list: list::List,
    window: window::Window,
    devview: devview::DevView,
    /// What the surface does, one after the other, so that the reader of the buttons never waits.
    queue: (SyncSender<Work>, Mutex<Option<Receiver<Work>>>),
}

/// For a thread of its own.
type Job = Box<dyn FnOnce(&Arc<Push>) + Send>;

impl Push {
    fn new(app: Arc<App>, at: At, ask: Box<dyn Ask>) -> Arc<Push> {
        let (send, receive) = sync_channel(256);
        Arc::new_cyclic(|me| Push {
            me: me.clone(),
            app,
            filter: Filter::at(&at.display).on_take(crate::watch::buttons_taken),
            screen: Screen::at(&at.display.join("framebuf")),
            wants: push_screen::Lights::at(&at.display.join("lights"), &at.proc),
            usb: Mutex::default(),
            midi: midi::Midi::new(),
            config: config::Config::at(&at.own),
            lights: Default::default(),
            remap: Default::default(),
            power: Default::default(),
            osd: osd::Osd::new(),
            surface: Mutex::default(),
            desk: Default::default(),
            tabs: tabs::Tabs::at(&at.own),
            list: Default::default(),
            window: Default::default(),
            devview: Default::default(),
            queue: (send, Mutex::new(Some(receive))),
            at,
            ask,
        })
    }

    fn me(&self) -> Arc<Push> {
        self.me.upgrade().expect("who calls has one")
    }

    /// On a thread of its own.
    fn later(&self, f: impl FnOnce(&Arc<Push>) + Send + 'static) {
        self.spawn("screen", f);
    }

    fn spawn(&self, name: &str, f: impl FnOnce(&Arc<Push>) + Send + 'static) {
        self.spawn_boxed(name, Box::new(f));
    }

    /// Once in the program, not for each `f`.
    fn spawn_boxed(&self, name: &str, f: Job) {
        let me = self.me();
        let new = thread::Builder::new().name(name.into()).stack_size(STACK);
        let run = move || {
            // else the screen stays as it was. The watcher gives it back, and starts us again
            if catch_unwind(AssertUnwindSafe(|| f(&me))).is_err() {
                std::process::exit(1);
            }
        };
        if let Err(e) = new.spawn(run) {
            log!("{name}: {e}");
        }
    }

    // ---- shared files

    /// None: quiet, or Push Display is not there.
    fn filter(&self) -> Option<&Filter> {
        (!self.app.quiet() && self.filter.ensure()).then_some(&self.filter)
    }

    /// We have the buttons.
    fn intercept(&self) -> bool {
        self.filter().is_some_and(Filter::on)
    }

    fn set_filter(&self, on: bool, pass: Pass) {
        if let Some(f) = self.filter() {
            f.set(on, pass);
        }
    }

    /// Quiet: the files of the Push app stay closed.
    fn ensure_screen(&self) {
        if !self.app.quiet() {
            self.screen.ensure();
        }
    }

    fn mode(&self) -> u32 {
        self.ensure_screen();
        self.screen.mode()
    }

    fn set_mode(&self, mode: u32) -> Result<(), String> {
        self.ensure_screen();
        self.screen.set_mode(mode).map_err(|e| e.to_string())
    }

    /// While a PIN is there: below it, seen when it goes.
    fn write(&self, frame: &Frame) -> Result<(), String> {
        let mut under = lock(&self.osd.under); // until it is written: no PIN comes between
        if let Some(under) = &mut *under {
            under.copy_from_slice(frame);
            return Ok(());
        }
        self.put(frame)
    }

    /// Over all. Only for `write` and the messages, with the lock of `under`.
    fn put(&self, frame: &Frame) -> Result<(), String> {
        self.ensure_screen();
        let done = self.screen.write(frame);
        if let Some(usb) = &*lock(&self.usb) {
            usb.show(frame);
            return Ok(()); // no Push3, no hook
        }
        done.map_err(|e| e.to_string())
    }

    /// A picture that `draw` makes.
    fn show(&self, draw: impl FnOnce(&mut push_draw::Canvas)) -> Result<(), String> {
        let mut canvas = push_draw::Canvas::new(push_draw::FRAME_W, push_draw::FRAME_H);
        draw(&mut canvas);
        let mut frame = new_frame();
        push_draw::encode(&canvas, &mut frame);
        self.write(&frame)
    }

    /// Black first: what stood there is old.
    fn take_screen(&self) {
        if self.mode() != OURS {
            let done = self.write(&new_frame()).and_then(|_| self.set_mode(OURS));
            if let Err(e) = done {
                log!("surface: take the screen: {e}");
            }
        }
    }

    fn direct(&self) -> bool {
        lock(&self.usb).is_some()
    }

    /// Only while Push3 does not run. Off: it is free again when we come back.
    fn set_direct(&self, on: bool) -> Result<(), String> {
        let mut usb = lock(&self.usb);
        if on == usb.is_some() {
            return Ok(());
        }
        if !on {
            *usb = None;
        } else if self.app.quiet() {
            return Err(QUIET.into());
        } else {
            *usb = Some(Usb::claim().map_err(|e| e.to_string())?);
        }
        log!("display: direct USB {}", if on { "on" } else { "off" });
        Ok(())
    }

    /// uninstall.sh and install.sh make the folder of Push Display new. Then ours are deleted files, and
    /// the hook reads the new ones.
    fn shared(self: &Arc<Self>) {
        loop {
            thread::sleep(LOOK);
            if self.app.quiet() {
                continue;
            }
            self.ensure_screen();
            self.wants.ensure();
            self.wants.recheck();
            let new = [
                self.screen.recheck(),
                self.screen.restarted(),
                self.filter.recheck(),
            ];
            if new.contains(&true) {
                self.look_for_regions(); // another hook can be in the Push app now
                self.surface_soon(|s, io| s.new_hook(io));
            }
        }
    }

    // ---- the surface

    fn surface(&self) -> MutexGuard<'_, Surface> {
        lock(&self.surface)
    }

    fn with_surface<T>(&self, f: impl FnOnce(&mut Surface, &dyn Io) -> T) -> T {
        f(&mut self.surface(), self)
    }

    fn surface_soon(&self, f: impl FnOnce(&mut Surface, &dyn Io) + Send + 'static) {
        let work: Work = Box::new(|p| p.with_surface(f));
        if self.queue.0.try_send(work).is_err() {
            log!("surface: too many presses wait, one is lost");
        }
    }

    fn run_surface(self: &Arc<Self>) {
        let Some(queue) = lock(&self.queue.1).take() else {
            return;
        };
        loop {
            let waits = self.surface().waits(); // not in the match: it would keep the lock while we wait
            let next = match waits {
                true => queue.recv_timeout(Duration::from_secs(1)),
                false => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(work) => work(self),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.with_surface(|s, io| {
                if s.waits() {
                    s.tick(io);
                }
            });
        }
    }

    // ---- start and end

    /// Buttons and screen to Live. true: somebody had them.
    fn free(&self) -> bool {
        let had = self.intercept();
        if had {
            self.set_filter(false, Pass::default());
        }
        let drawn = self.mode() != LIVE && self.set_mode(LIVE).is_ok();
        had || drawn
    }

    fn start(self: &Arc<Self>) {
        self.load_config();
        self.tabs.load();
        self.spawn("osd", osd::run);
        self.spawn("surface", |p| p.run_surface());
        // Whoever had buttons and lights before this start: nobody has them now.
        let taken = self.app.hello.freed || self.intercept();
        if taken {
            self.lights_taken();
        }
        if self.free() {
            log!("screen and buttons were still taken from before this start; given back to Push3");
        }
        if self.app.quiet() {
            // it ends when Push3 has the hook all the same. Who has the screen then keeps it
            self.screen.keep_mode();
        }
        if splash::wanted(self) {
            self.spawn("splash", |p| splash::at_power_on(p));
        }
        self.spawn("shared files", |p| p.shared());
        self.spawn("intercept", |p| p.watch_intercept());
        self.ensure_screen();
        self.spawn("midi", move |p| {
            while p.app.quiet() {
                thread::sleep(LOOK);
            }
            let settled = push_midi::wait_settled();
            if let Err(e) = p.open_wire(&settled) {
                log!("midi out: {e}. New try each 30 s, for 5 minutes");
                p.spawn("midi out", move |p| p.try_wire(taken));
            }
            if taken {
                p.restore_soon();
            }
            devview::start(p);
            p.read_midi(&settled);
        });
        self.spawn("mouse", |p| {
            // before a system update we open nothing
            while p.app.quiet() {
                thread::sleep(LOOK);
            }
            p.read_mouse(&push_midi::wait_settled());
        });
    }

    fn open_wire(&self, settled: &push_midi::Settled) -> io::Result<()> {
        let out = push_midi::Out::open(settled, "Push Manager")?;
        self.midi.set_wire(Box::new(out));
        Ok(())
    }

    /// The kernel had no sequencer at our start. `taken`: Live's lights are not painted yet.
    fn try_wire(&self, taken: bool) {
        let settled = push_midi::wait_settled();
        for left in (0..10).rev() {
            thread::sleep(Duration::from_secs(30));
            match self.open_wire(&settled) {
                Ok(()) => {
                    log!("midi out: open");
                    if taken {
                        self.me().restore_soon();
                    }
                    return;
                }
                Err(e) if left == 0 => log!("midi out: {e}. No lights until the next start"),
                Err(_) => {}
            }
        }
    }

    /// The first line is large. Not over an app that has the screen.
    fn say(&self, lines: &[&str]) {
        if self.mode() > OURS || !self.screen.connected() {
            return;
        }
        let size = |i| if i == 0 { 3 } else { 2 };
        let lines = lines
            .iter()
            .enumerate()
            .map(|(i, l)| (String::from(*l), size(i)));
        self.osd.show(lines.collect(), Duration::from_secs(6), None);
    }

    /// A PIN for a plugin window. None: it goes away. Comes back at once.
    fn show_pin(&self, lines: Vec<link::Line>, seconds: u64) -> io::Result<()> {
        if lines.is_empty() {
            self.osd.pin_away_soon();
            return Ok(());
        }
        if self.mode() > OURS || !self.screen.connected() {
            return Err(io::Error::other("the screen of the Push does not answer"));
        }
        let time = Duration::from_secs(seconds.clamp(1, 600));
        let number = self.app.pin.on(time);
        let lines = lines
            .into_iter()
            .map(|(text, scale)| (text, scale.into()))
            .collect();
        // here, not in the thread: "away" can come at once
        let (send, away) = tokio::sync::oneshot::channel();
        self.osd.show(lines, time, Some(send));
        self.later(move |p| {
            let _ = away.blocking_recv(); // it is never sent, only dropped
            p.pin_gone();
            p.app.pin.off(number);
            log!("PIN gone");
        });
        Ok(())
    }

    /// It is not in our picture any more. Until the hook has sent a new one it is in the mirror, and a
    /// moment longer in what was encoded last.
    fn pin_gone(&self) {
        let mirror = Mirror::at(&self.at.display.join("mirror"));
        mirror.ensure();
        if !mirror.connected() {
            return;
        }
        // one can be on its way: two. None comes: Live has stopped
        let (mut seq, mut n, end) = (mirror.seq(), 0, Instant::now() + Duration::from_secs(1));
        while n < 2 && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
            let now = mirror.seq();
            if now != seq {
                (seq, n) = (now, n + 1);
            }
        }
        thread::sleep(picture::GAP * 2);
    }

    /// The program ends: nothing of ours stays on the Push. Short, no waiting.
    fn end(&self) {
        self.osd.pin_away();
        self.free();
    }
}

pub fn routes(app: Arc<App>) -> Router {
    let at = At::push(&app);
    debug_assert_eq!(at.display.join("framebuf"), PathBuf::from(FRAMEBUF));
    let p = Push::new(app.clone(), at, Box::new(Inside(app)));
    if owns(&p.app) {
        p.start();
        let (restart, power) = (p.clone(), p.clone());
        p.app.on_restart(move || restart.make_way());
        let (save, say) = (p.clone(), p.clone());
        p.app.on_save(move || save.press_for_live(CC_SAVE));
        p.app.on_say(move |lines| say.say(lines));
        p.app.on_battery(move || {
            let state = power.power.latest(Instant::now())?;
            Some((state.level, state.label()))
        });
        let (show, ready) = (p.clone(), p.clone());
        p.app
            .link
            .on_show(move |lines, seconds| show.show_pin(lines, seconds));
        p.app.on_screen(move || {
            ready.ensure_screen();
            ready.screen.connected()
        });
        let end = p.clone();
        // for as long as we run
        std::mem::forget(p.app.at_end(move || end.end()));
    }
    router(&p)
}

fn owns(app: &App) -> bool {
    app.hello.owns.iter().any(|s| s == "screen")
}

fn router(p: &Arc<Push>) -> Router {
    midi_http::routes(p)
        .merge(display_http::routes(p))
        .merge(surface_http::routes(p))
        .merge(window::host::routes(p))
}
