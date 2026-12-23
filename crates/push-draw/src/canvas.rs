//! The picture, and how colours mix in Go's image packages.

use std::ops::Range;

/// Not multiplied with alpha. Default = "not set", as in Go.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    /// `self`, or `other` if not set.
    pub(crate) fn or(self, other: Self) -> Self {
        if self == Self::default() { other } else { self }
    }

    /// NRGBA.RGBA of Go: 16 bits, multiplied with alpha.
    pub(crate) fn wide(self) -> [u32; 4] {
        let a = u32::from(self.a);
        let part = |c: u8| u32::from(c) * 257 * a / 255;
        [part(self.r), part(self.g), part(self.b), a * 257]
    }

    /// NRGBA.SetRGBA64 of Go: the way back. Loses bits when alpha is not 255. Go does too.
    fn narrow([r, g, b, a]: [u32; 4]) -> Self {
        let part = |c: u32| {
            if a == 0 || a == 0xffff {
                c
            } else {
                c * 0xffff / a
            }
        };
        let [r, g, b, a] = [part(r), part(g), part(b), a].map(|c| (c >> 8) as u8);
        Self { r, g, b, a }
    }
}

/// A colour to draw letters with. Ready to mix: only one step for each pixel.
#[derive(Clone, Copy)]
pub(crate) struct Ink {
    col: Rgba,
    wide: [u32; 4],
}

impl Ink {
    pub(crate) fn new(col: Rgba) -> Self {
        Self {
            col,
            wide: col.wide(),
        }
    }

    /// draw.Over of Go, where the letter is fully on.
    pub(crate) fn over(&self, below: Rgba) -> Rgba {
        if self.col.a == 255 {
            return self.col;
        }
        let (d, s, rest) = (below.wide(), self.wide, 0xffff - self.wide[3]);
        // fits: s is never above its alpha
        Rgba::narrow([0, 1, 2, 3].map(|i| (d[i] * rest + s[i] * 0xffff) / 0xffff))
    }
}

/// A picture. Alpha stays, as in Go's image.NRGBA.
#[derive(Clone, Debug)]
pub struct Canvas {
    w: usize,
    h: usize,
    px: Vec<Rgba>, // always w*h
}

impl Canvas {
    /// Pixels in one canvas, at most: 128 MB. Push Manager takes uploads of 32 MB and counts no
    /// pixels; this is one for each byte of the largest one.
    pub const MAX_PIXELS: usize = 32 << 20;

    /// All pixels not set. More than [`Self::MAX_PIXELS`], also in one direction alone: an empty
    /// canvas, 0 x 0. A caller with a size from a file asks first.
    pub fn new(w: usize, h: usize) -> Self {
        let fits = w.max(h) <= Self::MAX_PIXELS && w.saturating_mul(h) <= Self::MAX_PIXELS;
        let (w, h) = if fits { (w, h) } else { (0, 0) };
        Self {
            w,
            h,
            px: vec![Rgba::default(); w * h],
        }
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    /// Row by row, from the top.
    pub fn pixels(&self) -> &[Rgba] {
        &self.px
    }

    pub fn pixels_mut(&mut self) -> &mut [Rgba] {
        &mut self.px
    }

    fn at(&self, x: i64, y: i64) -> Option<usize> {
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        (x < self.w && y < self.h).then(|| y * self.w + x)
    }

    /// Outside: not set.
    pub fn get(&self, x: i32, y: i32) -> Rgba {
        self.at(x.into(), y.into())
            .map_or(Rgba::default(), |i| self.px[i])
    }

    /// Replaces the pixel, no mixing.
    pub fn set(&mut self, x: i32, y: i32, c: Rgba) {
        self.change(x.into(), y.into(), |_| c);
    }

    pub(crate) fn change(&mut self, x: i64, y: i64, f: impl FnOnce(Rgba) -> Rgba) {
        if let Some(i) = self.at(x, y) {
            self.px[i] = f(self.px[i]);
        }
    }

    /// The part of from..to that is in the picture.
    pub(crate) fn columns(&self, from: i64, to: i64) -> Range<usize> {
        inside(from, to, self.w)
    }

    pub(crate) fn rows(&self, from: i64, to: i64) -> Range<usize> {
        inside(from, to, self.h)
    }

    /// FillRect of Go. Replaces, also with a see-through colour.
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
        self.rect(x.into(), y.into(), w.into(), h.into(), c);
    }

    /// For sums of i32: they fit here, so no edge case.
    pub(crate) fn rect(&mut self, x: i64, y: i64, w: i64, h: i64, c: Rgba) {
        // a colour in Go has an end: 10^9 px from the start
        let (w, h) = (w.min(1_000_000_000), h.min(1_000_000_000));
        // Go turns the colour into 16 bits and back
        self.block(x, y, w, h, Rgba::narrow(c.wide()));
    }

    /// `rect` with the colour as it is.
    pub(crate) fn block(&mut self, x: i64, y: i64, w: i64, h: i64, c: Rgba) {
        let (cols, rows) = (
            self.columns(x, x.saturating_add(w)),
            self.rows(y, y.saturating_add(h)),
        );
        if cols.is_empty() {
            return;
        }
        for row in rows {
            self.px[row * self.w..][cols.clone()].fill(c);
        }
    }

    /// DrawIcon of Go. The pixels below count as fully on.
    pub fn icon(&mut self, icon: &Canvas, x: i32, y: i32) {
        self.icon_at(icon, x.into(), y.into());
    }

    pub(crate) fn icon_at(&mut self, icon: &Canvas, x: i64, y: i64) {
        let cols = self.columns(x, x.saturating_add(icon.w as i64));
        let rows = self.rows(y, y.saturating_add(icon.h as i64));
        if cols.is_empty() {
            return;
        }
        for row in rows {
            let from = (row as i64 - y) as usize * icon.w + (cols.start as i64 - x) as usize;
            let to = &mut self.px[row * self.w..][cols.clone()];
            for (d, s) in to.iter_mut().zip(&icon.px[from..]) {
                if s.a == 0 {
                    continue;
                }
                let a = u32::from(s.a);
                let mix =
                    |s: u8, d: u8| ((u32::from(s) * a + u32::from(d) * (255 - a)) / 255) as u8;
                *d = Rgba {
                    r: mix(s.r, d.r),
                    g: mix(s.g, d.g),
                    b: mix(s.b, d.b),
                    a: 255,
                };
            }
        }
    }
}

fn inside(from: i64, to: i64, len: usize) -> Range<usize> {
    let clip = |v: i64| usize::try_from(v.max(0)).unwrap_or(usize::MAX).min(len);
    let (from, to) = (clip(from), clip(to));
    from..to.max(from)
}
