//! The smallest add-on: the wheel counts, the pads light up in the colour of the number. See docs/adding-a-hack.md.

use push_app::{App, Config, Light, News, Out, run};
use push_draw::{FRAME_H, FRAME_W, Rgba, text};
use push_midi::buttons as b;
use std::time::Duration;

const CONFIG: Config = Config {
    id: "smallest", // as in hack.json, which has "surface": { "label": "SMALL", "color": "sky" }
    name: "Smallest",
    version: env!("CARGO_PKG_VERSION"),
    pass: &[b::CC_VOLUME, b::CC_VOLUME_PRESS, b::CC_PLAY],
    pads_to_live: false,
    region: None,
};
const BLACK: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};
const WHITE: Rgba = Rgba {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};

struct Counter(u8);

impl App for Counter {
    fn on(&mut self, news: News, _now: Duration, out: &mut Out) {
        match news {
            News::Focus { .. } | News::Push => {} // draw all, light all
            News::Control {
                cc: b::CC_JOG_WHEEL,
                value,
            } => {
                let n = (i32::from(self.0) + b::decode_rel(value)).clamp(0, 122) as u8;
                if n == self.0 {
                    return; // nothing new to show
                }
                self.0 = n;
                out.save(n.into()); // there again after a restart
            }
            _ => return,
        }
        out.frame(|c| {
            c.fill(0, 0, FRAME_W as i32, FRAME_H as i32, BLACK);
            text::draw_scaled(c, 40, 100, 4, &format!("TURN THE WHEEL: {}", self.0), WHITE);
        });
        for note in b::PAD_NOTE_MIN..b::PAD_NOTE_MIN + 64 {
            out.light(Light::Pad {
                note,
                value: self.0,
            });
        }
    }
}

fn main() {
    run(CONFIG, |saved| {
        Counter(saved.as_u64().unwrap_or(0).min(122) as u8)
    });
}
