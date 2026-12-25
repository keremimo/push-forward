//! Pictures of Push's own browser, 13 pixels high. Scaled as Go's image/draw does it.

use super::super::display_http::decode_png;
use super::super::{Push, lock};
use push_draw::{Canvas, Rgba};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const HIGH: usize = 13;

/// None: there is no such file.
#[derive(Default)]
pub struct Icons(Mutex<HashMap<&'static str, Option<Arc<Canvas>>>>);

impl Push {
    /// Small files on the disk of the system, each read once.
    pub(super) fn icon(&self, name: &'static str) -> Option<Arc<Canvas>> {
        let mut all = lock(&self.list.icons.0);
        let load = || {
            let data = std::fs::read(self.at.icons.join(name)).ok()?;
            Some(Arc::new(small(&decode_png(&data).ok()?)))
        };
        all.entry(name).or_insert_with(load).clone()
    }
}

/// For each place in the new picture: the old ones, how much of each, and 1 / their sum.
type Shares = Vec<(Vec<(usize, f64)>, f64)>;

fn shares(new: usize, old: usize) -> Shares {
    let scale = old as f64 / new as f64;
    let (half, narrow) = if scale > 1.0 {
        (scale, 1.0 / scale)
    } else {
        (1.0, 1.0)
    };
    let one = |x: usize| {
        let center = (x as f64 + 0.5) * scale - 0.5;
        let from = (center - half).floor().max(0.0) as usize;
        let to = ((center + half).ceil() as usize).min(old);
        let all: Vec<_> = (from..to)
            .map(|i| (i, 1.0 - ((center - i as f64) * narrow).abs()))
            .filter(|(_, share)| *share > 0.0)
            .collect();
        let sum: f64 = all.iter().map(|(_, share)| share).sum();
        (all, 1.0 / sum)
    };
    (0..new).map(one).collect()
}

pub fn small(from: &Canvas) -> Canvas {
    let (w, h) = (from.width(), from.height());
    if h == 0 {
        return Canvas::new(0, 0);
    }
    let mut out = Canvas::new(w * HIGH / h, HIGH);
    let wide = out.width();
    let mut rows = Vec::with_capacity(wide * h);
    for row in from.pixels().chunks_exact(w.max(1)) {
        for (all, over) in shares(wide, w) {
            let mut sum = [0.0; 4];
            for (i, share) in all {
                let Rgba { r, g, b, a } = row[i];
                let a = u32::from(a) * 0x101;
                let dim = |c: u8| u32::from(c) * a / 0xff;
                for (s, c) in sum.iter_mut().zip([dim(r), dim(g), dim(b), a]) {
                    *s += f64::from(c) * share;
                }
            }
            rows.push(sum.map(|s| s * (over / 65535.0)));
        }
    }
    for (y, (all, over)) in shares(HIGH, h).into_iter().enumerate() {
        for x in 0..wide {
            let mut sum = [0.0; 4];
            for (i, share) in &all {
                for (s, c) in sum.iter_mut().zip(rows[i * wide + x]) {
                    *s += c * share;
                }
            }
            let a = sum[3];
            let whole =
                |s: f64| ((65535.0 * (s.min(a) * over) + 0.5) as i32).clamp(0, 0xffff) as u32;
            let a = whole(a);
            // back to colours without alpha
            let color = |s: f64| match a {
                0 => 0,
                a => ((whole(s) * 0xffff / a) >> 8) as u8,
            };
            let [r, g, b, _] = sum;
            let pixel = Rgba {
                r: color(r),
                g: color(g),
                b: color(b),
                a: (a >> 8) as u8,
            };
            out.set(x as i32, y as i32, pixel);
        }
    }
    out
}
