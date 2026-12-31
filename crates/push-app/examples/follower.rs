//! Shows the chord that another add-on plays, on the card in Home too: a thread of its own hears all of them, and wakes
//! the loop. See docs/harmony-sync.md.

use push_app::harmony::{Follower, name};
use push_app::{App, Config, News, Out, Wake, run};
use push_draw::{FRAME_H, FRAME_W, Rgba, text};
use push_midi::{Event, Got, Names, Stop, listen_all, wait_settled};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const CONFIG: Config = Config {
    id: "follower", // as in hack.json, which has "surface": { "label": "FOLLOW", "color": "sky" }
    name: "Follower",
    version: env!("CARGO_PKG_VERSION"),
    pass: &[],
    pads_to_live: false,
    region: None,
};
const GREY: fn(u8) -> Rgba = |v| Rgba {
    r: v,
    g: v,
    b: v,
    a: 255,
};

struct Show {
    /// The listener writes, the loop reads.
    follower: Arc<Mutex<Follower>>,
    /// The clock of both.
    start: Instant,
    chord: String,
}

impl App for Show {
    fn start(&mut self, wake: Wake) {
        let (follower, start, w) = (self.follower.clone(), self.start, wake.clone());
        thread::spawn(move || {
            let settled = wait_settled(); // not before 30 s after power on
            let Ok(stop) = Stop::new() else { return };
            let me = Names {
                client: Some(CONFIG.name),
                port: "Follower Sync",
            };
            // an add-on that also sends leaves its own port out here
            let wanted = |port: &str| port.ends_with(" Harmony");
            listen_all(&settled, me, wanted, &stop, |got| {
                let mut f = follower.lock().unwrap_or_else(PoisonError::into_inner);
                f.got(&got, start.elapsed());
                drop(f);
                if matches!(got, Got::Event(Event::SysEx { .. })) {
                    w.wake();
                }
            });
        });
        // a sender that is gone says nothing, and an announced chord comes later. An instrument asks at each of its steps
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(250));
                wake.wake();
            }
        });
    }

    fn on(&mut self, news: News, _now: Duration, out: &mut Out) {
        match news {
            News::Focus { .. } => {}
            News::Woken => {
                let mut f = self.follower.lock().unwrap_or_else(PoisonError::into_inner);
                let chord = f
                    .now(self.start.elapsed())
                    .and_then(|(_, h)| Some(name(h.root?, h.chord, h.bass)))
                    .unwrap_or_else(|| "-".into());
                drop(f);
                if chord == self.chord {
                    return;
                }
                eprintln!("chord: {chord}");
                self.chord = chord;
                out.card(["CHORD".into(), self.chord.clone()]); // also while the screen is not ours
            }
            _ => return,
        }
        out.frame(|c| {
            c.fill(0, 0, FRAME_W as i32, FRAME_H as i32, GREY(0));
            text::draw_scaled(c, 40, 100, 4, &self.chord, GREY(255));
        });
    }
}

fn main() {
    run(CONFIG, |_| Show {
        follower: Arc::default(),
        start: Instant::now(),
        chord: String::new(),
    });
}
