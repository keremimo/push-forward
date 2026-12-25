//! Text on the picture. Two fonts, each letter 7x13, each pixel on or off. Only ' ' to '~': any
//! other character is '?' (Tamzen) or a box (basicfont).
//!
//! fonts.bin holds both, and is the source itself: nothing makes it. Tamzen ' ' to '~', then basicfont ' '
//! to '~', then the box for all other characters. 13 bytes a letter, one a row, top first. Bit 6 is the
//! left pixel. Base line under row 10.
//!
//! Tamzen: copyright 2011 Suraj N. Kurapati <https://github.com/sunaku/tamzen-font>, made from
//! Tamsyn, copyright 2010 Scott Fial <http://www.fial.com/~scott/tamsyn-font/>. Both have the same
//! licence: "Tamzen font is free. You are hereby granted permission to use, copy, modify, and
//! distribute it as you see fit. Tamzen font is provided "as is" without any express or implied
//! warranty. The author makes no representations about the suitability of this font for a particular
//! purpose. In no event will the author be held liable for damages arising from the use of this font."
//!
//! basicfont: Face7x13 of golang.org/x/image, from the public domain X11 misc-fixed fonts. The Go
//! package is under Go's licence, see gomath.rs.

use crate::canvas::{Canvas, Ink, Rgba};
use std::borrow::Cow;

const W: i64 = 7;
const H: usize = 13;
/// Rows above the base line.
const ASCENT: i64 = 11;

type Letter = [u8; H];
const LETTERS: usize = 95;
static FONTS: &[u8; (LETTERS * 2 + 1) * H] = include_bytes!("fonts.bin");

fn tamzen(c: char) -> &'static Letter {
    let c = if matches!(c, ' '..='~') {
        c.to_ascii_uppercase()
    } else {
        '?'
    };
    &FONTS.as_chunks().0[c as usize - 32]
}

fn basic(c: char) -> &'static Letter {
    let n = if matches!(c, ' '..='~') {
        c as usize - 32
    } else {
        LETTERS
    };
    &FONTS.as_chunks().0[LETTERS + n]
}

/// Tamzen, always capitals. `base` is the line that the letters stand on.
pub fn draw(c: &mut Canvas, x: i32, base: i32, s: &str, col: Rgba) {
    draw_at(c, x.into(), base.into(), (s, ""), col);
}

/// Each pixel as `scale` x `scale` pixels. 1 and less: as `draw`.
pub fn draw_scaled(c: &mut Canvas, x: i32, base: i32, scale: i32, s: &str, col: Rgba) {
    draw_scaled_at(c, x.into(), base.into(), scale, s, col);
}

/// Go's basicfont, for the start picture and messages. `top` is the first of 13 rows.
pub fn draw_basic(c: &mut Canvas, x: i32, top: i32, scale: i32, s: &str, col: Rgba) {
    let letters = s.chars().map(basic);
    if scale <= 1 {
        put(c, x.into(), top.into(), letters, col);
    } else {
        put_blocks(c, x.into(), top.into(), scale.into(), letters, col);
    }
}

/// `s` can be in two parts, from `cut`.
pub(crate) fn draw_at(c: &mut Canvas, x: i64, base: i64, s: (&str, &str), col: Rgba) {
    // Go's fixed.P has 26 bits: very far away comes in again from the other side
    let wrap = |v: i64| i64::from(((v as i32) << 6) >> 6);
    put(
        c,
        wrap(x),
        wrap(base) - ASCENT,
        s.0.chars().chain(s.1.chars()).map(tamzen),
        col,
    );
}

pub(crate) fn draw_scaled_at(c: &mut Canvas, x: i64, base: i64, scale: i32, s: &str, col: Rgba) {
    if scale <= 1 {
        draw_at(c, x, base, (s, ""), col);
    } else {
        let scale = i64::from(scale);
        put_blocks(
            c,
            x,
            base - ASCENT * scale,
            scale,
            s.chars().map(tamzen),
            col,
        );
    }
}

/// Mixes with what is below.
fn put(
    c: &mut Canvas,
    x: i64,
    top: i64,
    letters: impl Iterator<Item = &'static Letter>,
    col: Rgba,
) {
    let ink = Ink::new(col);
    let (w, rows) = (c.width(), c.rows(top, top + H as i64));
    if rows.is_empty() {
        return;
    }
    for (n, letter) in letters.enumerate() {
        let x = x + n as i64 * W;
        let cols = c.columns(x, x + W);
        if x >= w as i64 {
            return;
        }
        if cols.is_empty() {
            continue;
        }
        let cut = (cols.start as i64 - x) as u32; // columns left of the picture
        for row in rows.clone() {
            let mut bits = letter[(row as i64 - top) as usize] << 1 << cut; // left pixel is bit 7
            if bits == 0 {
                continue;
            }
            for p in &mut c.pixels_mut()[row * w..][cols.clone()] {
                if bits & 0x80 != 0 {
                    *p = ink.over(*p);
                }
                bits <<= 1;
            }
        }
    }
}

/// Mixes with nothing and replaces what is below, as Go does.
fn put_blocks(
    c: &mut Canvas,
    x: i64,
    top: i64,
    scale: i64,
    letters: impl Iterator<Item = &'static Letter>,
    col: Rgba,
) {
    let col = Ink::new(col).over(Rgba::default());
    if col.a == 0 {
        return;
    }
    for (n, letter) in letters.enumerate() {
        let x = x + n as i64 * W * scale;
        if x >= c.width() as i64 {
            return;
        }
        for (row, bits) in letter.iter().enumerate() {
            for i in (0..W).filter(|i| bits & 0x40 >> i != 0) {
                c.block(x + i * scale, top + row as i64 * scale, scale, scale, col);
            }
        }
    }
}

/// Counts bytes, as Go: text that is not ASCII is less wide on the screen.
pub fn width(s: &str) -> i32 {
    i32::try_from(s.len())
        .unwrap_or(i32::MAX)
        .saturating_mul(W as i32)
}

pub fn width_scaled(s: &str, scale: i32) -> i32 {
    width(s).saturating_mul(scale.max(1))
}

const MARK: &str = "...";

/// At most `max` characters. A cut ends in "...".
pub fn truncate(s: &str, max: usize) -> Cow<'_, str> {
    match cut(s, max) {
        (s, "") => s.into(),
        (s, mark) => [s, mark].concat().into(),
    }
}

/// `truncate` in two parts: needs no memory.
pub(crate) fn cut(s: &str, max: usize) -> (&str, &'static str) {
    if s.len() <= max || s.chars().nth(max).is_none() {
        return (s, "");
    }
    let mark = &MARK[..max.min(MARK.len())];
    let end = s
        .char_indices()
        .nth(max - mark.len())
        .map_or(s.len(), |(i, _)| i);
    (&s[..end], mark)
}
