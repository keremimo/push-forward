//! "Push Hack loaded...": stars fly out from the middle, for 5 s after the start.

use super::{LIVE, OURS, Push, hook, log};
use push_draw::text::draw_basic;
use push_draw::{Canvas, FRAME_H, FRAME_W, Rgba, encode, new_frame};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const TEXT: &str = "Push Hack loaded...";
const COUNT: usize = 150;
const FRAME: Duration = Duration::from_millis(33);
const TIME: Duration = Duration::from_secs(5);
/// They get faster for so long.
const RAMP_MS: f64 = 500.0;
/// The version comes a bit later.
const VERSION_MS: f64 = 300.0;

const W: i32 = FRAME_W as i32;
const H: i32 = FRAME_H as i32;

/// Any numbers will do, but the same at each start.
struct Dice(u64);

impl Dice {
    /// 0 to 1.
    fn roll(&mut self) -> f64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn star(&mut self, z: f64) -> [f64; 3] {
        [self.roll() * 2.0 - 1.0, self.roll() * 2.0 - 1.0, z]
    }
}

pub struct Stars {
    dice: Dice,
    all: Vec<[f64; 3]>,
}

impl Stars {
    fn new() -> Stars {
        let mut dice = Dice(1);
        let star = |_| {
            let z = 0.05 + dice.roll() * 0.95;
            dice.star(z)
        };
        let all = (0..COUNT).map(star).collect();
        Stars { dice, all }
    }

    #[cfg(test)]
    pub fn of(all: Vec<[f64; 3]>) -> Stars {
        Stars { dice: Dice(1), all }
    }

    fn step(&mut self, ms: f64) {
        let k = (ms / RAMP_MS).min(1.0);
        let speed = 0.004 + 0.014 * k * k;
        for star in &mut self.all {
            star[2] -= speed;
            if star[2] <= 0.03 {
                *star = self.dice.star(1.0);
            }
        }
    }

    fn draw(&self, c: &mut Canvas) {
        for [x, y, z] in &self.all {
            let px = (f64::from(W) / 2.0 + x / z * f64::from(W) * 0.12 + 0.5) as i32;
            let py = (f64::from(H) / 2.0 + y / z * f64::from(H) * 0.5 + 0.5) as i32;
            let near = 1.0 - z;
            let size = if near > 0.8 {
                3
            } else if near > 0.5 {
                2
            } else {
                1
            };
            c.fill(
                px,
                py,
                size,
                size,
                gray(((0.25 + 0.75 * near) * 255.0) as u8),
            );
        }
    }
}

fn gray(v: u8) -> Rgba {
    Rgba {
        r: v,
        g: v,
        b: v,
        a: 255,
    }
}

/// In the middle, `top` is its first row.
fn center(c: &mut Canvas, s: &str, top: i32, scale: i32, col: Rgba) {
    let wide = 7 * s.chars().count() as i32 - 1;
    draw_basic(c, W / 2 - wide * scale / 2, top, scale, s, col);
}

pub fn draw(c: &mut Canvas, stars: &Stars, version: &str, ms: f64) {
    c.fill(0, 0, W, H, gray(0));
    stars.draw(c);
    let wide = 7 * TEXT.len() as i32 * 2;
    c.fill(W / 2 - wide / 2 - 18, 54, wide + 36, 52, gray(0));
    center(c, TEXT, 67, 2, gray(255));
    if !version.is_empty() && ms > VERSION_MS {
        center(c, &format!("v{version}"), 142, 1, gray(140));
    }
}

/// Once, when the hook is there. The first picture stands before the hook looks at us: else it shows the
/// old one.
pub fn at_start(p: &Arc<Push>) {
    p.osd.start.store(true, Ordering::SeqCst);
    play(p);
    p.osd.start.store(false, Ordering::SeqCst); // the mode first, see osd.rs
}

fn play(p: &Arc<Push>) {
    let others = || p.list.active() || !p.surface_outside() || p.osd.shown.load(Ordering::SeqCst);
    if !hook::wait_age(Duration::from_secs(1), Duration::from_secs(90)) {
        return log!("start picture: Push3 does not run, left out");
    }
    if others() || p.app.quiet() {
        return;
    }
    let version = &p.app.hello.version;
    let (mut canvas, mut frame) = (Canvas::new(FRAME_W, FRAME_H), new_frame());
    let mut stars = Stars::new();
    let mut show = |stars: &Stars, ms: f64| {
        draw(&mut canvas, stars, version, ms);
        encode(&canvas, &mut frame);
        p.write(&frame)
    };
    if let Err(e) = show(&stars, 0.0).and_then(|_| p.set_mode(OURS)) {
        return log!("start picture: {e}, left out");
    }
    hook::wait_age(hook::GRACE, hook::GRACE);
    let start = Instant::now();
    while start.elapsed() < TIME {
        // somebody else came: it is their screen now
        if others() {
            return;
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        if let Err(e) = show(&stars, ms) {
            log!("start picture: {e}");
            break;
        }
        stars.step(ms);
        sleep(FRAME);
    }
    p.screen.swap_mode(OURS, LIVE);
}
