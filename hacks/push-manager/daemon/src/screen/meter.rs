//! What Home says about the Push: how full Live is, the heat, the battery. Read only while Home is open.

use super::home::Load;
use super::surface::Owner;
use super::{Push, live, lock};
use crate::script::Usage;
use crate::system::temperature;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_secs(1);
/// Live answers in its next tick, 0.1 s. Not while it loads a Set.
const ASK: Duration = Duration::from_millis(700);
/// So often without an answer, before the number goes.
const MISSES: u32 = 3;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Seen {
    pub load: Option<Load>,
    /// Lines of the card SYSTEM. "": its usual ones.
    pub card: [String; 2],
}

#[derive(Default)]
pub struct Meter {
    pub seen: Mutex<Seen>,
    misses: Mutex<u32>,
}

pub fn run(p: &Arc<Push>) {
    loop {
        thread::sleep(LOOK);
        step(p);
    }
}

/// true: there was something new.
pub(super) fn step(p: &Arc<Push>) -> bool {
    // a picture of Home now would be over the message
    let home = || p.surface().owner().0 == Owner::Home && !p.osd.shown.load(Ordering::SeqCst);
    if !home() {
        return false;
    }
    let usage = live::call(p.at.bridge, "usage", "get", json!({}), ASK);
    let load = usage.ok().and_then(|data| Usage::read(&data)).map(|u| {
        let percent = |n: f64| n.round() as u8; // 0 to 255, also for what is no number
        Load {
            average: percent(u.average),
            peak: percent(u.peak),
        }
    });
    let battery = p.power.latest(Instant::now()).map(|b| b.level);
    let card = card(temperature(Path::new("/sys")), battery);
    let new = {
        let mut misses = lock(&p.meter.misses);
        *misses = if load.is_some() { 0 } else { *misses + 1 };
        let mut seen = lock(&p.meter.seen);
        let load = load.or(seen.load.filter(|_| *misses < MISSES));
        let now = Seen { load, card };
        let new = *seen != now;
        *seen = now;
        new
    };
    // it can have gone while Live thought
    if new && home() {
        p.surface_soon(|s, io| s.redraw(io));
    }
    new
}

pub(super) fn card(heat: Option<i64>, battery: Option<u8>) -> [String; 2] {
    let heat = heat.map(|n| format!("{n} C"));
    let battery = battery.map(|n| format!("BATTERY {n}%"));
    let mut lines = heat.into_iter().chain(battery);
    [(); 2].map(|_| lines.next().unwrap_or_default())
}
