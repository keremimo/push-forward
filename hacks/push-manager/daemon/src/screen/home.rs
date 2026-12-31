//! Picture and lights of Home. Eight entries a page, each below its button above the screen: the
//! superstar, the starred ones, then the user's order. As Go's home.go: same pixels, same colours.

use push_draw::text::{draw, draw_scaled, truncate, width, width_scaled};
use push_draw::{Canvas, Rgba, gomath, palette};
use push_midi::buttons::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::f64::consts::PI;

/// Entries on a page.
pub const PER: usize = 8;
/// The top one. All other pads are dark.
pub const PAD_ROW: i32 = 7;

const COL: i32 = 120;
const BOTTOM: i32 = 142;

const fn color(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}
const GROUND: Rgba = color(8, 10, 12);
const RULE: Rgba = color(44, 50, 56);
const DIM: Rgba = color(110, 120, 128);
const INK: Rgba = color(214, 220, 226);
const BRIGHT: Rgba = color(250, 250, 250);
const AMBER: Rgba = color(255, 180, 84);
const GREEN: Rgba = color(96, 200, 120);
const RED: Rgba = color(240, 72, 64);

/// One card.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Entry {
    pub id: String,
    pub label: String,
    /// It takes the surface. Else a tab of our list.
    pub app: bool,
    /// Name in Push's palette.
    pub color: String,
    pub star: bool,
    /// The superstar: Shift + Help, Help.
    pub first: bool,
    pub has_device_view: bool,
    pub device_view: bool,
    /// Push's Session button goes round between Live's clips and this app.
    pub session_button: bool,
    /// Lines of a tool.
    pub about: [String; 2],
    pub running: bool,
    pub starting: bool,
    /// Lines of an app.
    pub status: [String; 2],
}

impl Entry {
    /// Names as in Go's struct.
    pub fn json(&self) -> Value {
        json!({
            "ID": self.id,
            "Label": self.label,
            "App": self.app,
            "Color": self.color,
            "Star": self.star,
            "Super": self.first,
            "HasDeviceView": self.has_device_view,
            "DeviceView": self.device_view,
            "About": self.about,
            "Running": self.running,
            "Starting": self.starting,
            "Status": self.status,
        })
    }

    fn stopped(&self) -> bool {
        self.app && !self.running && !self.starting
    }
}

/// How full Live is, in percent.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Load {
    pub average: u8,
    pub peak: u8,
}

#[derive(Default)]
pub struct View {
    pub entries: Vec<Entry>,
    pub cursor: usize,
    pub last: String,
    pub notice: String,
    /// None: Live does not say it.
    pub load: Option<Load>,
}

impl View {
    fn page(&self) -> usize {
        self.cursor / PER
    }

    fn pages(&self) -> usize {
        self.entries.len().div_ceil(PER).max(1)
    }

    /// Those of the page, and the number of the first.
    pub fn page_entries(&self) -> (&[Entry], usize) {
        let from = self.page() * PER;
        let to = (from + PER).min(self.entries.len());
        (self.entries.get(from..to).unwrap_or(&[]), from)
    }

    /// Name of the app that you came from.
    fn last_label(&self) -> &str {
        let found = self.entries.iter().find(|e| e.id == self.last);
        found.map_or("", |e| &e.label)
    }
}

/// As Go: a letter stays one letter.
pub fn upper(s: &str) -> String {
    let one = |c: char| {
        let mut up = c.to_uppercase();
        up.next().filter(|_| up.len() == 0).unwrap_or(c)
    };
    s.chars().map(one).collect()
}

fn light(name: &str) -> u8 {
    palette::index(name).unwrap_or(0)
}

fn hue(name: &str) -> Rgba {
    palette::rgb(palette::index(name).unwrap_or_else(|| light("gray_blue")))
}

fn blend(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let f = |x: u8, y: u8| (f64::from(x) * (1.0 - t) + f64::from(y) * t) as u8;
    color(f(a.r, b.r), f(a.g, b.g), f(a.b, b.b))
}

fn center(c: &mut Canvas, x: i32, w: i32, s: &str, col: Rgba) {
    draw(c, x + (w - width(s)) / 2, BOTTOM + 13, s, col);
}

pub fn render(c: &mut Canvas, v: &View) {
    c.fill(0, 0, 8 * COL, 160, GROUND);
    let (page, from) = v.page_entries();
    for i in 0..PER {
        let x = i as i32 * COL;
        if i > 0 {
            c.fill(x, 4, 1, BOTTOM - 8, RULE);
        }
        if let Some(e) = page.get(i) {
            card(c, x, e, from + i == v.cursor, e.id == v.last);
        }
    }
    bottom(c, v);
}

fn card(c: &mut Canvas, x: i32, e: &Entry, chosen: bool, last: bool) {
    let hue = hue(&e.color);
    let stopped = e.stopped();
    let stripe = if stopped {
        blend(hue, GROUND, 0.72)
    } else {
        hue
    };
    c.fill(x + 6, 0, COL - 12, 4, stripe); // below its button
    if chosen {
        c.fill(x + 3, 7, COL - 6, BOTTOM - 11, blend(GROUND, hue, 0.16));
        c.fill(x + 3, 7, COL - 6, 1, AMBER);
        c.fill(x + 3, BOTTOM - 5, COL - 6, 1, AMBER);
        c.fill(x + 3, 7, 1, BOTTOM - 11, AMBER);
        c.fill(x + COL - 4, 7, 1, BOTTOM - 11, AMBER);
    }
    let ink = if stopped { DIM } else { BRIGHT };
    let name = upper(&e.label);
    if width_scaled(&name, 2) <= COL - 18 {
        draw_scaled(c, x + 10, 33, 2, &name, ink);
    } else {
        draw(c, x + 10, 29, &truncate(&name, 15), ink);
    }
    let kind = if e.app { "APP" } else { "TOOL" };
    draw(
        c,
        x + 10,
        50,
        kind,
        if e.app && !stopped { hue } else { DIM },
    );
    if e.first {
        ring(c, x + COL - 18, 46, 8);
        star(c, x + COL - 18, 46, 5);
    } else if e.star {
        star(c, x + COL - 18, 46, 7);
    }
    let own = if e.app { &e.status } else { &e.about };
    let lines = match stopped {
        true => ["STOPPED", ""],
        false => [&*own[0], &*own[1]],
    };
    let ink = if stopped { DIM } else { INK };
    for (line, y) in lines.iter().zip([76, 92]) {
        draw(c, x + 10, y, &truncate(&upper(line), 14), ink);
    }
    if e.starting {
        c.fill(x + 10, 119, 7, 7, AMBER);
        draw(c, x + 22, 128, "STARTING...", AMBER);
    } else if stopped {
        draw(c, x + 10, 128, "PRESS TO START", INK);
    } else if e.app {
        c.fill(x + 10, 119, 7, 7, hue);
        draw(c, x + 22, 128, "RUNNING", hue);
    }
    if e.app && last && !stopped && !e.starting {
        let w = width("LAST") + 8;
        c.fill(x + COL - 10 - w, 118, w, 13, AMBER);
        draw(c, x + COL - 6 - w, 128, "LAST", GROUND);
    }
}

/// What the buttons below the screen do.
fn bottom(c: &mut Canvas, v: &View) {
    c.fill(0, BOTTOM, 8 * COL, 1, RULE);
    let last = v.last_label();
    if !last.is_empty() {
        center(c, 0, COL, &format!("< {}", upper(last)), INK);
    }
    let lit = |c: &mut Canvas, col: i32, cols: i32, side: i32| {
        c.fill(
            col * COL + side,
            BOTTOM + 2,
            cols * COL - 2 * side,
            15,
            AMBER,
        );
        GROUND
    };
    if let Some(e) = v.entries.get(v.cursor) {
        let ink = if e.star { lit(c, 1, 1, 8) } else { INK };
        center(c, COL, COL, "STAR", ink);
        if e.has_device_view {
            let (text, ink) = match e.device_view {
                true => ("DEVICE ON", lit(c, 2, 1, 8)),
                false => ("DEVICE OFF", INK),
            };
            center(c, 2 * COL, COL, text, ink);
        }
    }
    if !v.notice.is_empty() {
        let ink = lit(c, 3, 4, 4);
        center(c, 3 * COL, 4 * COL, &truncate(&v.notice, 64), ink);
    } else {
        let mut hint = String::new();
        if let Some(e) = v.entries.iter().rfind(|e| e.first) {
            hint = format!("SHIFT+HELP, HELP: {}", upper(&e.label));
        }
        if v.pages() > 1 {
            hint += &format!("     PAGE {}/{}", v.page() + 1, v.pages());
        }
        let (cols, letters) = match v.load {
            Some(_) => (3, 50),
            None => (4, 64),
        };
        center(c, 3 * COL, cols * COL, &truncate(hint.trim(), letters), DIM);
        if let Some(load) = v.load {
            meter(c, load);
        }
    }
    center(c, 7 * COL, COL, "LIVE", INK);
}

/// The bar left of LIVE. The line in it is the peak.
fn meter(c: &mut Canvas, load: Load) {
    const X: i32 = 6 * COL + 8;
    const WIDE: i32 = COL - 16;
    let color = match load.average {
        _ if load.peak >= 100 => RED,
        85.. => RED,
        60.. => AMBER,
        _ => GREEN,
    };
    let at = |percent: u8| WIDE * i32::from(percent.min(100)) / 100;
    c.fill(X, BOTTOM + 2, WIDE, 15, blend(GROUND, color, 0.2));
    c.fill(
        X,
        BOTTOM + 2,
        at(load.average),
        15,
        blend(GROUND, color, 0.55),
    );
    c.fill(
        X + at(load.peak).clamp(1, WIDE) - 1,
        BOTTOM + 2,
        1,
        15,
        color,
    );
    let text = format!("LOAD {}%", load.average);
    center(c, 6 * COL, COL, &text, BRIGHT);
}

fn ring(c: &mut Canvas, cx: i32, cy: i32, r: i32) {
    for y in cy - r - 1..=cy + r + 1 {
        for x in cx - r - 1..=cx + r + 1 {
            let d = gomath::hypot(f64::from(x - cx) + 0.5, f64::from(y - cy) + 0.5);
            if d <= f64::from(r) + 0.5 && d >= f64::from(r) - 1.5 {
                c.set(x, y, AMBER);
            }
        }
    }
}

/// Five points, `r` pixels from the middle.
fn star(c: &mut Canvas, cx: i32, cy: i32, r: i32) {
    let points: [(f64, f64); 10] = std::array::from_fn(|i| {
        let a = -PI / 2.0 + i as f64 * PI / 5.0;
        let r = f64::from(r) * if i % 2 == 1 { 0.45 } else { 1.0 };
        let (sin, cos) = (gomath::sin(a), gomath::cos(a));
        (f64::from(cx) + r * cos, f64::from(cy) + r * sin)
    });
    for y in cy - r..=cy + r {
        for x in cx - r..=cx + r {
            let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let mut inside = false;
            for (i, (xi, yi)) in points.iter().enumerate() {
                let (xj, yj) = points[(i + 9) % 10];
                if (*yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
                    inside = !inside;
                }
            }
            if inside {
                c.set(x, y, AMBER);
            }
        }
    }
}

/// Note or CC, and its colour.
pub type Lit = BTreeMap<u8, u8>;

/// Pads and buttons.
pub fn lights(v: &View) -> (Lit, Lit) {
    let (page, from) = v.page_entries();
    let (mut pads, mut ccs) = (Lit::new(), Lit::new());
    let white = light("white_btn");
    for col in 0..PER as u8 {
        let e = page.get(usize::from(col));
        let chosen = e.is_some() && from + usize::from(col) == v.cursor;
        let pad = match e {
            None => 0,
            Some(_) if chosen => white,
            // not "dim": 1 is red on a pad
            Some(e) if e.stopped() => light("dgray"),
            Some(e) => match light(&e.color) {
                0 => light("gray_blue"),
                c => c,
            },
        };
        for row in 0..8 {
            pads.insert(
                pad_note(col.into(), row),
                if row == PAD_ROW { pad } else { 0 },
            );
        }
        let top = match e {
            None => 0,
            Some(_) if chosen => light("amber"),
            Some(_) => white,
        };
        ccs.insert(CC_SCREEN_TOP_1 + col, top);
        ccs.insert(CC_SCREEN_BOT_1 + col, 0);
    }
    let on = |on: bool| if on { light("amber") } else { white };
    if !v.last_label().is_empty() {
        ccs.insert(CC_SCREEN_BOT_1, white);
    }
    if let Some(e) = v.entries.get(v.cursor) {
        ccs.insert(CC_SCREEN_BOT_2, on(e.star));
        if e.has_device_view {
            ccs.insert(CC_SCREEN_BOT_3, on(e.device_view));
        }
    }
    ccs.insert(CC_SCREEN_BOT_8, white);
    let full = |on: bool| if on { 127 } else { 0 };
    ccs.insert(CC_PAGE_LEFT, full(v.page() > 0));
    ccs.insert(CC_PAGE_RIGHT, full(v.page() + 1 < v.pages()));
    ccs.insert(CC_HELP, 127);
    (pads, ccs)
}
