//! The file for Push Manager: which web page is in the window, and where.
//!
//!     1 PORT KEY NUMBER STATE X Y WIDTH HEIGHT SCALE
//!     PATH
//!
//! STATE: open, covered (another window of the plugin is over it), cannot (it wants what we do not have).
//! X, Y, WIDTH, HEIGHT: in points of the screen. SCALE: so many of them are one of the page.

use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Open,
    Covered,
    Cannot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub port: u16,
    pub key: String,
    /// Another one: the page must be opened again.
    pub number: u32,
    pub state: State,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub path: String,
}

impl Place {
    pub fn text(&self) -> String {
        let state = match self.state {
            State::Open => "open",
            State::Covered => "covered",
            State::Cannot => "cannot",
        };
        let mut text = String::new();
        let _ = write!(
            text,
            "1 {} {} {} {state} {} {} {} {} {:.3}\n{}\n",
            self.port,
            self.key,
            self.number,
            self.x,
            self.y,
            self.width,
            self.height,
            self.scale,
            self.path
        );
        text
    }
}
