//! Draws Push's screen: rectangles, text, lists, knobs, and the frame for the hook. Same pixels as
//! the Go code of before, bit by bit: tests/recorded.rs replays what Go drew.
//!
//! Nothing here allocates while it draws, and no argument makes it panic: outside is not drawn.
//! A frame is 320 KB: too much for the stack, take [`new_frame`].
//!
//! [`strip`] draws nothing: it is the file with the picture of a plugin's window, for the program that
//! writes it and for those that read it.
#![forbid(unsafe_code)]

mod canvas;
mod codec;
pub mod gomath;
mod knobs;
pub mod palette;
#[cfg(unix)]
pub mod strip;
pub mod text;
pub mod widgets;

pub use canvas::{Canvas, Rgba};
pub use codec::{FRAME_H, FRAME_W, Frame, decode, encode, encode_fit, new_frame, to_wire};

/// Push's screen in 8 columns, one for each knob, and bars above and below.
pub mod layout {
    pub const COLS: i32 = 8;

    /// Part of the screen.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Area {
        pub x: i32,
        pub y: i32,
        pub w: i32,
        pub h: i32,
    }

    pub fn col_width(w: i32) -> i32 {
        w / COLS
    }

    /// x and width of `span` columns from column `start`.
    pub fn col_span(w: i32, start: i32, span: i32) -> (i32, i32) {
        let col = col_width(w);
        (start.saturating_mul(col), span.saturating_mul(col))
    }

    /// What two bars leave free. Bars higher than the screen: the part that both cover, as in Go.
    pub fn content(w: i32, h: i32, top: i32, bottom: i32) -> Area {
        let end = h.saturating_sub(bottom);
        Area {
            x: w.min(0),
            y: top.min(end),
            w: w.saturating_abs(),
            h: top.saturating_sub(end).saturating_abs(),
        }
    }
}
