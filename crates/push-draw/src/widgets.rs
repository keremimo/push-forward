//! Lists, rows of label and value, buttons, bars: as in the Go code of before. Knobs, arcs and the touch
//! header are in knobs.rs, but also found here.
//!
//! Colours: each one is an argument. Not set (the default) means "take the usual one", where the
//! function says so.
// Same order of arguments as in Go
#![allow(clippy::too_many_arguments)]

pub use crate::knobs::*;

use crate::canvas::{Canvas, Rgba};
use crate::palette::rgb;
use crate::text::{cut, draw_at, width};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub black: Rgba,
    pub white: Rgba,
    pub gray: Rgba,
    pub dark_gray: Rgba,
    pub select: Rgba,
    pub dir_color: Rgba,
    pub accent: Rgba,
    pub on_color: Rgba,
    pub off_color: Rgba,
    pub crumb_bg: Rgba,
    pub crumb_col: Rgba,
    pub status_bg: Rgba,
    pub status_col: Rgba,
}

impl Theme {
    /// Push Manager's look. All from Push's palette.
    pub const DEFAULT: Self = Self {
        black: rgb(0),
        white: rgb(120),
        gray: rgb(62),
        dark_gray: rgb(124),
        select: rgb(33),
        dir_color: rgb(51),
        accent: rgb(27),
        on_color: rgb(13),
        off_color: rgb(1),
        crumb_bg: rgb(124),
        crumb_col: rgb(122),
        status_bg: rgb(91),
        status_col: rgb(44),
    };
}

impl Default for Theme {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// i32 to i64: sums and products of them always fit.
pub(crate) fn wide<const N: usize>(v: [i32; N]) -> [i64; N] {
    v.map(i64::from)
}

// ---- lists

/// One row of a list, or one column.
#[derive(Clone, Copy, Default, Debug)]
pub struct ListRow<'a> {
    pub icon: Option<&'a Canvas>,
    pub text: &'a str,
    pub bg: Rgba,
    pub text_col: Rgba,
}

/// Also for `render_list_h`: there the rows are columns.
#[derive(Clone, Copy, Default, Debug)]
pub struct ListView<'a> {
    pub rows: &'a [ListRow<'a>],
    pub cursor: i32,
    pub scroll: i32,
    pub breadcrumb: &'a str,
    /// Not empty: shown instead of `breadcrumb`.
    pub status: &'a str,
    /// Shown if there are no rows.
    pub empty_text: &'a str,
}

/// Gives the y where the list starts.
pub fn draw_breadcrumb_bar(
    c: &mut Canvas,
    t: &Theme,
    y: i32,
    w: i32,
    breadcrumb: &str,
    status: &str,
) -> i32 {
    const HIGH: i32 = 13;
    let (bg, col, s) = if status.is_empty() {
        (t.crumb_bg, t.crumb_col, breadcrumb)
    } else {
        (t.status_bg, t.status_col, status)
    };
    c.fill(0, y, w, HIGH, bg);
    draw_at(c, 4, i64::from(y) + 11, cut(s, 120), col);
    y.saturating_add(HIGH)
}

/// Rows on the screen, with their number: from `scroll`, at most `fit`.
fn shown<'a>(
    rows: &'a [ListRow<'a>],
    scroll: i64,
    fit: i64,
) -> impl Iterator<Item = (i64, i64, &'a ListRow<'a>)> {
    // a scroll below 0 leaves room before the first one
    let from = (-scroll).max(0);
    (from..fit).map_while(move |i| {
        let n = scroll + i;
        Some((i, n, rows.get(usize::try_from(n).ok()?)?))
    })
}

/// Gives how many rows fit, not how many there are.
pub fn draw_list_rows(
    c: &mut Canvas,
    t: &Theme,
    list_y: i32,
    w: i32,
    row_h: i32,
    max_y: i32,
    rows: &[ListRow],
    cursor: i32,
    scroll: i32,
) -> i32 {
    let [list_y, w, row_h, max_y] = wide([list_y, w, row_h, max_y]);
    if row_h == 0 {
        return 0; // Go panics
    }
    let fit = (max_y - list_y) / row_h;
    for (i, n, r) in shown(rows, scroll.into(), fit) {
        let y = list_y + i * row_h;
        let (bg, col) = if n == i64::from(cursor) {
            (t.select, t.white)
        } else {
            (r.bg, r.text_col)
        };
        c.rect(0, y, w - 6, row_h, bg);
        let mut x = 8;
        if let Some(icon) = r.icon {
            c.icon_at(icon, 2, y + (row_h - icon.height() as i64) / 2);
            x = 2 + icon.width() as i64 + 3;
        }
        draw_at(c, x, y + row_h - 3, (r.text, ""), col);
    }
    fit as i32
}

/// At the right edge. Nothing if all rows fit.
pub fn draw_scrollbar(
    c: &mut Canvas,
    t: &Theme,
    list_y: i32,
    list_bot: i32,
    w: i32,
    total: i32,
    vis_rows: i32,
    scroll: i32,
) {
    let [list_y, list_bot, w] = wide([list_y, list_bot, w]);
    let avail = list_bot - list_y;
    if let Some((from, len)) = thumb(avail, total, vis_rows, scroll) {
        c.rect(w - 4, list_y, 4, avail, t.dark_gray);
        c.rect(w - 4, list_y + from, 4, len, t.gray);
    }
}

/// Start and length of the thumb.
fn thumb(avail: i64, total: i32, fit: i32, scroll: i32) -> Option<(i64, i64)> {
    if total <= fit || total == 0 {
        return None;
    }
    let [total, fit, scroll] = wide([total, fit, scroll]);
    let part = |n: i64| avail.saturating_mul(n) / total;
    Some((part(scroll), part(fit).max(4)))
}

/// As `draw_list_rows`, from left to right.
pub fn draw_list_cols(
    c: &mut Canvas,
    t: &Theme,
    list_y: i32,
    h: i32,
    col_w: i32,
    max_x: i32,
    cols: &[ListRow],
    cursor: i32,
    scroll: i32,
) -> i32 {
    let [list_y, h, col_w, max_x] = wide([list_y, h, col_w, max_x]);
    if col_w == 0 {
        return 0; // Go panics
    }
    let fit = max_x / col_w;
    for (i, n, r) in shown(cols, scroll.into(), fit) {
        let x = i * col_w;
        let (bg, col) = if n == i64::from(cursor) {
            (t.select, t.white)
        } else {
            (r.bg, r.text_col)
        };
        c.rect(x, list_y, col_w - 2, h - 6, bg);
        let mut text_x = x + 4;
        if let Some(icon) = r.icon {
            c.icon_at(icon, x + 2, list_y + (h - 6 - icon.height() as i64) / 2);
            text_x = x + 2 + icon.width() as i64 + 3;
        }
        draw_at(c, text_x, list_y + h - 9, (r.text, ""), col);
    }
    fit as i32
}

/// At the bottom edge.
pub fn draw_scrollbar_h(
    c: &mut Canvas,
    t: &Theme,
    list_x: i32,
    list_right: i32,
    bottom_y: i32,
    total: i32,
    vis_cols: i32,
    scroll: i32,
) {
    let [list_x, list_right, bottom_y] = wide([list_x, list_right, bottom_y]);
    let avail = list_right - list_x;
    if let Some((from, len)) = thumb(avail, total, vis_cols, scroll) {
        c.rect(list_x, bottom_y - 4, avail, 4, t.dark_gray);
        c.rect(list_x + from, bottom_y - 4, len, 4, t.gray);
    }
}

/// Bar and list. `y`: where the bar starts.
pub fn render_list(
    c: &mut Canvas,
    t: &Theme,
    v: &ListView,
    y: i32,
    w: i32,
    row_h: i32,
    max_y: i32,
) {
    if let Some(list_y) = render_top(c, t, v, y, w) {
        let fit = draw_list_rows(c, t, list_y, w, row_h, max_y, v.rows, v.cursor, v.scroll);
        draw_scrollbar(c, t, list_y, max_y, w, v.rows.len() as i32, fit, v.scroll);
    }
}

/// Bar and one row of columns.
pub fn render_list_h(
    c: &mut Canvas,
    t: &Theme,
    v: &ListView,
    y: i32,
    w: i32,
    h: i32,
    col_w: i32,
    max_x: i32,
) {
    if let Some(list_y) = render_top(c, t, v, y, w) {
        let fit = draw_list_cols(c, t, list_y, h, col_w, max_x, v.rows, v.cursor, v.scroll);
        draw_scrollbar_h(
            c,
            t,
            0,
            max_x,
            list_y.saturating_add(h),
            v.rows.len() as i32,
            fit,
            v.scroll,
        );
    }
}

/// None: no rows, all is drawn.
fn render_top(c: &mut Canvas, t: &Theme, v: &ListView, y: i32, w: i32) -> Option<i32> {
    let list_y = draw_breadcrumb_bar(c, t, y, w, v.breadcrumb, v.status);
    if v.rows.is_empty() {
        draw_at(c, 8, i64::from(list_y) + 20, (v.empty_text, ""), t.gray);
        return None;
    }
    Some(list_y)
}

// ---- label and value

#[derive(Clone, Copy, Default, Debug)]
pub struct KvRow<'a> {
    pub label: &'a str,
    pub value: &'a str,
    pub value_col: Rgba,
}

/// Ends before the first row that would go below `max_y`.
pub fn draw_kv_rows(
    c: &mut Canvas,
    t: &Theme,
    y: i32,
    w: i32,
    row_h: i32,
    label_w: i32,
    max_y: i32,
    rows: &[KvRow],
) {
    let [mut y, w, row_h, label_w, max_y] = wide([y, w, row_h, label_w, max_y]);
    for r in rows {
        if y + row_h > max_y {
            return;
        }
        draw_at(c, 8, y + row_h - 4, (r.label, ""), t.gray);
        draw_at(c, 8 + label_w, y + row_h - 4, (r.value, ""), r.value_col);
        c.rect(0, y + row_h - 1, w, 1, t.dark_gray);
        y += row_h;
    }
}

// ---- buttons below the screen

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum SoftButtonState {
    #[default]
    Neutral,
    On,
    Off,
    /// "Are you sure?": other ground.
    Confirm,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct SoftButton<'a> {
    pub label: &'a str,
    pub state: SoftButtonState,
    /// Buttons with the same number get a line in the same colour. 0: none.
    pub group: i32,
    /// Of the label. Not set: the colour of `state`.
    pub color: Rgba,
}

/// sky, orange, violet, amber
const GROUPS: [Rgba; 4] = [rgb(16), rgb(3), rgb(23), rgb(8)];

pub fn draw_bot_strip(
    c: &mut Canvas,
    t: &Theme,
    y: i32,
    w: i32,
    col_w: i32,
    h: i32,
    buttons: &[SoftButton; 8],
    hint: &str,
) {
    let [y, w, col_w, h] = wide([y, w, col_w, h]);
    c.rect(0, y, w, h, t.dark_gray);
    for (i, b) in (0..).zip(buttons) {
        if b.label.is_empty() {
            continue;
        }
        let x = i * col_w;
        if b.state == SoftButtonState::Confirm && t.accent != t.dark_gray {
            c.rect(x, y, col_w, h, t.accent);
        }
        let col = b.color.or(match b.state {
            SoftButtonState::On => t.on_color,
            SoftButtonState::Off => t.off_color,
            SoftButtonState::Neutral | SoftButtonState::Confirm => t.white,
        });
        let text_x = x + (col_w - i64::from(width(b.label))) / 2;
        draw_at(c, text_x, y + h - 4, (b.label, ""), col);
        if b.group != 0 {
            let group = (i64::from(b.group) - 1).rem_euclid(GROUPS.len() as i64);
            c.rect(x + 2, y, col_w - 4, 2, GROUPS[group as usize]);
        }
    }
    draw_at(c, 4 * col_w + 8, y + h - 4, (hint, ""), t.gray);
}

// ---- lines, bars, meters

/// 1 px wide, inside of the rectangle.
pub fn draw_border(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, col: Rgba) {
    let [x, y, w, h] = wide([x, y, w, h]);
    c.rect(x, y, w, 1, col);
    c.rect(x, y + h - 1, w, 1, col);
    c.rect(x, y, 1, h, col);
    c.rect(x + w - 1, y, 1, h, col);
}

pub fn draw_hline(c: &mut Canvas, x: i32, y: i32, w: i32, col: Rgba) {
    c.fill(x, y, w, 1, col);
}

pub fn draw_vline(c: &mut Canvas, x: i32, y: i32, h: i32, col: Rgba) {
    c.fill(x, y, 1, h, col);
}

/// `len * frac`, `frac` cut to 0..1. No number: 0.
fn filled(len: i64, frac: f64) -> i64 {
    (len as f64 * frac.clamp(0.0, 1.0)) as i64
}

/// Fills from the left. `frac`: 0 to 1.
pub fn draw_meter(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, frac: f64, fg: Rgba, bg: Rgba) {
    let [x, y, w, h] = wide([x, y, w, h]);
    c.rect(x, y, w, h, bg);
    c.rect(x, y, filled(w, frac), h, fg);
}

/// Fills from the bottom. `frac`: 0 to 1.
pub fn draw_meter_v(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, frac: f64, fg: Rgba, bg: Rgba) {
    let [x, y, w, h] = wide([x, y, w, h]);
    c.rect(x, y, w, h, bg);
    let full = filled(h, frac);
    c.rect(x, y + h - full, w, full, fg);
}

/// A bar over the whole width, with text.
pub fn draw_header(c: &mut Canvas, t: &Theme, y: i32, w: i32, h: i32, s: &str) {
    bar(c, wide([y, w, h]), t.crumb_bg, 4, s, t.white);
}

pub fn draw_status_bar(c: &mut Canvas, t: &Theme, y: i32, w: i32, h: i32, s: &str, is_error: bool) {
    let (bg, col) = if is_error {
        (t.off_color, t.white)
    } else {
        (t.status_bg, t.status_col)
    };
    bar(c, wide([y, w, h]), bg, 8, s, col);
}

fn bar(c: &mut Canvas, [y, w, h]: [i64; 3], bg: Rgba, x: i64, s: &str, col: Rgba) {
    c.rect(0, y, w, h, bg);
    draw_at(c, x, y + h - 5, (s, ""), col);
}
