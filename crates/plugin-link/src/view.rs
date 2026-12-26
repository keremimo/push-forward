//! the plugin's own window, for the page. it is the window of the plugin that plays: no second copy.
//!
//! a plugin draws on the screen that Live's process has (DISPLAY). nobody sees that screen, so our
//! window can lie on top of all, in the corner. the window program reads it from there (mirror.rs).
//! all of this runs on the link's thread: our frame and run loop, the plugin's timers and its X events.

use crate::com::{Com, FdHandlerV, Id, Me, TimerHandlerV};
use crate::lock;
use crate::real::{Device, Frame, GONE, Jobs, View, fd_ready, timer_fire, to_screen};
use crate::wire::message;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, StackMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;

/// X has no larger window, and the screen no larger size that we ask for
const MOST: i32 = 4096;
/// a plugin that names no size
const PLAIN: (i32, i32) = (800, 600);
/// how often we look at the plugin's connection to the screen without news from it. its X library
/// reads ahead: a press can lie in the library, and the socket says nothing. a call without news is
/// safe there: such a handler asks the library what waits, it never waits itself
const LOOK: Duration = Duration::from_millis(20);
/// a timer of 0 ms would take the thread
const SHORTEST: Duration = Duration::from_millis(1);

struct Timer {
    handler: Com<TimerHandlerV>,
    every: Duration,
    next: Instant,
}

#[derive(Default)]
struct Asked {
    /// with: it is a connection to an X screen
    fds: Vec<(i32, Com<FdHandlerV>, bool)>,
    timers: Vec<Timer>,
    size: Option<(i32, i32)>,
}

/// what the plugin has registered at our run loop
#[derive(Default)]
struct List(Mutex<Asked>);

impl Jobs for List {
    fn add_fd(&self, fd: i32, handler: Com<FdHandlerV>) {
        lock(&self.0).fds.push((fd, handler, to_screen(fd)));
    }

    fn remove_fd(&self, handler: Me) {
        lock(&self.0).fds.retain(|(_, h, _)| h.me() != handler);
    }

    fn add_timer(&self, handler: Com<TimerHandlerV>, ms: u64) {
        let every = Duration::from_millis(ms).max(SHORTEST);
        lock(&self.0).timers.push(Timer {
            handler,
            every,
            next: Instant::now() + every,
        });
    }

    fn remove_timer(&self, handler: Me) {
        lock(&self.0).timers.retain(|t| t.handler.me() != handler);
    }

    fn want(&self, width: i32, height: i32) {
        lock(&self.0).size = Some((width, height));
    }
}

pub struct Shown {
    x: RustConnection,
    root: u32,
    window: u32,
    view: View,
    _frame: Frame,
    list: Arc<List>,
    size: (u16, u16),
    /// of the screen, if we made it larger
    before: Option<(u16, u16)>,
    display: String,
    /// the last look at the plugin's connection to the screen
    looked: Instant,
    /// the last news from one of the plugin's files
    news: Instant,
}

/// the screen is this large at least before a plugin loads. a Windows plugin keeps the size that the
/// screen had when its first program started, and draws nothing outside of it
const ROOMY: (u16, u16) = (2560, 1600);

/// before the real plugin loads. no screen or no luck: nothing, the plugin loads all the same
pub fn roomy() {
    let grow = || -> Result<(), Box<dyn std::error::Error>> {
        std::env::var("DISPLAY")?;
        let (x, screen) = x11rb::connect(None)?;
        let root = x.setup().roots.get(screen).ok_or("no root")?.root;
        let now = x.get_geometry(root)?.reply()?;
        let (width, height) = (now.width.max(ROOMY.0), now.height.max(ROOMY.1));
        if (width, height) != (now.width, now.height) {
            x.randr_set_screen_size(root, width, height, mm(width), mm(height))?
                .check()?;
        }
        Ok(())
    };
    let _ = grow();
}

/// of a screen with 96 dots per inch
fn mm(n: u16) -> u32 {
    u32::from(n) * 254 / 960
}

fn limits((width, height): (i32, i32)) -> (u16, u16) {
    let fit = |n: i32| n.clamp(1, MOST) as u16;
    (fit(width), fit(height))
}

impl Shown {
    pub fn open(device: &Device, scale: f32) -> Result<Shown, String> {
        let display = std::env::var("DISPLAY").map_err(|_| "Live has no screen for windows")?;
        let (x, screen) = x11rb::connect(None).map_err(|e| format!("Live's screen: {e}"))?;
        let root = x
            .setup()
            .roots
            .get(screen)
            .map(|s| s.root)
            .ok_or("Live's screen has no root")?;
        let view = View::of(device).ok_or("This plugin has no window of its own.")?;
        let list = Arc::new(List::default());
        let frame = Frame::new(list.clone());
        view.set_frame(Some(&frame));
        if scale > 1.01 {
            view.set_scale(scale);
        }
        let size = view.size().filter(|(w, h)| *w > 0 && *h > 0);
        let size = limits(size.unwrap_or(PLAIN));
        let window = x.generate_id().map_err(|e| e.to_string())?;
        let mut shown = Shown {
            x,
            root,
            window,
            view,
            _frame: frame,
            list,
            size,
            before: None,
            looked: Instant::now(),
            news: Instant::now(),
            display,
        };
        if let Err(e) = shown.make() {
            return Err(format!("Live's screen: {e}"));
        }
        if !shown.view.attach(window) {
            return Err("The plugin did not open its window.".into());
        }
        Ok(shown)
    }

    /// our window: no window manager touches it, and it is on top
    fn make(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let aux = CreateWindowAux::new()
            .background_pixel(0)
            .override_redirect(1);
        let (width, height) = self.size;
        let kind = WindowClass::INPUT_OUTPUT;
        #[rustfmt::skip]
        self.x.create_window(x11rb::COPY_DEPTH_FROM_PARENT, self.window, self.root, 0, 0, width, height, 0, kind, 0, &aux)?;
        self.room()?;
        self.x.map_window(self.window)?;
        let top = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        self.x.configure_window(self.window, &top)?;
        // the plugin has a connection of its own: the window must be there before it looks
        self.x.get_input_focus()?.reply()?;
        Ok(())
    }

    /// the screen is as large as our window at least. X shows nothing outside of it
    fn room(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let now = self.x.get_geometry(self.root)?.reply()?;
        let (width, height) = (now.width.max(self.size.0), now.height.max(self.size.1));
        if (width, height) == (now.width, now.height) {
            return Ok(());
        }
        self.before.get_or_insert((now.width, now.height));
        let set = self
            .x
            .randr_set_screen_size(self.root, width, height, mm(width), mm(height))?;
        set.check()?;
        Ok(())
    }

    /// V: number of the window, its size, the plugin's class, and the screen
    pub fn told(&self, class: &Id) -> Vec<u8> {
        let mut data = self.window.to_le_bytes().to_vec();
        data.extend(u32::from(self.size.0).to_le_bytes());
        data.extend(u32::from(self.size.1).to_le_bytes());
        data.extend(class);
        data.extend(self.display.as_bytes());
        message(b'V', &data)
    }

    /// what the plugin waits for
    pub fn fds(&self) -> Vec<i32> {
        lock(&self.list.0).fds.iter().map(|(fd, ..)| *fd).collect()
    }

    /// its next timer
    pub fn due(&self) -> Option<Instant> {
        let asked = lock(&self.list.0);
        let timer = asked.timers.iter().map(|t| t.next).min();
        let look = asked.fds.iter().any(|(.., screen)| *screen);
        let look = look.then(|| self.looked + LOOK);
        timer.into_iter().chain(look).min()
    }

    /// lets the plugin work. `news`: what poll said of each of `fds`. true: the window has a new size
    pub fn work(&mut self, fds: &[i32], news: &[i16]) -> bool {
        // a handler that does not read its file (another thread of the plugin does) would have us
        // turn in circles at full speed
        if news.iter().any(|n| *n != 0) {
            if self.news.elapsed() < SHORTEST {
                std::thread::sleep(SHORTEST);
            }
            self.news = Instant::now();
        }
        let look = self.looked.elapsed() >= LOOK;
        if look {
            self.looked = Instant::now();
        }
        for (fd, news) in fds.iter().zip(news) {
            // not while we hold the list: the plugin changes it in there
            let handler = {
                let mut asked = lock(&self.list.0);
                if news & GONE != 0 {
                    asked.fds.retain(|(f, ..)| f != fd); // closed: it would wake us for ever
                    continue;
                }
                let found = asked.fds.iter().find(|(f, ..)| f == fd);
                let found = found.filter(|(.., screen)| *news != 0 || (look && *screen));
                found.map(|(_, h, _)| h.clone())
            };
            if let Some(handler) = handler {
                fd_ready(&handler, *fd);
            }
        }
        let now = Instant::now();
        let due: Vec<_> = {
            let mut asked = lock(&self.list.0);
            let due = asked.timers.iter_mut().filter(|t| t.next <= now);
            due.map(|t| {
                t.next = (t.next + t.every).max(now); // late: no pile of calls
                t.handler.clone()
            })
            .collect()
        };
        for handler in due {
            timer_fire(&handler);
        }
        let wanted = lock(&self.list.0).size.take().map(limits);
        match wanted {
            Some(size) if size != self.size => {
                self.resize(size);
                true
            }
            _ => false,
        }
    }

    fn resize(&mut self, size: (u16, u16)) {
        self.size = size;
        let aux = ConfigureWindowAux::new()
            .width(u32::from(size.0))
            .height(u32::from(size.1));
        let _ = self.x.configure_window(self.window, &aux);
        if let Err(e) = self.room() {
            eprintln!("push-link: size of Live's screen: {e}");
        }
        let _ = self.x.get_input_focus().map(|sent| sent.reply());
        self.view.set_size(size.0.into(), size.1.into());
    }
}

impl Drop for Shown {
    /// the plugin lets go of its window first: a request for a window that is gone can end a program
    fn drop(&mut self) {
        self.view.remove();
        self.view.set_frame(None);
        *lock(&self.list.0) = Asked::default();
        let _ = self.x.destroy_window(self.window);
        if let Some((width, height)) = self.before {
            let mm = |n: u16| u32::from(n) * 254 / 960;
            let _ = self
                .x
                .randr_set_screen_size(self.root, width, height, mm(width), mm(height));
        }
        let _ = self.x.get_input_focus().map(|sent| sent.reply());
    }
}
