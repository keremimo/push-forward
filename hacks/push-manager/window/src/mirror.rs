//! The window of the plugin that plays in Live, shown on our screen. No second copy of the plugin.
//!
//! The plugin in Live draws on the screen that Live has: nobody sees that one. Our link in Live
//! (crates/plugin-link, view.rs) opens the plugin's window there, in the corner and on top. We read its
//! picture from there and draw it into our window, and what mouse and keyboard do in our window, we do
//! there. So the page shows the real thing, and a knob that turns there has turned in Live.

use crate::link::{Link, Message, View};
use crate::pace::Pace;
use crate::screen::{Screen, keys};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use std::collections::HashMap;
use std::error::Error;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::damage::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, InputFocus, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

type Done<T = ()> = Result<T, Box<dyn Error>>;

/// For the link to say that it knows how to open a window.
const HEARS: Duration = Duration::from_secs(2);
/// For the plugin to open its window.
const OPENS: Duration = Duration::from_secs(20);
const ALIVE: Duration = Duration::from_secs(2);
/// Between two pictures, at least. A plugin that moves all the time must not take a processor.
const FRAME: Duration = Duration::from_millis(40);
/// The whole picture again, so often: if Live's screen did not tell of a change.
const WHOLE: Duration = Duration::from_secs(1);
/// So long the keys are known to go to the plugin.
const FOCUS: Duration = Duration::from_secs(1);
/// Of a preset.
const PRESET: u64 = 64 << 20;

/// X's numbers of events, for XTEST.
const KEY_DOWN: u8 = 2;
const KEY_UP: u8 = 3;
const BUTTON_DOWN: u8 = 4;
const BUTTON_UP: u8 = 5;
const MOTION: u8 = 6;

/// A part of the picture: left, top, right, bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area(i32, i32, i32, i32);

impl Area {
    fn with(self, other: Area) -> Area {
        Area(
            self.0.min(other.0),
            self.1.min(other.1),
            self.2.max(other.2),
            self.3.max(other.3),
        )
    }

    /// What of it is inside of a picture of this size. None: nothing.
    fn inside(self, width: u32, height: u32) -> Option<Area> {
        let (width, height) = (
            width.min(i32::MAX as u32) as i32,
            height.min(i32::MAX as u32) as i32,
        );
        let cut = Area(
            self.0.max(0),
            self.1.max(0),
            self.2.min(width),
            self.3.min(height),
        );
        (cut.0 < cut.2 && cut.1 < cut.3).then_some(cut)
    }
}

/// Live's screen.
struct Far {
    x: RustConnection,
    root: Window,
    window: Window,
    size: (u32, u32),
    /// Changed since the last picture.
    dirty: Option<Area>,
    drawn: Instant,
    whole: Instant,
    /// Key of a sign there.
    keys: HashMap<u32, u8>,
    focused: Option<Instant>,
    /// None: pictures come once in a second there.
    pace: Option<Pace>,
}

impl Far {
    fn open(view: &View) -> Done<Far> {
        let (x, screen) = x11rb::connect(Some(&view.display))?;
        let root = x.setup().roots.get(screen).ok_or("no screen")?.root;
        x.damage_query_version(1, 1)?.reply()?;
        x.xtest_get_version(2, 2)?.reply()?;
        let watch = x.generate_id()?;
        x.damage_create(watch, root, damage::ReportLevel::DELTA_RECTANGLES)?
            .check()?;
        let mut there = HashMap::new();
        let mut all: Vec<_> = keys(&x)?.into_iter().collect();
        all.sort();
        for (key, signs) in all {
            // without Shift first: the user's Shift comes as a key of its own
            for sign in signs.into_iter().filter(|s| *s != 0) {
                there.entry(sign).or_insert(key);
            }
        }
        let pace = Pace::open(&x, root);
        let now = Instant::now();
        let mut far = Far {
            x,
            root,
            window: view.window,
            size: (view.width, view.height),
            dirty: Some(Area(0, 0, i32::MAX, i32::MAX)),
            drawn: now - FRAME,
            whole: now,
            keys: there,
            focused: None,
            pace,
        };
        far.give_focus()?;
        Ok(far)
    }

    /// To the plugin's own window in ours, if it is there yet.
    fn give_focus(&mut self) -> Done<bool> {
        let inner = self.x.query_tree(self.window)?.reply().ok();
        let to = inner.and_then(|tree| tree.children.last().copied());
        let to = to.unwrap_or(self.window);
        self.x
            .set_input_focus(InputFocus::PARENT, to, x11rb::CURRENT_TIME)?;
        let now = self.x.get_input_focus()?.reply()?.focus;
        if now == to {
            self.focused = Some(Instant::now());
        }
        Ok(now == to)
    }

    fn events(&mut self) -> Done {
        while let Some(event) = self.x.poll_for_event()? {
            if let Event::DamageNotify(e) = event {
                let (x, y) = (i32::from(e.area.x), i32::from(e.area.y));
                let area = Area(
                    x,
                    y,
                    x + i32::from(e.area.width),
                    y + i32::from(e.area.height),
                );
                self.dirty = Some(self.dirty.map_or(area, |all| all.with(area)));
                // else it tells of nothing more
                self.x.damage_subtract(e.damage, 0u32, 0u32)?;
            }
        }
        self.x.flush()?;
        Ok(())
    }

    /// How long until the next picture is due. None: nothing to draw.
    fn due(&self) -> Option<Duration> {
        let frame = self
            .dirty
            .map(|_| FRAME.saturating_sub(self.drawn.elapsed()));
        let whole = WHOLE.saturating_sub(self.whole.elapsed());
        let rest = self.pace.as_ref().and_then(Pace::due).unwrap_or(whole);
        Some(frame.map_or(whole, |frame| frame.min(whole)).min(rest))
    }

    /// Draws what has changed into our window.
    fn draw(&mut self, near: &Screen) -> Done {
        if let Some(pace) = &self.pace {
            pace.rest(&self.x);
        }
        let now = Instant::now();
        if now.duration_since(self.whole) >= WHOLE {
            self.whole = now;
            self.dirty = Some(Area(0, 0, i32::MAX, i32::MAX));
        }
        if now.duration_since(self.drawn) < FRAME {
            return Ok(());
        }
        let Some(dirty) = self.dirty.take() else {
            return Ok(());
        };
        self.drawn = now;
        // the screen can be smaller than the window for a moment: outside of it X gives nothing
        let screen = self.x.get_geometry(self.root)?.reply()?;
        let inside = dirty
            .inside(self.size.0, self.size.1)
            .and_then(|a| a.inside(screen.width.into(), screen.height.into()));
        let Some(Area(left, top, right, bottom)) = inside else {
            return Ok(());
        };
        let (width, height) = ((right - left) as u16, (bottom - top) as u16);
        // with all that lies on it: a menu of the plugin is a window of its own
        let got = self
            .x
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                left as i16,
                top as i16,
                width,
                height,
                !0,
            )?
            .reply();
        let Ok(picture) = got else {
            return Ok(()); // the screen changed its size in between
        };
        if picture.depth == 24 && picture.data.len() == usize::from(width) * usize::from(height) * 4
        {
            near.draw(left as i16, top as i16, width, &picture.data)?;
        }
        Ok(())
    }

    /// The user does something: the plugin's pictures come fast for a while.
    fn used(&self) {
        if let Some(pace) = &self.pace {
            pace.used(&self.x);
        }
    }

    /// Before the link closes the window: it gives the screen its old size back.
    fn close(&mut self) {
        if let Some(pace) = self.pace.take() {
            pace.close(&self.x);
        }
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Done {
        self.used();
        self.x
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0)?;
        Ok(())
    }

    /// Inside of the plugin's window only: beside it is Live's own.
    fn point(&self, x: i16, y: i16) -> Done {
        let (width, height) = (self.size.0.min(32767) as i16, self.size.1.min(32767) as i16);
        self.fake(MOTION, 0, x.clamp(0, width - 1), y.clamp(0, height - 1))
    }

    /// Keys go to the window that has the focus. That must be the plugin's, never Live's own.
    fn focus(&mut self) -> Done<bool> {
        if self.focused.is_some_and(|at| at.elapsed() < FOCUS) {
            return Ok(true);
        }
        let mut at = self.x.get_input_focus()?.reply()?.focus;
        for _ in 0..32 {
            if at == self.window {
                self.focused = Some(Instant::now());
                return Ok(true);
            }
            if at <= 1 || at == self.root {
                break;
            }
            at = match self.x.query_tree(at)?.reply() {
                Ok(tree) => tree.parent,
                Err(_) => break,
            };
        }
        self.give_focus()
    }

    fn key(&mut self, sign: u32, down: bool) -> Done {
        let Some(key) = self.keys.get(&sign).copied() else {
            return Ok(()); // Live's screen has no key for it
        };
        // a key that goes up is never held back: it would stay down
        if down && !self.focus()? {
            return Ok(());
        }
        self.fake(if down { KEY_DOWN } else { KEY_UP }, key, 0, 0)
    }
}

/// Also when we end with an error: the output must not stay on.
impl Drop for Far {
    fn drop(&mut self) {
        self.close();
    }
}

/// None: it is gone, or too large.
fn read_preset(path: &Path) -> Option<Vec<u8>> {
    let mut state = Vec::new();
    let file = File::open(path).ok()?;
    file.take(PRESET + 1).read_to_end(&mut state).ok()?;
    (!state.is_empty() && state.len() as u64 <= PRESET).then_some(state)
}

fn hex(class: &[u8; 16]) -> String {
    class.iter().map(|c| format!("{c:02X}")).collect()
}

fn opened(message: Message) -> Option<Result<View, String>> {
    match message {
        Message::View(view) => Some(Ok(view)),
        Message::Failed(why) => Some(Err(why)),
        _ => None,
    }
}

/// Asks the plugin in Live for its own window. None: the link in Live is an older one that has no
/// windows, until Live starts again.
pub fn ask(link: &mut Link, scale: f32) -> Done<Option<View>> {
    link.send(&Message::Show(scale))?;
    let heard = |message| matches!(message, Message::Heard).then_some(());
    if link.wait_for(HEARS, heard).is_err() {
        return Ok(None);
    }
    Ok(Some(link.wait_for(OPENS, opened)??))
}

/// Until the end of `input`, of a screen or of the link.
pub fn run(
    mut link: Link,
    view: View,
    near: &Screen,
    name: &str,
    input: &mut (impl Read + AsFd),
    out: &mut File,
) -> Done {
    let mut far = Far::open(&view).map_err(|e| format!("Live's screen: {e}"))?;
    near.make(name, view.width as i32, view.height as i32, true)?;
    near.hear()?;
    let signs = near.keys()?;
    writeln!(out, "class {}", hex(&view.class))?;
    writeln!(out, "open {} {} {name}", view.width, view.height)?;
    writeln!(out, "alive")?;
    let (mut alive, mut said) = (Instant::now(), String::new());
    loop {
        let most = far.due().map_or(ALIVE / 2, |t| t.min(ALIVE / 2));
        let mut fds = [
            PollFd::from_borrowed_fd(near.fd(), PollFlags::IN),
            PollFd::from_borrowed_fd(input.as_fd(), PollFlags::IN),
            PollFd::new(link.stream(), PollFlags::IN),
            PollFd::from_borrowed_fd(far.x.stream().as_fd(), PollFlags::IN),
        ];
        let most = rustix::event::Timespec::try_from(most.max(Duration::from_millis(1)))?;
        match poll(&mut fds, Some(&most)) {
            Err(Errno::INTR) => continue,
            done => done?,
        };
        let news = fds.map(|fd| !fd.revents().is_empty());
        if alive.elapsed() >= ALIVE {
            alive = Instant::now();
            writeln!(out, "alive")?; // nobody reads: we end
        }
        while let Some(event) = near.next()? {
            match event {
                Event::MotionNotify(e) => {
                    far.point(e.event_x, e.event_y)?;
                }
                Event::ButtonPress(e) => {
                    far.point(e.event_x, e.event_y)?;
                    far.fake(BUTTON_DOWN, e.detail, 0, 0)?;
                }
                Event::ButtonRelease(e) => {
                    far.point(e.event_x, e.event_y)?;
                    far.fake(BUTTON_UP, e.detail, 0, 0)?;
                }
                Event::KeyPress(e) => {
                    let shift = usize::from(u16::from(e.state) & 1 != 0);
                    let both = signs.get(&e.detail).copied().unwrap_or_default();
                    let sign = if both[shift] != 0 {
                        both[shift]
                    } else {
                        both[0]
                    };
                    far.key(sign, true)?;
                }
                Event::KeyRelease(e) => {
                    let shift = usize::from(u16::from(e.state) & 1 != 0);
                    let both = signs.get(&e.detail).copied().unwrap_or_default();
                    let sign = if both[shift] != 0 {
                        both[shift]
                    } else {
                        both[0]
                    };
                    far.key(sign, false)?;
                }
                _ => {}
            }
        }
        if news[1] {
            let mut piece = [0; 256];
            let n = input.read(&mut piece)?;
            if n == 0 {
                far.close();
                let _ = link.send(&Message::Hide);
                return Ok(());
            }
            said.push_str(&String::from_utf8_lossy(&piece[..n]));
            while let Some(end) = said.find('\n') {
                let preset = said[..end].strip_prefix("load ");
                if let Some(state) = preset.and_then(|path| read_preset(Path::new(path))) {
                    // the plugin in Live takes it, and its window shows it
                    far.used();
                    link.send(&Message::State(state))?;
                }
                said.drain(..=end);
            }
        }
        if news[2] {
            for message in link.receive()? {
                if let Message::View(view) = message {
                    far.window = view.window;
                    far.size = (view.width, view.height);
                    far.dirty = Some(Area(0, 0, i32::MAX, i32::MAX));
                    near.resize(view.width as i32, view.height as i32);
                    writeln!(out, "open {} {} {name}", view.width, view.height)?;
                }
            }
        }
        far.events()?;
        far.draw(near)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_part_stays_inside_of_the_picture() {
        let all = Area(0, 0, i32::MAX, i32::MAX);
        assert_eq!(all.inside(800, 600), Some(Area(0, 0, 800, 600)));
        assert_eq!(
            Area(790, -5, 900, 10).inside(800, 600),
            Some(Area(790, 0, 800, 10))
        );
        assert_eq!(Area(800, 0, 900, 10).inside(800, 600), None);
        assert_eq!(Area(5, 5, 5, 9).inside(800, 600), None);
        let both = Area(10, 20, 30, 40).with(Area(0, 25, 15, 90));
        assert_eq!(both, Area(0, 20, 30, 90));
    }

    #[test]
    fn a_class_is_written_as_push_manager_reads_it() {
        let mut class = [0; 16];
        class[0] = 0x56;
        class[15] = 0xAB;
        assert_eq!(hex(&class), "560000000000000000000000000000AB");
    }
}
