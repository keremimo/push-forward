//! Knobs, arcs, envelopes and the header that shows while you touch a knob. Push Manager uses none
//! of them today: hacks do.
#![allow(clippy::too_many_arguments)]

use crate::canvas::{Canvas, Rgba};
use crate::gomath::{atan2, cos, hypot, sin};
use crate::text::{cut, draw_at, draw_scaled_at, width, width_scaled};
use crate::widgets::{Theme, draw_meter_v, wide};
use std::f64::consts::PI;
use std::fmt::Write;

/// Mixes by how much of the pixel is covered.
fn blend(c: &mut Canvas, x: i64, y: i64, col: Rgba, alpha: f64) {
    if alpha <= 0.0 {
        return;
    }
    let alpha = alpha.min(1.0);
    let mix = |s: u8, d: u8| (f64::from(s) * alpha + f64::from(d) * (1.0 - alpha)) as u8;
    c.change(x, y, |d| Rgba {
        r: mix(col.r, d.r),
        g: mix(col.g, d.g),
        b: mix(col.b, d.b),
        a: 255,
    });
}

/// Part of a ring, `sweep` radians clockwise from `start` (0 is 12 o'clock). The end is soft, 1 px.
fn arc(c: &mut Canvas, [cx, cy, r]: [i64; 3], start: f64, sweep: f64, width: f64, col: Rgba) {
    if sweep <= 0.0 || r <= 0 {
        return;
    }
    let bound = r + width.ceil() as i64 + 1;
    let cols = c.columns(cx - bound, cx + bound + 1);
    for y in c.rows(cy - bound, cy + bound + 1) {
        for x in cols.clone() {
            let (x, y) = (x as i64, y as i64);
            let (dx, dy) = ((x - cx) as f64, (y - cy) as f64);
            let dist = hypot(dx, dy);
            let mut cover = width / 2.0 + 0.5 - (dist - r as f64).abs();
            if cover <= 0.0 {
                continue;
            }
            let mut angle = (atan2(dx, -dy) - start) % (2.0 * PI);
            if angle < 0.0 {
                angle += 2.0 * PI;
            }
            if angle > sweep {
                let over = (angle - sweep) / (1.0 / dist.max(1.0));
                if over >= 1.0 {
                    continue;
                }
                cover *= 1.0 - over;
            }
            blend(c, x, y, col, cover);
        }
    }
}

/// From 12 o'clock, `frac` of a turn.
fn turn(c: &mut Canvas, at: [i64; 3], frac: f64, width: f64, col: Rgba) {
    // not min(): no number stays no number, and that is a full ring
    let frac = if frac > 1.0 { 1.0 } else { frac };
    arc(c, at, 0.0, frac * 2.0 * PI, width, col);
}

fn line(c: &mut Canvas, [x1, y1]: [i64; 2], [x2, y2]: [i64; 2], width: f64, col: Rgba) {
    let (fx, fy) = (x1 as f64, y1 as f64);
    let (ex, ey) = (x2 as f64 - fx, y2 as f64 - fy);
    let len = ex * ex + ey * ey;
    let pad = width.ceil() as i64 + 1;
    let cols = c.columns(x1.min(x2) - pad, x1.max(x2) + pad + 1);
    for y in c.rows(y1.min(y2) - pad, y1.max(y2) + pad + 1) {
        for x in cols.clone() {
            let (px, py) = (x as f64, y as f64);
            let t = if len > 0.0 {
                (((px - fx) * ex + (py - fy) * ey) / len).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dist = hypot(px - (fx + t * ex), py - (fy + t * ey));
            blend(c, x as i64, y as i64, col, width / 2.0 + 0.5 - dist);
        }
    }
}

/// 1 px wide, from 12 o'clock clockwise. `frac`: 0 to 1, a full turn.
pub fn draw_arc(c: &mut Canvas, cx: i32, cy: i32, r: i32, frac: f64, col: Rgba) {
    turn(c, wide([cx, cy, r]), frac, 1.0, col);
}

/// Squares, row 0 at the bottom as on Push. Asks `color_at(col, row)` once for each.
pub fn draw_pad_grid(
    c: &mut Canvas,
    x: i32,
    y: i32,
    cell: i32,
    cols: i32,
    rows: i32,
    mut color_at: impl FnMut(i32, i32) -> Rgba,
) {
    let [x, y, cell] = wide([x, y, cell]);
    for row in 0..rows {
        let top = y + i64::from(rows - 1 - row) * cell;
        for col in 0..cols {
            c.rect(
                x + i64::from(col) * cell,
                top,
                cell - 2,
                cell - 2,
                color_at(col, row),
            );
        }
    }
}

/// A value between `min` and `max`, for the four functions below.
#[derive(Clone, Copy, Default, Debug)]
pub struct Knob<'a> {
    pub label: &'a str,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// Not set: `Theme::select`.
    pub color: Rgba,
    /// Size of the number. Below 1: 1.
    pub value_scale: i32,
    /// `draw_knob_arc` only: fills from the middle.
    pub bipolar: bool,
}

impl Knob<'_> {
    fn frac(&self) -> f64 {
        if self.max <= self.min {
            return 0.0;
        }
        ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }

    fn fill(&self, t: &Theme) -> Rgba {
        self.color.or(t.select)
    }

    fn scale(&self) -> i32 {
        self.value_scale.max(1)
    }

    /// The number, its middle at `cx`.
    fn number(&self, c: &mut Canvas, t: &Theme, cx: Middle, base: i64) {
        let n = Number::of(self.value);
        let scale = self.scale();
        draw_scaled_at(
            c,
            cx.start(width_scaled(n.text(), scale)),
            base,
            scale,
            n.text(),
            t.white,
        );
    }

    fn name(&self, c: &mut Canvas, t: &Theme, cx: Middle, base: i64) {
        draw_at(
            c,
            cx.start(width(self.label)),
            base,
            (self.label, ""),
            t.gray,
        );
    }
}

/// Go rounds the two in different ways.
#[derive(Clone, Copy)]
enum Middle {
    /// Around this x.
    Of(i64),
    /// Of x and width.
    In(i64, i64),
}

impl Middle {
    fn start(self, w: i32) -> i64 {
        let w = i64::from(w);
        match self {
            Self::Of(x) => x - w / 2,
            Self::In(x, room) => x + (room - w) / 2,
        }
    }
}

/// "%.0f" of Go. Needs no memory.
struct Number {
    buf: [u8; 320], // the longest one has 310
    len: usize,
}

impl Number {
    fn of(v: f64) -> Self {
        let mut n = Self {
            buf: [0; 320],
            len: 0,
        };
        let _ = if v.is_infinite() {
            n.write_str(if v > 0.0 { "+Inf" } else { "-Inf" })
        } else {
            write!(n, "{v:.0}")
        };
        n
    }

    fn text(&self) -> &str {
        str::from_utf8(&self.buf[..self.len]).unwrap_or_default()
    }
}

impl Write for Number {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let to = self
            .buf
            .get_mut(self.len..self.len + s.len())
            .ok_or(std::fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

/// Width of rings and pointers.
const STROKE: f64 = 2.0;

/// A ring that fills, the number inside, the label below.
pub fn draw_knob(c: &mut Canvas, t: &Theme, cx: i32, cy: i32, r: i32, k: &Knob) {
    let at = wide([cx, cy, r]);
    turn(c, at, 1.0, STROKE, t.dark_gray);
    turn(c, at, k.frac(), STROKE, k.fill(t));
    knob_text(c, t, at, k);
}

fn knob_text(c: &mut Canvas, t: &Theme, [cx, cy, r]: [i64; 3], k: &Knob) {
    k.number(c, t, Middle::Of(cx), cy + 4 * i64::from(k.scale()));
    k.name(c, t, Middle::Of(cx), cy + r + 12);
}

/// A ring with a pointer. Number and label below.
pub fn draw_knob_full(c: &mut Canvas, t: &Theme, cx: i32, cy: i32, r: i32, k: &Knob) {
    let at @ [cx, cy, r] = wide([cx, cy, r]);
    turn(c, at, 1.0, STROKE, t.dark_gray);
    let angle = k.frac() * 2.0 * PI;
    let point = |far: f64| {
        let far = r as f64 * far;
        [
            cx + (far * sin(angle)).round() as i64,
            cy - (far * cos(angle)).round() as i64,
        ]
    };
    // no number: Go's pointer is far outside
    if !angle.is_nan() {
        line(c, point(0.25), point(0.9), STROKE, k.fill(t));
    }
    let base = cy + r + 12 * i64::from(k.scale());
    k.number(c, t, Middle::Of(cx), base);
    k.name(c, t, Middle::Of(cx), base + 12);
}

/// 7 o'clock, and from there to 5 o'clock.
const ARC_START: f64 = 3.6651914291880923; // 7/6 pi
const ARC_SWEEP: f64 = 5.235987755982989; // 5/3 pi

/// A ring from 7 to 5 o'clock, open at the bottom.
pub fn draw_knob_arc(c: &mut Canvas, t: &Theme, cx: i32, cy: i32, r: i32, k: &Knob) {
    let at = wide([cx, cy, r]);
    arc(c, at, ARC_START, ARC_SWEEP, STROKE, t.dark_gray);
    let f = k.frac();
    let (start, sweep) = if !k.bipolar {
        (ARC_START, f * ARC_SWEEP)
    } else if f > 0.5 {
        (2.0 * PI, (f - 0.5) * ARC_SWEEP) // from 12 o'clock
    } else if f < 0.5 {
        (ARC_START + f * ARC_SWEEP, (0.5 - f) * ARC_SWEEP)
    } else {
        (0.0, 0.0)
    };
    arc(c, at, start, sweep, STROKE, k.fill(t));
    knob_text(c, t, at, k);
}

/// Fills from the bottom, with a line at the value.
pub fn draw_fader(c: &mut Canvas, t: &Theme, x: i32, y: i32, w: i32, h: i32, k: &Knob) {
    let frac = k.frac();
    draw_meter_v(c, x, y, w, h, frac, k.fill(t), t.dark_gray);
    let [x, y, w, h] = wide([x, y, w, h]);
    if !frac.is_nan() {
        // Go: no number is far outside
        c.rect(
            x - 2,
            y + h - (h as f64 * frac) as i64 - 1,
            w + 4,
            2,
            t.white,
        );
    }
    k.number(c, t, Middle::In(x, w), y - 4 * i64::from(k.scale()));
    k.name(c, t, Middle::In(x, w), y + h + 12);
}

/// Lines through `points`, each 0 (bottom) to 1.
pub fn draw_envelope(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, points: &[f64], col: Rgba) {
    let [x, y, w, h] = wide([x, y, w, h]);
    let steps = points.len().saturating_sub(1) as i64;
    let at = |i: i64, v: f64| {
        [
            x + i * w / steps,
            y + h - (v.clamp(0.0, 1.0) * h as f64) as i64,
        ]
    };
    for (i, p) in (0..).zip(points.windows(2)) {
        line(c, at(i, p[0]), at(i + 1, p[1]), 1.0, col);
    }
}

// ---- the header while you touch a knob

/// Brightness of all pixels: 0 is black, 1 no change.
pub fn dim_image(c: &mut Canvas, keep: f64) {
    if keep >= 1.0 {
        return;
    }
    let keep = keep.max(0.0);
    let mut dim = [0; 256];
    for (v, d) in (0u8..=255).zip(&mut dim) {
        *d = (f64::from(v) * keep) as u8;
    }
    let dim = |v: u8| dim[usize::from(v)];
    for p in c.pixels_mut() {
        *p = Rgba {
            r: dim(p.r),
            g: dim(p.g),
            b: dim(p.b),
            a: p.a,
        };
    }
}

/// A small box, 15 px high. Gives its width.
pub fn draw_on_off_box(c: &mut Canvas, t: &Theme, x: i32, y: i32, label: &str, on: bool) -> i32 {
    on_off_box(c, t, wide([x, y]), label, on);
    width(label).saturating_add(8)
}

fn on_off_box(c: &mut Canvas, t: &Theme, [x, y]: [i64; 2], label: &str, on: bool) {
    const H: i64 = 15;
    let w = i64::from(width(label)) + 8;
    rounded(c, [x, y, w, H], 2, t.white);
    if !on {
        rounded(c, [x + 1, y + 1, w - 2, H - 2], 1, t.black);
    }
    draw_at(
        c,
        x + 4,
        y + H - 3,
        (label, ""),
        if on { t.black } else { t.white },
    );
}

/// Radius 1 or 2. Corners stay as they are.
fn rounded(c: &mut Canvas, [x, y, w, h]: [i64; 4], radius: i64, col: Rgba) {
    for row in 0..h {
        let cut = (radius - row.min(h - 1 - row)).max(0);
        c.rect(x + cut, y + row, w - 2 * cut, 1, col);
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct HeaderCol<'a> {
    /// 0 to 7
    pub col: i32,
    /// What the button above does.
    pub label: &'a str,
    /// Shows an On/Off box after `label`.
    pub toggle: bool,
    pub on: bool,
    /// Of the knob. Empty: `value` is not shown.
    pub name: &'a str,
    pub value: &'a str,
    /// Not set: `Theme::white`.
    pub value_color: Rgba,
}

/// Dims the picture, then draws the columns over it. Call it last.
pub fn draw_touch_header(c: &mut Canvas, t: &Theme, cols: &[HeaderCol]) {
    dim_image(c, 0.4);
    let col_w = c.width() as i64 / 8;
    let most = usize::try_from((col_w - 12) / 7).unwrap_or(0);
    for h in cols {
        let x = i64::from(h.col) * col_w + 8;
        let label = cut(h.label, most);
        draw_at(c, x, 14, label, t.crumb_col);
        if h.toggle {
            let after = i64::from(width(label.0)) + i64::from(width(label.1));
            on_off_box(
                c,
                t,
                [x + after + 6, 3],
                if h.on { "On" } else { "Off" },
                h.on,
            );
        }
        if h.name.is_empty() {
            continue;
        }
        draw_at(c, x, 36, cut(h.name, most), t.crumb_col);
        draw_at(c, x, 52, cut(h.value, most), h.value_color.or(t.white));
    }
}
