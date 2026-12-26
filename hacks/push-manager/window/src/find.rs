//! What the search for a plugin's presets sees: the small things to click in a picture of its window,
//! and the name of a sound in its state. Pure: no plugin, no screen. The same rules for every plugin.

use std::collections::{BTreeMap, BTreeSet};

/// The neighbourhood that says what is light and what is dark.
const AROUND: usize = 12;
/// Less between the lightest and the darkest there: nothing is drawn.
const CONTRAST: i32 = 40;
/// The background is the usual grey of a wide neighbourhood, on a picture this many times smaller.
const SMALLER: usize = 4;
const WIDE: usize = 7;
/// So much lighter or darker than the background is a symbol: faint ones, and strong ones alone.
const STEPS: [i32; 2] = [25, 80];
/// Of a symbol, in pixels.
const HEIGHT: std::ops::RangeInclusive<usize> = 6..=48;
const WIDTH: std::ops::RangeInclusive<usize> = 4..=64;
/// Percent of a picture.
const MUCH: usize = 4;
/// Two of them are one place to click.
const SAME: i32 = 9;

/// A picture in grey, 0 to 255, row after row.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub grey: Vec<u8>,
}

impl Picture {
    /// Is much of it not what the other shows? Then something opened or closed, like a list over
    /// the window. A knob that moved is not much.
    pub fn far_from(&self, other: &Picture) -> bool {
        if self.grey.len() != other.grey.len() {
            return true;
        }
        let both = self.grey.iter().zip(&other.grey);
        let moved = both.filter(|(a, b)| a.abs_diff(**b) > 24).count();
        moved * 100 > self.grey.len() * MUCH
    }
}

/// Something small that is drawn in a window, and that a user could click.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
    /// 3: points to a side and has its mirror picture left of it, as "one on" beside "one back".
    /// 2: points to a side. 1: all others.
    pub rank: u8,
    shape: Shape,
}

impl Spot {
    /// How much it is the other one seen in a mirror, 0 to 1. Two of a different size: 0.
    /// One that is the same from both sides is its own mirror picture, and is no arrow: 0.
    pub fn mirrors(&self, other: &Spot) -> f64 {
        let (a, b) = (&self.shape, &other.shape);
        let near = a.width.abs_diff(b.width) < 4 && a.height.abs_diff(b.height) < 4;
        let points = a.turned().0 < 0.8 && b.turned().0 < 0.8;
        if near && points { a.mirrors(b) } else { 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Shape {
    x: i32,
    y: i32,
    width: usize,
    height: usize,
    bits: Vec<bool>,
}

impl Shape {
    fn at(&self, x: usize, y: usize) -> bool {
        self.bits[y * self.width + x]
    }

    /// Is a pixel of it there, or right beside? Thin lines move by one pixel when they are drawn again.
    fn near(&self, x: usize, y: usize) -> bool {
        let rows = y.saturating_sub(1)..(y + 2).min(self.height);
        let mut all = rows
            .flat_map(|ny| (x.saturating_sub(1)..(x + 2).min(self.width)).map(move |nx| (nx, ny)));
        all.any(|(nx, ny)| self.at(nx, ny))
    }

    /// How much of it is where `to` says, 0 to 1. `to`: a place in the other one for a place in this.
    fn covers(&self, other: &Shape, to: impl Fn(usize, usize) -> (usize, usize)) -> f64 {
        let (mut all, mut found) = (0, 0);
        for y in 0..self.height {
            for x in 0..self.width {
                if !self.at(x, y) {
                    continue;
                }
                let (ox, oy) = to(x, y);
                all += 1;
                found += usize::from(ox < other.width && oy < other.height && other.near(ox, oy));
            }
        }
        found as f64 / all.max(1) as f64
    }

    /// How much of it stays when it is turned over: left to right, and top to bottom. 0 to 1.
    fn turned(&self) -> (f64, f64) {
        let (w, h) = (self.width, self.height);
        let side = self.covers(self, |x, y| (w - 1 - x, y));
        let up = self.covers(self, |x, y| (x, h - 1 - y));
        (side, up)
    }

    /// How much of it is `other` seen in a mirror, 0 to 1.
    fn mirrors(&self, other: &Shape) -> f64 {
        let a = self.covers(other, |x, y| (other.width.wrapping_sub(1 + x), y));
        let b = other.covers(self, |x, y| (self.width.wrapping_sub(1 + x), y));
        a.min(b)
    }
}

/// Smallest and largest of each window of `2 * AROUND + 1` along one line.
fn spread(line: &[u8], low: &mut [u8], high: &mut [u8]) {
    for at in 0..line.len() {
        let from = at.saturating_sub(AROUND);
        let to = (at + AROUND + 1).min(line.len());
        low[at] = *line[from..to].iter().min().unwrap_or(&0);
        high[at] = *line[from..to].iter().max().unwrap_or(&0);
    }
}

/// For each pixel, the darkest and the lightest around it.
fn around(picture: &Picture) -> (Vec<u8>, Vec<u8>) {
    let (w, h) = (picture.width, picture.height);
    let (mut low, mut high) = (vec![0; w * h], vec![0; w * h]);
    let mut unused = vec![0; w.max(h)];
    for y in 0..h {
        let row = y * w..(y + 1) * w;
        let line = &picture.grey[row.clone()];
        spread(line, &mut low[row.clone()], &mut unused[..w]);
        spread(line, &mut unused[..w], &mut high[row]);
    }
    let (mut column, mut out) = (vec![0; h], vec![0; h]);
    for x in 0..w {
        for (all, most) in [(&mut low, false), (&mut high, true)] {
            for y in 0..h {
                column[y] = all[y * w + x];
            }
            match most {
                true => spread(&column, &mut unused[..h], &mut out),
                false => spread(&column, &mut out, &mut unused[..h]),
            }
            for y in 0..h {
                all[y * w + x] = out[y];
            }
        }
    }
    (low, high)
}

/// The background of each pixel: the middle grey of a wide neighbourhood.
fn background(picture: &Picture) -> Vec<u8> {
    let (w, h) = (picture.width, picture.height);
    let (sw, sh) = (w.div_ceil(SMALLER), h.div_ceil(SMALLER));
    let small = |x: usize, y: usize| picture.grey[y * SMALLER * w + x * SMALLER];
    let mut middle = vec![0u8; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            let mut count = [0u16; 256];
            let mut all = 0;
            for ny in y.saturating_sub(WIDE)..(y + WIDE + 1).min(sh) {
                for nx in x.saturating_sub(WIDE)..(x + WIDE + 1).min(sw) {
                    count[usize::from(small(nx, ny))] += 1;
                    all += 1;
                }
            }
            let mut below = 0;
            for (grey, n) in count.iter().enumerate() {
                below += n;
                if below * 2 > all {
                    middle[y * sw + x] = grey as u8;
                    break;
                }
            }
        }
    }
    (0..w * h)
        .map(|n| middle[n / w / SMALLER * sw + n % w / SMALLER])
        .collect()
}

/// Shapes of pixels that touch, also at a corner, if they have the size of a symbol.
fn shapes(mask: &[bool], w: usize, h: usize, all: &mut Vec<Shape>) {
    let mut seen = vec![false; mask.len()];
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let (mut pixels, mut next) = (Vec::new(), vec![start]);
        while let Some(at) = next.pop() {
            let (x, y) = (at % w, at / w);
            pixels.push((x, y));
            for (nx, ny) in (y.saturating_sub(1)..(y + 2).min(h))
                .flat_map(|ny| (x.saturating_sub(1)..(x + 2).min(w)).map(move |nx| (nx, ny)))
            {
                let n = ny * w + nx;
                if mask[n] && !seen[n] {
                    seen[n] = true;
                    next.push(n);
                }
            }
        }
        let left = pixels.iter().map(|p| p.0).min().unwrap_or(0);
        let top = pixels.iter().map(|p| p.1).min().unwrap_or(0);
        let width = pixels.iter().map(|p| p.0).max().unwrap_or(0) - left + 1;
        let height = pixels.iter().map(|p| p.1).max().unwrap_or(0) - top + 1;
        if !HEIGHT.contains(&height) || !WIDTH.contains(&width) {
            continue;
        }
        let mut bits = vec![false; width * height];
        for (x, y) in pixels {
            bits[(y - top) * width + x - left] = true;
        }
        all.push(Shape {
            x: (left + width / 2) as i32,
            y: (top + height / 2) as i32,
            width,
            height,
            bits,
        });
    }
}

/// All small things in a picture of a window, the most arrow-like first, then from the top. What a
/// click on one does is not known from its look: the search tries them.
pub fn spots(picture: &Picture) -> Vec<Spot> {
    let (w, h) = (picture.width, picture.height);
    if w == 0 || h == 0 || picture.grey.len() != w * h {
        return Vec::new();
    }
    let (low, high) = around(picture);
    let back = background(picture);
    let grey = |n: usize| i32::from(picture.grey[n]);
    let mut found = Vec::new();
    let mut add = |is: &dyn Fn(usize) -> bool| {
        let mask: Vec<bool> = (0..w * h).map(is).collect();
        shapes(&mask, w, h, &mut found);
    };
    for step in STEPS {
        add(&|n| grey(n) - i32::from(back[n]) > step);
        add(&|n| i32::from(back[n]) - grey(n) > step);
    }
    let busy = |n: usize| i32::from(high[n]) - i32::from(low[n]) > CONTRAST;
    let mid = |n: usize| (i32::from(high[n]) + i32::from(low[n])) / 2;
    add(&|n| busy(n) && grey(n) > mid(n));
    add(&|n| busy(n) && grey(n) < mid(n));

    let near = |a: usize, b: usize| a.abs_diff(b) < 4;
    let mut all: Vec<Spot> = Vec::new();
    for shape in &found {
        let (side, up) = shape.turned();
        let points = side < 0.8 && up > 0.6;
        let partner = |o: &&Shape| {
            o.x < shape.x
                && (o.y - shape.y).abs() < 4
                && near(o.width, shape.width)
                && near(o.height, shape.height)
        };
        let mirrors = found.iter().filter(partner);
        let mirror = mirrors
            .filter(|o| o.mirrors(shape) > 0.75)
            .max_by_key(|o| o.x);
        let mirror = mirror.filter(|_| points);
        let rank = match (mirror.is_some(), side < 0.8 && up > 0.75) {
            (true, _) => 3,
            (false, true) => 2,
            _ => 1,
        };
        all.push(Spot {
            x: shape.x,
            y: shape.y,
            rank,
            shape: shape.clone(),
        });
    }
    all.sort_by_key(|s| (std::cmp::Reverse(s.rank), s.y, s.x));
    let mut keep: Vec<Spot> = Vec::new();
    for spot in all {
        let far = |k: &Spot| (k.x - spot.x).abs() > SAME || (k.y - spot.y).abs() > SAME;
        if keep.iter().all(far) {
            keep.push(spot);
        }
    }
    keep
}

/// Keys that hold the name of a sound, without case and signs.
const KEYS: [&str; 7] = [
    "preset",
    "patch",
    "name",
    "program",
    "presetname",
    "patchname",
    "programname",
];
const LONGEST: usize = 120;

fn plain(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// Values by key, and how deep in the state they were: the outermost ones count. A key with two
/// different values there says nothing.
#[derive(Default)]
struct Fields(BTreeMap<String, (usize, BTreeSet<String>)>);

impl Fields {
    fn add(&mut self, key: &[u8], value: &[u8]) {
        self.add_at(0, key, value);
    }

    fn add_at(&mut self, depth: usize, key: &[u8], value: &[u8]) {
        let (Ok(key), Ok(value)) = (std::str::from_utf8(key), std::str::from_utf8(value)) else {
            return;
        };
        let value = value.trim();
        let good = (1..=LONGEST).contains(&value.chars().count())
            && value.chars().any(char::is_alphabetic)
            && !value.chars().any(char::is_control);
        if !good || !KEYS.contains(&plain(key).as_str()) {
            return;
        }
        let had = self.0.entry(plain(key)).or_insert((depth, BTreeSet::new()));
        if depth < had.0 {
            *had = (depth, BTreeSet::new());
        }
        if depth == had.0 {
            had.1.insert(value.into());
        }
    }
}

/// `key="value"` in the first two levels of XML.
fn xml(state: &[u8], fields: &mut Fields) {
    let Some(start) = state.iter().position(|b| *b == b'<') else {
        return;
    };
    let mut depth = 0usize;
    for tag in state[start..].split(|b| *b == b'<').skip(1).take(100_000) {
        let Some(end) = tag.iter().position(|b| *b == b'>') else {
            break;
        };
        let tag = &tag[..end];
        match tag.first() {
            Some(b'/') => depth = depth.saturating_sub(1),
            Some(b'?' | b'!') => {}
            _ => {
                if depth < 2 {
                    attributes(tag, depth, fields);
                }
                depth += usize::from(tag.last() != Some(&b'/'));
            }
        }
    }
}

fn attributes(tag: &[u8], depth: usize, fields: &mut Fields) {
    let mut rest = tag;
    while let Some(equals) = rest.windows(2).position(|w| w == b"=\"") {
        let key_from = rest[..equals]
            .iter()
            .rposition(|b| b.is_ascii_whitespace())
            .map_or(0, |n| n + 1);
        let value = &rest[equals + 2..];
        let Some(end) = value.iter().position(|b| *b == b'"') else {
            return;
        };
        fields.add_at(depth, &rest[key_from..equals], &value[..end]);
        rest = &value[end + 1..];
    }
}

/// `"key":"value"` at the top of a JSON object.
fn json(state: &[u8], fields: &mut Fields) {
    let Some(start) = state.iter().position(|b| *b == b'{') else {
        return;
    };
    let (mut depth, mut at, mut key) = (0usize, start, None::<&[u8]>);
    let text = &state[..state.len().min(start + (4 << 20))];
    while at < text.len() {
        match text[at] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return;
                }
            }
            b'"' => {
                let from = at + 1;
                at = from;
                while at < text.len() && text[at] != b'"' {
                    at += 1 + usize::from(text[at] == b'\\');
                }
                let word = &text[from..at.min(text.len())];
                let after = text[(at + 1).min(text.len())..]
                    .iter()
                    .find(|b| !b.is_ascii_whitespace());
                match (key.take(), after) {
                    (None, Some(b':')) if depth == 1 => key = Some(word),
                    (Some(key), _) if depth == 1 => fields.add(key, word),
                    _ => {}
                }
            }
            b',' => key = None,
            _ => {}
        }
        at += 1;
    }
}

/// Lines `key=value` and `#key=value`, and a key with its value after a zero byte.
fn lines(state: &[u8], fields: &mut Fields) {
    let breaks = |b: &u8| matches!(b, 0 | b'\r' | b'\n');
    let mut before: &[u8] = &[];
    for piece in state.split(breaks).take(200_000) {
        if let Some(equals) = piece.iter().position(|b| *b == b'=') {
            let key = piece[..equals]
                .strip_prefix(b"#")
                .unwrap_or(&piece[..equals]);
            if key.iter().all(u8::is_ascii_alphabetic) {
                fields.add(key, &piece[equals + 1..]);
            }
        }
        if (1..20).contains(&before.len()) && before.iter().all(u8::is_ascii_alphabetic) {
            fields.add(before, piece);
        }
        before = piece;
    }
}

/// The name of the sound that a state holds, if the state says it in one of the usual ways and in
/// one way only. None: we cannot read one. Never a guess.
pub fn name(state: &[u8]) -> Option<String> {
    let mut fields = Fields::default();
    xml(state, &mut fields);
    json(state, &mut fields);
    lines(state, &mut fields);
    let sure = fields.0.values().filter(|(_, values)| values.len() == 1);
    let names: BTreeSet<&String> = sure.flat_map(|(_, values)| values).collect();
    match names.len() {
        1 => names.into_iter().next().cloned(),
        _ => None,
    }
}

/// How far two states are apart: bytes that differ, and all of the longer one's when the lengths differ.
pub fn apart(a: &[u8], b: &[u8]) -> usize {
    if a.len() != b.len() {
        return a.len().max(b.len());
    }
    a.iter().zip(b).filter(|(p, q)| p != q).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An arrow with a shaft, 11 high, that points to the left or to the right.
    fn arrow(picture: &mut Picture, left: usize, top: usize, to_right: bool, grey: u8) {
        for row in 0..11usize {
            let long = 6 - row.abs_diff(5);
            for n in 0..if row == 5 { 14 } else { long } {
                let x = if to_right { left + 13 - n } else { left + n };
                picture.grey[(top + row) * picture.width + x] = grey;
            }
        }
    }

    fn empty(grey: u8) -> Picture {
        Picture {
            width: 300,
            height: 160,
            grey: vec![grey; 300 * 160],
        }
    }

    #[test]
    fn arrows_side_by_side_come_first() {
        for (ground, ink) in [(30, 220), (230, 20), (120, 160)] {
            let mut picture = empty(ground);
            // a square above them, and one arrow alone
            for y in 20..31 {
                for x in 200..211 {
                    picture.grey[y * 300 + x] = ink;
                }
            }
            arrow(&mut picture, 60, 80, false, ink);
            arrow(&mut picture, 90, 80, true, ink);
            arrow(&mut picture, 200, 130, true, ink);
            let found = spots(&picture);
            assert_eq!(found.len(), 4, "{ground}: {found:?}");
            let first = &found[0];
            assert_eq!((first.rank, first.y), (3, 85), "{ground}: {found:?}");
            assert!((90..104).contains(&first.x), "{ground}: {found:?}");
            let left = found.iter().find(|s| s.y == 85 && s.x < 80).unwrap();
            assert!(first.mirrors(left) > 0.9, "{ground}: {found:?}");
            assert!(first.mirrors(first) < 0.6, "{ground}: {found:?}");
            // the left one of the two has no mirror picture left of it
            assert!(found[1..].iter().all(|s| s.rank < 3), "{ground}: {found:?}");
            let square = found.iter().find(|s| s.y < 40).unwrap();
            assert_eq!(square.rank, 1, "{ground}: {found:?}");
            assert_eq!(square.mirrors(square), 0.0);
        }
        assert!(spots(&empty(30)).is_empty());
        let none = Picture {
            width: 0,
            height: 0,
            grey: Vec::new(),
        };
        assert!(spots(&none).is_empty());
    }

    #[test]
    fn thin_arrows_one_pixel_apart_are_still_a_pair() {
        let mut picture = empty(40);
        // "<" and ">" of thin lines, 13 high. The right one sits one pixel lower and is one wider
        for row in 0..13usize {
            let in_ = 6 - row.abs_diff(6);
            picture.grey[(50 + row) * 300 + 106 - in_] = 200;
            picture.grey[(51 + row) * 300 + 200 + in_] = 200;
            picture.grey[(51 + row) * 300 + 201 + in_] = 200;
        }
        let found = spots(&picture);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!((found[0].rank, found[0].x > 150), (3, true), "{found:?}");
        assert!(found[0].mirrors(&found[1]) > 0.75, "{found:?}");
    }

    #[test]
    fn a_list_over_the_window_is_far_from_it() {
        let (base, mut knob, mut list) = (empty(40), empty(40), empty(40));
        knob.grey[..300 * 3].fill(200);
        list.grey[300 * 40..300 * 120].fill(90);
        assert!(!base.far_from(&base) && !knob.far_from(&base) && list.far_from(&base));
    }

    #[test]
    fn the_name_of_a_sound_is_read_and_never_guessed() {
        let xml = b"VST3\x01\x02<?xml version=\"1.0\"?><patch name=\"Warm Pad\"><osc name=\"a\"/><osc name=\"b\"/></patch>";
        assert_eq!(name(xml).as_deref(), Some("Warm Pad"));
        let deep = b"<a><b><c name=\"Inner\"/></b></a>";
        assert_eq!(name(deep), None);
        let json = br#"{"author":"x","preset_name":"Deep \"Bass\"","settings":{"name":"no"}}"#;
        assert_eq!(name(json).as_deref(), Some(r#"Deep \"Bass\""#));
        assert_eq!(name(b"#AM=x\n#pgm=Soft Keys\nvalue=3\n").as_deref(), None);
        assert_eq!(
            name(b"#AM=x\n#Program=Soft Keys\nvalue=3\n").as_deref(),
            Some("Soft Keys")
        );
        assert_eq!(
            name(b"\x07\x00name\x00Bright Plate\x00\x01").as_deref(),
            Some("Bright Plate")
        );
        // two different ones, a number only, nothing
        assert_eq!(name(b"name=One\npreset=Two\n"), None);
        assert_eq!(name(b"name=12\n"), None);
        assert_eq!(name(&[0, 1, 2, 3, 255]), None);
        assert_eq!(name(b"name=One\npreset=One\n").as_deref(), Some("One"));
    }

    #[test]
    fn states_apart() {
        assert_eq!(apart(b"abcd", b"abcd"), 0);
        assert_eq!(apart(b"abcd", b"abxd"), 1);
        assert_eq!(apart(b"abcd", b"abcde"), 5);
    }
}
