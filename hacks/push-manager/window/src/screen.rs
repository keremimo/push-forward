//! Our window on Xvnc's screen. There is no window manager: size and focus are ours to set.

use rustix::fd::{AsFd, BorrowedFd};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::error::Error;
use x11rb::COPY_DEPTH_FROM_PARENT;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as _, ModeInfo};
use x11rb::protocol::render::{ConnectionExt as _, PictType};
use x11rb::protocol::xinput::{self, ConnectionExt as _, EventMask as Raw, XIEventMask};
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
    InputFocus, PropMode, Rectangle, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;

/// A message of a small plugin needs room too.
const LEAST: (u16, u16) = (640, 480);
const MOST: u16 = 4096;
/// Thinner: nothing to type in.
const SHADOW: u16 = 16;
/// The arrow in X's own cursors, and the largest cursor we copy.
pub const ARROW: u16 = 68;
const CURSOR: u16 = 256;

pub struct Screen {
    x: RustConnection,
    root: Window,
    pub window: Window,
    gc: u32,
    /// The mouse cursor of our window, and X's format for a picture with see-through pixels.
    cursor: Cell<u32>,
    argb: Cell<Option<u32>>,
    size: Cell<(u16, u16)>,
    /// A button, the wheel or a key since `pressed`.
    pressed: Cell<bool>,
    /// Open menus and dialogs: how far they reach to the right and down. A Windows plugin does not learn that the
    /// screen is small.
    menus: RefCell<HashMap<Window, (u16, u16)>>,
    /// Of all since the first of them opened.
    reach: Cell<(u16, u16)>,
}

type Done<T = ()> = Result<T, Box<dyn Error>>;

impl Screen {
    pub fn open() -> Done<Screen> {
        let (x, number) = x11rb::connect(None)?;
        let root = x.setup().roots[number].root;
        let window = x.generate_id()?;
        let gc = x.generate_id()?;
        Ok(Screen {
            x,
            root,
            window,
            gc,
            cursor: Cell::default(),
            argb: Cell::default(),
            size: Cell::default(),
            pressed: Cell::default(),
            menus: RefCell::default(),
            reach: Cell::default(),
        })
    }

    /// `fits`: the screen gets its size now, else with the first `resize`.
    pub fn make(&self, name: &str, width: i32, height: i32, fits: bool) -> Done {
        let (width, height) = limits(width, height);
        let input = WindowClass::INPUT_OUTPUT;
        let aux = CreateWindowAux::new().background_pixel(0);
        #[rustfmt::skip]
        self.x.create_window(COPY_DEPTH_FROM_PARENT, self.window, self.root, 0, 0, width, height, 0, input, 0, &aux)?;
        let (name_is, text) = (AtomEnum::WM_NAME, AtomEnum::STRING);
        x11rb::wrapper::ConnectionExt::change_property8(
            &self.x,
            PropMode::REPLACE,
            self.window,
            name_is,
            text,
            name.as_bytes(),
        )?;
        self.x.map_window(self.window)?;
        // to see other windows of the plugin
        let sees = EventMask::SUBSTRUCTURE_NOTIFY;
        let aux = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(sees);
        self.x.change_window_attributes(self.root, &aux)?;
        // raw events come to us too, whatever window has the mouse. A click of a phone or the wheel is
        // over before we look at the buttons
        self.x.xinput_xi_query_version(2, 2)?.reply()?;
        let presses = XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_KEY_PRESS;
        let masters = Raw {
            deviceid: xinput::Device::ALL_MASTER.into(),
            mask: vec![presses],
        };
        self.x
            .xinput_xi_select_events(self.root, &[masters])?
            .check()?;
        if fits {
            self.fit(width, height);
        }
        x11rb::wrapper::ConnectionExt::sync(&self.x)?;
        Ok(())
    }

    /// A compositor paints the ground of the screen grey when the screen names no picture for it. Ours
    /// is black, as X's own. Before the compositor starts. No luck: grey.
    pub fn black_ground(&self) {
        let set = || -> Done {
            let depth = self.x.get_geometry(self.root)?.reply()?.depth;
            let (picture, gc) = (self.x.generate_id()?, self.x.generate_id()?);
            self.x.create_pixmap(depth, picture, self.root, 1, 1)?;
            let black = CreateGCAux::new().foreground(0);
            self.x.create_gc(gc, picture, &black)?;
            let all = Rectangle {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            };
            self.x.poly_fill_rectangle(picture, gc, &[all])?;
            self.x.free_gc(gc)?;
            let name = self.x.intern_atom(false, b"_XROOTPMAP_ID")?.reply()?.atom;
            x11rb::wrapper::ConnectionExt::change_property32(
                &self.x,
                PropMode::REPLACE,
                self.root,
                name,
                AtomEnum::PIXMAP,
                &[picture],
            )?;
            x11rb::wrapper::ConnectionExt::sync(&self.x)?;
            Ok(())
        };
        let _ = set();
    }

    /// Without a window of ours: to see those of another program. Gives the size of the screen.
    pub fn see_windows(&self) -> Done<(u16, u16)> {
        let sees = EventMask::SUBSTRUCTURE_NOTIFY;
        let aux = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(sees);
        self.x.change_window_attributes(self.root, &aux)?.check()?;
        let now = self.x.get_geometry(self.root)?.reply()?;
        Ok((now.width, now.height))
    }

    pub fn resize(&self, width: i32, height: i32) {
        let (width, height) = limits(width, height);
        if self.size.get() == (width, height) {
            return;
        }
        let aux = ConfigureWindowAux::new()
            .width(u32::from(width))
            .height(u32::from(height));
        let _ = self.x.configure_window(self.window, &aux);
        self.fit(width, height);
        let _ = self.x.flush();
    }

    /// The screen gets the size of the window: the page shows all of it, and nothing else.
    fn fit(&self, width: u16, height: u16) {
        self.size.set((width, height));
        let first = (width.max(LEAST.0), height.max(LEAST.1));
        let reach = self.reach.get();
        let (width, height) = (first.0.max(reach.0), first.1.max(reach.1));
        if let Err(e) = self.set_mode(width, height) {
            eprintln!("size of the screen: {e}");
        }
    }

    fn set_mode(&self, width: u16, height: u16) -> Done {
        let now = self.x.get_geometry(self.root)?.reply()?;
        if (now.width, now.height) == (width, height) {
            return Ok(());
        }
        let all = self.x.randr_get_screen_resources(self.root)?.reply()?;
        let (crtc, output) = match (all.crtcs.first(), all.outputs.first()) {
            (Some(crtc), Some(output)) => (*crtc, *output),
            _ => return Err("no output".into()),
        };
        let name = format!("{width}x{height}");
        let known = all
            .modes
            .iter()
            .find(|m| (m.width, m.height) == (width, height));
        let mode = match known {
            Some(mode) => mode.id,
            None => {
                let info = ModeInfo {
                    width,
                    height,
                    dot_clock: u32::from(width) * u32::from(height) * 60,
                    htotal: width,
                    vtotal: height,
                    name_len: name.len() as u16,
                    ..ModeInfo::default()
                };
                let made = self.x.randr_create_mode(self.root, info, name.as_bytes())?;
                made.reply()?.mode
            }
        };
        self.x.randr_add_output_mode(output, mode)?;
        let mm = |n: u16| u32::from(n) * 254 / 960;
        // the screen may never be smaller than what the output shows
        let (w, h) = (now.width.max(width), now.height.max(height));
        self.x
            .randr_set_screen_size(self.root, w, h, mm(w), mm(h))?
            .check()?;
        let set = self.x.randr_set_crtc_config(
            crtc,
            0,
            all.config_timestamp,
            0,
            0,
            mode,
            randr::Rotation::ROTATE0,
            &[output],
        )?;
        set.reply()?;
        let size = self
            .x
            .randr_set_screen_size(self.root, width, height, mm(width), mm(height));
        size?.check()?;
        Ok(())
    }

    /// Without it, the first click on a menu does nothing.
    pub fn focus(&self) {
        let inner = self
            .x
            .query_tree(self.window)
            .ok()
            .and_then(|q| q.reply().ok());
        let inner = inner.and_then(|tree| tree.children.last().copied());
        self.focus_on(inner.unwrap_or(self.window));
    }

    fn focus_on(&self, window: Window) {
        let to = InputFocus::PARENT;
        let _ = self.x.set_input_focus(to, window, x11rb::CURRENT_TIME);
        let _ = self.x.flush();
    }

    /// A menu that opened, moved, or None: closed.
    fn menu(&self, window: Window, at: Option<(i16, i16, u16, u16)>) {
        // in steps: its shadow is some more windows, a little larger
        let reach = |at: i16, size: u16| {
            let end = (i32::from(at) + i32::from(size)).clamp(0, MOST.into()) as u16;
            end.next_multiple_of(64)
        };
        let mut menus = self.menus.borrow_mut();
        match at {
            // helpers of Wine
            Some((.., w, h)) if w < 8 || h < 8 => {}
            Some((x, y, w, h)) => _ = menus.insert(window, (reach(x, w), reach(y, h))),
            None => _ = menus.remove(&window),
        }
    }

    /// While menus reach over the edge, the screen is larger, until all are closed.
    fn room_for_menus(&self) {
        let (width, height) = self.size.get();
        let was = self.reach.get();
        let menus = self.menus.borrow();
        let now = match menus.is_empty() {
            true => (0, 0),
            false => menus
                .values()
                .fold(was, |all, menu| (all.0.max(menu.0), all.1.max(menu.1))),
        };
        drop(menus);
        if now == was {
            return;
        }
        self.reach.set(now);
        if width > 0 {
            self.fit(width, height); // else still as large as at the start
            let _ = self.x.flush();
        }
    }

    /// A dialog of the plugin gets the keys, and gives them back when it closes.
    pub fn events(&self) -> Done {
        while let Some(event) = self.x.poll_for_event()? {
            match event {
                Event::XinputRawButtonPress(_) | Event::XinputRawKeyPress(_) => {
                    self.pressed.set(true);
                }
                Event::MapNotify(e) if e.window != self.window && e.event == self.root => {
                    // it can be gone by now. Wine has one over the whole screen that shows nothing
                    let (at, is) = (
                        self.x.get_geometry(e.window)?,
                        self.x.get_window_attributes(e.window)?,
                    );
                    let (Ok(at), Ok(is)) = (at.reply(), is.reply()) else {
                        continue;
                    };
                    if is.class == WindowClass::INPUT_ONLY {
                        continue;
                    }
                    self.menu(e.window, Some((at.x, at.y, at.width, at.height)));
                    // the shadow of a menu is a window too
                    if !e.override_redirect && at.width.min(at.height) >= SHADOW {
                        self.focus_on(e.window);
                    }
                }
                Event::ConfigureNotify(e) if self.menus.borrow().contains_key(&e.window) => {
                    self.menu(e.window, Some((e.x, e.y, e.width, e.height)));
                }
                Event::UnmapNotify(e) if e.window != self.window && e.event == self.root => {
                    self.menu(e.window, None);
                    let focus = self.x.get_input_focus()?.reply()?.focus;
                    // 0: none, 1: the root. a menu had no focus
                    if focus <= 1 || focus == self.root || focus == e.window {
                        self.focus();
                    }
                }
                _ => {}
            }
        }
        self.room_for_menus();
        Ok(())
    }

    /// The user has pressed something since the last call. After `events`.
    pub fn pressed(&self) -> bool {
        self.pressed.take()
    }

    /// A button or a key is down.
    pub fn down(&self) -> Done<bool> {
        let pointer = self.x.query_pointer(self.root)?.reply()?;
        let keys = self.x.query_keymap()?.reply()?;
        Ok(u16::from(pointer.mask) & 0x1f00 != 0 || keys.keys.iter().any(|k| *k != 0))
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.x.stream().as_fd()
    }

    /// Mouse and keys in our window come as events, for `next`. For a window that only shows another one.
    pub fn hear(&self) -> Done {
        let all = EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE;
        let aux = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(all);
        self.x.change_window_attributes(self.window, &aux)?;
        let aux = x11rb::protocol::xproto::CreateGCAux::new().graphics_exposures(0);
        self.x.create_gc(self.gc, self.window, &aux)?.check()?;
        self.focus_on(self.window);
        // an arrow, until the plugin's own cursor is known: without one the page shows none at all
        let (font, arrow) = (self.x.generate_id()?, self.x.generate_id()?);
        self.x.open_font(font, b"cursor")?;
        #[rustfmt::skip]
        self.x.create_glyph_cursor(arrow, font, font, ARROW, ARROW + 1, 0, 0, 0, !0, !0, !0)?;
        self.x.close_font(font)?;
        self.set_cursor(arrow)?;
        Ok(())
    }

    fn set_cursor(&self, cursor: u32) -> Done {
        let aux = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().cursor(cursor);
        self.x.change_window_attributes(self.window, &aux)?;
        let old = self.cursor.replace(cursor);
        if old != 0 {
            self.x.free_cursor(old)?;
        }
        self.x.flush()?;
        Ok(())
    }

    /// The mouse cursor over our window. `pixels` as XFixes gives them: one number a pixel, with how
    /// much of it is seen in the highest byte. A cursor that cannot be made leaves the old one.
    pub fn cursor(&self, width: u16, height: u16, hot: (u16, u16), pixels: &[u32]) -> Done {
        let fits = (1..=CURSOR).contains(&width) && (1..=CURSOR).contains(&height);
        if !fits || pixels.len() != usize::from(width) * usize::from(height) {
            return Ok(());
        }
        let format = match self.argb.get() {
            Some(format) => format,
            None => {
                let all = self.x.render_query_pict_formats()?.reply()?;
                let found = all.formats.iter().find(|f| {
                    let d = f.direct;
                    f.type_ == PictType::DIRECT
                        && f.depth == 32
                        && (d.alpha_shift, d.red_shift, d.green_shift, d.blue_shift)
                            == (24, 16, 8, 0)
                        && (d.alpha_mask, d.red_mask, d.green_mask, d.blue_mask)
                            == (255, 255, 255, 255)
                });
                let Some(found) = found else {
                    return Ok(());
                };
                self.argb.set(Some(found.id));
                found.id
            }
        };
        let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        let (pixmap, gc, picture, cursor) = (
            self.x.generate_id()?,
            self.x.generate_id()?,
            self.x.generate_id()?,
            self.x.generate_id()?,
        );
        self.x
            .create_pixmap(32, pixmap, self.window, width, height)?;
        self.x.create_gc(gc, pixmap, &Default::default())?;
        let z = x11rb::protocol::xproto::ImageFormat::Z_PIXMAP;
        self.x
            .put_image(z, pixmap, gc, width, height, 0, 0, 0, 32, &bytes)?;
        self.x
            .render_create_picture(picture, pixmap, format, &Default::default())?;
        let made = self.x.render_create_cursor(
            cursor,
            picture,
            hot.0.min(width - 1),
            hot.1.min(height - 1),
        )?;
        let made = made.check();
        self.x.render_free_picture(picture)?;
        self.x.free_gc(gc)?;
        self.x.free_pixmap(pixmap)?;
        match made {
            Ok(()) => self.set_cursor(cursor),
            Err(_) => Ok(self.x.flush()?),
        }
    }

    pub fn next(&self) -> Done<Option<Event>> {
        Ok(self.x.poll_for_event()?)
    }

    /// Pixels of 4 bytes each, as X gives them for a depth of 24.
    pub fn draw(&self, x: i16, y: i16, width: u16, data: &[u8]) -> Done {
        let format = x11rb::protocol::xproto::ImageFormat::Z_PIXMAP;
        let row = usize::from(width) * 4;
        // one request has a largest size
        let most = (x11rb::connection::RequestConnection::maximum_request_bytes(&self.x)
            .saturating_sub(64)
            / row.max(1))
        .clamp(1, 256);
        for (n, rows) in data.chunks(row * most).enumerate() {
            let (top, high) = (y + (n * most) as i16, (rows.len() / row.max(1)) as u16);
            self.x.put_image(
                format,
                self.window,
                self.gc,
                width,
                high,
                x,
                top,
                0,
                24,
                rows,
            )?;
        }
        self.x.flush()?;
        Ok(())
    }

    /// The first two signs of each key: without and with Shift.
    pub fn keys(&self) -> Done<HashMap<u8, [u32; 2]>> {
        keys(&self.x)
    }
}

/// The first two signs of each key of a screen: without and with Shift.
pub fn keys(x: &RustConnection) -> Done<HashMap<u8, [u32; 2]>> {
    let (first, last) = (x.setup().min_keycode, x.setup().max_keycode);
    let all = x.get_keyboard_mapping(first, last - first + 1)?.reply()?;
    let each = usize::from(all.keysyms_per_keycode).max(1);
    let signs = all.keysyms.chunks(each).enumerate().map(|(n, signs)| {
        let second = signs.get(1).copied().unwrap_or(0);
        (first + n as u8, [signs[0], second])
    });
    Ok(signs.collect())
}

fn limits(width: i32, height: i32) -> (u16, u16) {
    let fit = |n: i32| n.clamp(1, i32::from(MOST)) as u16;
    (fit(width), fit(height))
}
