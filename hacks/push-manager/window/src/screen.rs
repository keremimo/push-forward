//! Our window on Xvnc's screen. There is no window manager: size and focus are ours to set.

use rustix::fd::{AsFd, BorrowedFd};
use std::cell::Cell;
use std::error::Error;
use x11rb::COPY_DEPTH_FROM_PARENT;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as _, ModeInfo};
use x11rb::protocol::xinput::{self, ConnectionExt as _, EventMask as Raw, XIEventMask};
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, InputFocus,
    PropMode, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;

/// A message of a small plugin needs room too.
const LEAST: (u16, u16) = (640, 480);
const MOST: u16 = 4096;

pub struct Screen {
    x: RustConnection,
    root: Window,
    pub window: Window,
    size: Cell<(u16, u16)>,
    /// A button, the wheel or a key since `pressed`.
    pressed: Cell<bool>,
}

type Done<T = ()> = Result<T, Box<dyn Error>>;

impl Screen {
    pub fn open() -> Done<Screen> {
        let (x, number) = x11rb::connect(None)?;
        let root = x.setup().roots[number].root;
        let window = x.generate_id()?;
        Ok(Screen {
            x,
            root,
            window,
            size: Cell::default(),
            pressed: Cell::default(),
        })
    }

    pub fn make(&self, name: &str, width: i32, height: i32) -> Done {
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
        self.fit(width, height);
        x11rb::wrapper::ConnectionExt::sync(&self.x)?;
        Ok(())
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
        if let Err(e) = self.set_mode(width.max(LEAST.0), height.max(LEAST.1)) {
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

    /// A dialog of the plugin gets the keys, and gives them back when it closes.
    pub fn events(&self) -> Done {
        while let Some(event) = self.x.poll_for_event()? {
            match event {
                Event::XinputRawButtonPress(_) | Event::XinputRawKeyPress(_) => {
                    self.pressed.set(true);
                }
                Event::MapNotify(e) if e.window != self.window && !e.override_redirect => {
                    self.focus_on(e.window);
                }
                Event::UnmapNotify(e) if e.window != self.window && e.event == self.root => {
                    let focus = self.x.get_input_focus()?.reply()?.focus;
                    // 0: none, 1: the root. a menu had no focus
                    if focus <= 1 || focus == self.root || focus == e.window {
                        self.focus();
                    }
                }
                _ => {}
            }
        }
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
}

fn limits(width: i32, height: i32) -> (u16, u16) {
    let fit = |n: i32| n.clamp(1, i32::from(MOST)) as u16;
    (fit(width), fit(height))
}
