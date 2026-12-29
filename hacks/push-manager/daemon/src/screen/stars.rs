//! The picture of the splash: stars fly past, slow down, and the text opens from the middle.

use push_draw::text::draw_basic;
use push_draw::{Canvas, FRAME_H, FRAME_W, Rgba};

/// All of it, black to black.
pub const TIME_MS: f64 = 2500.0;

const W: i32 = FRAME_W as i32;
const H: i32 = FRAME_H as i32;
const MIDDLE: (f64, f64) = (W as f64 / 2.0, H as f64 / 2.0);

const COUNT: usize = 420;
/// Nearer than this: it is past us, and starts far away again.
const NEAR: f64 = 0.04;
/// So bright are the stars in the first picture while we wait, and after so many they have their full light.
const DIM: f64 = 0.6;
const BRIGHT_AFTER: f64 = 40.0;
/// Letters are 7x13. Two times Scale2x.
const SCALE: i32 = 4;
/// What flew by in so many ms is on it, as in a photo.
const TAIL: f64 = 60.0;
/// Of the glow around the letters.
const GLOW: usize = 9;

type Color = [f64; 3];
const WHITE: Color = [255.0, 255.0, 255.0];
const BLUE: Color = [110.0, 170.0, 255.0];
const ORANGE: Color = [255.0, 150.0, 70.0];

/// Any numbers will do, but the same at each start. xorshift64*
struct Dice(u64);

impl Dice {
    /// 0 to 1.
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

struct Star {
    x: f64,
    y: f64,
    /// How far away: 1 to NEAR.
    z: f64,
    color: Color,
}

impl Star {
    fn new(dice: &mut Dice, z: f64) -> Star {
        let color = match dice.roll() {
            c if c < 0.22 => BLUE,
            c if c < 0.34 => ORANGE,
            _ => WHITE,
        };
        let mut side = || dice.roll() * 2.0 - 1.0;
        let (x, y) = (side(), side());
        Star { x, y, z, color }
    }
}

pub struct Splash {
    dice: Dice,
    stars: Vec<Star>,
    /// Their light while they wait, 0 to 1.
    lit: f64,
    /// How far they flew until the picture before.
    flown: f64,
    /// Letters and the glow around them, 0 to 1, a value for each pixel.
    text: Vec<f32>,
    glow: Vec<f32>,
    version: String,
}

impl Splash {
    /// `text`: only ASCII, the font has nothing else.
    pub fn new(text: &str, version: &str) -> Splash {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        let stars = (0..COUNT)
            .map(|_| {
                let z = NEAR + dice.roll() * (1.0 - NEAR);
                Star::new(&mut dice, z)
            })
            .collect();
        let text = letters(text);
        let glow = blurred(&blurred(&text));
        Splash {
            dice,
            stars,
            lit: 0.0,
            flown: 0.0,
            text,
            glow,
            version: match version {
                "" => String::new(),
                v => format!("v{v}"),
            },
        }
    }

    /// The first picture again.
    pub fn again(&mut self) {
        self.lit = 0.0;
    }

    /// Before `draw`, any number of times: the stars stand still and get brighter with each picture, not with
    /// the time. So nobody sees it when a picture comes late.
    pub fn wait(&mut self, c: &mut Canvas) {
        self.lit = match self.lit {
            0.0 => DIM,
            lit => (lit + (1.0 - DIM) / BRIGHT_AFTER).min(1.0),
        };
        c.fill(0, 0, W, H, solid([0.0; 3]));
        for star in &self.stars {
            streak(c, star, speed(0.0) * TAIL, self.lit, 1.0);
        }
    }

    /// The picture at `ms` after the first one of these. Time only goes forward.
    pub fn draw(&mut self, c: &mut Canvas, ms: f64) {
        c.fill(0, 0, W, H, solid([0.0; 3]));
        let on = self.lit + (1.0 - self.lit) * rise(ms, 0.0, 180.0);
        let light = on * (1.0 - rise(ms, TIME_MS - 320.0, TIME_MS - 30.0));
        if light <= 0.0 {
            return;
        }
        let flown = distance(ms);
        let step = flown - self.flown;
        self.flown = flown;
        let tail = speed(ms) * TAIL;
        // those that waited: large until they fly
        let still = if self.lit > 0.0 {
            1.0 - rise(ms, 0.0, 450.0)
        } else {
            0.0
        };
        for star in &mut self.stars {
            star.z -= step;
            if star.z <= NEAR {
                *star = Star::new(&mut self.dice, 1.0);
            }
            streak(c, star, tail, light, still);
        }
        self.draw_text(c, ms, light);
        if !self.version.is_empty() {
            let v = 130.0 * rise(ms, 1000.0, 1300.0) * light;
            let wide = 7 * self.version.len() as i32 - 1;
            if v >= 1.0 {
                draw_basic(c, (W - wide) / 2, 136, 1, &self.version, solid([v; 3]));
            }
        }
    }

    /// Opens from the middle to both sides, a bright edge first.
    fn draw_text(&self, c: &mut Canvas, ms: f64, light: f64) {
        // blue flash behind it as it opens, then a calm rest
        let flash = 0.55 + 0.9 * rise(ms, 600.0, 800.0) * (1.0 - rise(ms, 800.0, 1500.0));
        let columns: Vec<(f64, f64)> = (0..FRAME_W)
            .map(|x| {
                let from = 600.0 + (x as f64 - MIDDLE.0).abs() * 1.0;
                let open = rise(ms, from, from + 120.0);
                (open, open * (1.0 - rise(ms, from + 80.0, from + 420.0)))
            })
            .collect();
        let rows = c.pixels_mut().chunks_exact_mut(FRAME_W);
        let from = self.text.chunks_exact(FRAME_W);
        for ((row, text), glow) in rows.zip(from).zip(self.glow.chunks_exact(FRAME_W)) {
            for (x, p) in row.iter_mut().enumerate() {
                let (open, edge) = columns[x];
                let glow = f64::from(glow[x]) * open;
                if glow <= 0.002 {
                    continue;
                }
                let on = f64::from(text[x]) * open;
                let mix = |below: u8, ink: f64, shine: f64| {
                    // stars go dark behind the letters, so that they can be read
                    let below = f64::from(below) * (1.0 - (glow * 1.3).min(0.85));
                    let all = below + shine * glow * flash * light;
                    (all + (ink * light - all) * on).clamp(0.0, 255.0) as u8
                };
                // the edge is blue-white, the letters rest a little warmer
                *p = Rgba {
                    r: mix(p.r, 255.0 - 90.0 * edge, 30.0),
                    g: mix(p.g, 250.0 - 30.0 * edge, 95.0),
                    b: mix(p.b, 240.0 + 15.0 * edge, 255.0),
                    a: 255,
                };
            }
        }
    }
}

/// 0 before `from`, 1 after `to`, soft at both ends.
fn rise(ms: f64, from: f64, to: f64) -> f64 {
    let k = ((ms - from) / (to - from)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

/// Of the stars, in z for each ms: they set off, race until the text opens, and drift.
fn speed(ms: f64) -> f64 {
    const DRIFT: f64 = 0.00011;
    const RACE: f64 = 0.0021;
    DRIFT + RACE * rise(ms, 50.0, 500.0) * (1.0 - rise(ms, 550.0, 1150.0))
}

/// The sum of `speed` until then. In fixed steps: a picture that comes late changes nothing.
fn distance(ms: f64) -> f64 {
    const STEP: f64 = 5.0;
    let steps = (ms.clamp(0.0, TIME_MS) / STEP) as usize;
    let whole: f64 = (0..steps).map(|i| speed(i as f64 * STEP) * STEP).sum();
    let rest = ms.clamp(0.0, TIME_MS) - steps as f64 * STEP;
    whole + speed(steps as f64 * STEP) * rest
}

fn place(star: &Star, z: f64) -> (f64, f64) {
    // wide screen: the same angle to all sides, so more of them left and right
    let (x, y) = (star.x * W as f64 * 0.13, star.y * H as f64 * 0.42);
    (MIDDLE.0 + x / z, MIDDLE.1 + y / z)
}

/// From where it is back to where it was, darker to the end. `still`, 0 to 1: larger and brighter, a star that
/// does not fly has no tail to be seen by.
fn streak(c: &mut Canvas, star: &Star, tail: f64, light: f64, still: f64) {
    let (x, y) = place(star, star.z);
    let (tx, ty) = place(star, star.z + tail);
    if (tx < 0.0 && x < 0.0) || (tx > W as f64 && x > W as f64) {
        return;
    }
    let near = 1.0 - star.z;
    // comes out of the dark far away
    let bright = (0.28 + 0.90 * near * near) * (near / 0.12).min(1.0) * light;
    if still > 0.0 {
        let v = still * light * (0.25 + 1.1 * near) * (near / 0.12).min(1.0);
        for (dx, dy, part) in [
            (0.0, 0.0, 1.0),
            (1.0, 0.0, 0.7),
            (0.0, 1.0, 0.7),
            (1.0, 1.0, 0.5),
            (-1.0, 0.0, 0.4 * near),
            (0.0, -1.0, 0.4 * near),
            (2.0, 0.0, 0.4 * near),
            (0.0, 2.0, 0.4 * near),
        ] {
            dot(c, x + dx, y + dy, star.color, v * part);
        }
    }
    let long = (x - tx).hypot(y - ty);
    let steps = long.ceil().clamp(1.0, 400.0) as i32;
    for i in 0..=steps {
        let k = f64::from(i) / f64::from(steps);
        let v = bright * (1.0 - k) * (1.0 - k);
        let (px, py) = (x + (tx - x) * k, y + (ty - y) * k);
        dot(c, px, py, star.color, v);
        if near > 0.6 {
            dot(c, px, py + 1.0, star.color, v * (near - 0.6) * 2.5); // close: wider
        }
    }
    if near > 0.72 {
        // close ones are larger, and their head is white
        let v = bright * (near - 0.72) / 0.28;
        for (dx, dy) in [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            dot(c, x + dx, y + dy, WHITE, v);
        }
    }
}

/// Light on the 4 pixels around it, on top of what is there: no jumps from pixel to pixel.
fn dot(c: &mut Canvas, x: f64, y: f64, color: Color, bright: f64) {
    let (left, top) = (x.floor(), y.floor());
    if left < -1.0 || top < -1.0 || left > W as f64 || top > H as f64 {
        return;
    }
    let (fx, fy) = (x - left, y - top);
    for (dx, dy, part) in [
        (0, 0, (1.0 - fx) * (1.0 - fy)),
        (1, 0, fx * (1.0 - fy)),
        (0, 1, (1.0 - fx) * fy),
        (1, 1, fx * fy),
    ] {
        let (px, py) = (left as i32 + dx, top as i32 + dy);
        if part * bright < 0.004 {
            continue;
        }
        let old = c.get(px, py);
        let add = |old: u8, new: f64| (f64::from(old) + new * part * bright).min(255.0) as u8;
        let new = Rgba {
            r: add(old.r, color[0]),
            g: add(old.g, color[1]),
            b: add(old.b, color[2]),
            a: 255,
        };
        c.set(px, py, new);
    }
}

/// In the middle of the screen, 4 times as large, with round corners in place of steps.
fn letters(text: &str) -> Vec<f32> {
    let mut all = vec![0.0; FRAME_W * FRAME_H];
    let (w, h) = (7 * text.len(), 13);
    let mut c = Canvas::new(w, h);
    draw_basic(&mut c, 0, 0, 1, text, solid(WHITE));
    let small: Vec<bool> = c.pixels().iter().map(|p| p.a > 0).collect();
    let large = twice(&twice(&small, w), w * 2);
    let wide = w * SCALE as usize;
    // the last letter has a free column behind it
    let left = (W - wide as i32 + SCALE) / 2;
    let top = (H - h as i32 * SCALE) / 2 - 6;
    for (i, _) in large.iter().enumerate().filter(|(_, on)| **on) {
        let (x, y) = (left + (i % wide) as i32, top + (i / wide) as i32);
        if (0..W).contains(&x) && (0..H).contains(&y) {
            all[y as usize * FRAME_W + x as usize] = 1.0;
        }
    }
    all
}

/// Scale2x: twice as large, a corner between two set pixels is filled.
fn twice(from: &[bool], w: usize) -> Vec<bool> {
    let h = from.len().checked_div(w).unwrap_or(0);
    let at = |x: Option<usize>, y: Option<usize>| match (x, y) {
        (Some(x), Some(y)) if x < w && y < h => from[y * w + x],
        _ => false,
    };
    let mut to = vec![false; from.len() * 4];
    for y in 0..h {
        for x in 0..w {
            let me = from[y * w + x];
            let up = at(Some(x), y.checked_sub(1));
            let down = at(Some(x), Some(y + 1));
            let left = at(x.checked_sub(1), Some(y));
            let right = at(Some(x + 1), Some(y));
            let round = up != down && left != right;
            let pick = |a: bool, b: bool| if round && a == b { a } else { me };
            let row = y * 2 * w * 2 + x * 2;
            to[row] = pick(left, up);
            to[row + 1] = pick(up, right);
            to[row + w * 2] = pick(left, down);
            to[row + w * 2 + 1] = pick(down, right);
        }
    }
    to
}

/// Mean of GLOW pixels to each side, first along the rows, then down.
fn blurred(from: &[f32]) -> Vec<f32> {
    let line = |from: &[f32], to: &mut [f32], start: usize, step: usize, n: usize| {
        let get = |i: usize| from[start + i * step];
        let mut sum: f32 = (0..GLOW.min(n)).map(get).sum();
        for i in 0..n {
            if i + GLOW < n {
                sum += get(i + GLOW);
            }
            if i > GLOW {
                sum -= get(i - GLOW - 1);
            }
            to[start + i * step] = sum.max(0.0) / (2 * GLOW + 1) as f32;
        }
    };
    let (mut across, mut down) = (vec![0.0; from.len()], vec![0.0; from.len()]);
    for y in 0..FRAME_H {
        line(from, &mut across, y * FRAME_W, 1, FRAME_W);
    }
    for x in 0..FRAME_W {
        line(&across, &mut down, x, FRAME_W, FRAME_H);
    }
    down
}

fn solid([r, g, b]: Color) -> Rgba {
    Rgba {
        r: r as u8,
        g: g as u8,
        b: b as u8,
        a: 255,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(times: &[f64]) -> Canvas {
        let mut splash = Splash::new("Hello!", "1.2.3");
        let mut c = Canvas::new(FRAME_W, FRAME_H);
        for ms in times {
            splash.draw(&mut c, *ms);
        }
        c
    }

    fn lit(c: &Canvas) -> usize {
        let on = |p: &&Rgba| p.r.max(p.g).max(p.b) > 40;
        c.pixels().iter().filter(on).count()
    }

    #[test]
    fn black_to_black() {
        assert_eq!(lit(&at(&[0.0])), 0);
        assert!(lit(&at(&[0.0, 400.0])) > 500, "no stars");
        for late in [TIME_MS, TIME_MS + 5000.0] {
            let c = at(&[0.0, 1000.0, late]);
            assert!(c.pixels().iter().all(|p| (p.r, p.g, p.b) == (0, 0, 0)));
        }
    }

    /// Each pixel of the letters, over any star.
    /// They stand still, get brighter, and fly off from there: no black and no jump between.
    #[test]
    fn waiting_stars() {
        let sum = |c: &Canvas| -> u64 {
            let all = |p: &Rgba| u64::from(p.r) + u64::from(p.g) + u64::from(p.b);
            c.pixels().iter().map(all).sum()
        };
        let (mut s, mut c) = (Splash::new("Hello", "1"), Canvas::new(FRAME_W, FRAME_H));
        s.wait(&mut c);
        let first = sum(&c);
        assert!(first > 0, "black");
        let mut before = first;
        for i in 0..100 {
            s.wait(&mut c);
            let now = sum(&c);
            assert!(
                now >= before && now - before < first / 8,
                "picture {i}: {before}, {now}"
            );
            before = now;
        }
        assert!(before * 10 > first * 14);
        let still = c.pixels().to_vec();
        s.wait(&mut c);
        assert!(c.pixels() == still, "they moved");
        s.draw(&mut c, 0.0);
        assert!(c.pixels() == still, "a jump at the start");
        s.draw(&mut c, 16.0);
        assert!(sum(&c).abs_diff(before) < before / 10);
        s.again();
        s.wait(&mut c);
        assert!(sum(&c) < before);
    }

    #[test]
    fn the_text_can_be_read() {
        let (c, text) = (at(&[0.0, 500.0, 1500.0]), letters("Hello!"));
        let on = || text.iter().zip(c.pixels()).filter(|(t, _)| **t > 0.5);
        assert!(on().count() > 1000);
        assert!(on().all(|(_, p)| p.r > 240 && p.g > 240));
        // not before it opens
        let early = at(&[0.0, 550.0]);
        let there = text.iter().zip(early.pixels());
        let white = there.filter(|(t, p)| **t > 0.5 && p.r > 240 && p.g > 240);
        assert!(white.count() < 100);
    }

    /// A slow computer leaves pictures out, and the stars are where they would be.
    #[test]
    fn late_pictures_change_no_speed() {
        let flown = |step: usize| {
            let mut splash = Splash::new("", "");
            let mut c = Canvas::new(FRAME_W, FRAME_H);
            // one that does not come past us: it would start again somewhere else
            splash.stars = vec![Star {
                x: 0.5,
                y: 0.5,
                z: 50.0,
                color: WHITE,
            }];
            for ms in (0..=2000).step_by(step) {
                splash.draw(&mut c, ms as f64);
            }
            50.0 - splash.stars[0].z
        };
        assert!(flown(10) > 0.5);
        assert!((flown(10) - flown(400)).abs() < 1e-9);
    }

    /// No text, a text that is too long, no version: no panic.
    #[test]
    fn odd_texts() {
        for text in ["", "x", &"long ".repeat(60)] {
            let mut splash = Splash::new(text, "");
            let mut c = Canvas::new(FRAME_W, FRAME_H);
            splash.draw(&mut c, 0.0);
            splash.draw(&mut c, 1500.0);
        }
    }
}
