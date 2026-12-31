//! Warnings before it is too late: battery, memory, disk, heat. A short message on the Push, once for each
//! cause, and once more when it gets worse. And how long the battery lasts.
//!
//! Each value is the room that is left: percent, MB, or degrees up to the limit of the processor.

use super::stats;
use crate::log;
use crate::web::App;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_secs(10);
/// So many in a row, before we say something.
const LOOKS: u8 = 3;
const TIME: Duration = Duration::from_secs(6);

/// The battery's speed is that of the last minutes, and of so many percent at least.
const LAST: Duration = Duration::from_secs(20 * 60);
const FELL: u32 = 3;
const ENOUGH: usize = FELL as usize + 1;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Battery,
    Memory,
    /// /dev/shm: the bridge of Windows plugins passes sound through it. Full, it can end Live.
    Shared,
    Disk,
    Heat,
}

/// The most urgent first. Room at which we speak, and speak again.
const RULES: [(Kind, i64, i64); 5] = [
    (Kind::Battery, 20, 10),
    (Kind::Shared, 300, 100),
    (Kind::Memory, 500, 250),
    (Kind::Disk, 2000, 500),
    (Kind::Heat, 5, 1), // not once in 190 hours of use
];

/// None: not known now.
#[derive(Clone, Copy, Default)]
struct Facts {
    /// 100 on a plug.
    battery: Option<i64>,
    memory: Option<i64>,
    shared: Option<i64>,
    disk: Option<i64>,
    heat: Option<i64>,
}

impl Facts {
    fn room(&self, kind: Kind) -> Option<i64> {
        match kind {
            Kind::Battery => self.battery,
            Kind::Memory => self.memory,
            Kind::Shared => self.shared,
            Kind::Disk => self.disk,
            Kind::Heat => self.heat,
        }
    }
}

#[derive(Default)]
struct Watch {
    /// For each rule: 0 nothing, 1 low, 2 worse.
    told: [u8; RULES.len()],
    looks: [u8; RULES.len()],
}

impl Watch {
    /// `say` gives false if nobody saw it: then it comes again. One message at a time.
    fn step(&mut self, facts: &Facts, say: impl FnOnce(Kind, i64) -> bool) {
        let mut due = None;
        for (i, (kind, low, worse)) in RULES.into_iter().enumerate() {
            let Some(room) = facts.room(kind) else {
                continue;
            };
            let level = u8::from(room <= low) + u8::from(room <= worse);
            if room >= 2 * low {
                self.told[i] = 0;
            }
            if level <= self.told[i] {
                self.looks[i] = 0;
                continue;
            }
            self.looks[i] = self.looks[i].saturating_add(1);
            if self.looks[i] >= LOOKS && due.is_none() {
                due = Some((i, kind, room, level));
            }
        }
        if let Some((i, kind, room, level)) = due
            && say(kind, room)
        {
            (self.told[i], self.looks[i]) = (level, 0);
        }
    }
}

fn words(kind: Kind, room: i64, minutes: Option<u32>) -> [String; 2] {
    let size = || match room {
        1000.. => format!("{}.{} GB LEFT", room / 1000, room % 1000 / 100),
        _ => format!("{room} MB LEFT"),
    };
    let (first, second) = match kind {
        Kind::Battery => {
            let first = format!("BATTERY {room} %");
            let second = match minutes {
                // no more exact than we know it
                Some(n) => {
                    let n = if n < 10 { n } else { n / 5 * 5 };
                    format!("About {n} minutes left. Save your Set.")
                }
                None => "Save your Set, and plug in the Push.".into(),
            };
            return [first, second];
        }
        Kind::Shared => (
            format!("PLUGIN MEMORY: {}", size()),
            "Save your Set now. Load no more Windows plugins.",
        ),
        Kind::Memory => (
            format!("MEMORY: {}", size()),
            "Save your Set. Remove plugins that you do not need.",
        ),
        Kind::Disk => (
            format!("DISK: {}", size()),
            "Delete what you do not need before you record.",
        ),
        Kind::Heat => (
            format!("THE PUSH IS HOT: {} C", 100 - room),
            "Give it air. At 100 C it gets slower.",
        ),
    };
    [first, second.into()]
}

/// How fast the battery falls, from the moments at which its number changed.
#[derive(Default)]
struct Drain {
    last: Option<u8>,
    steps: VecDeque<(Instant, u8)>,
}

impl Drain {
    /// Minutes that are left. `level`: None on a plug.
    fn hear(&mut self, now: Instant, level: Option<u8>) -> Option<u32> {
        let Some(level) = level else {
            *self = Drain::default();
            return None;
        };
        match self.last.replace(level) {
            Some(last) if level < last => self.steps.push_back((now, level)),
            Some(last) if level > last => self.steps.clear(),
            _ => {}
        }
        let old = |(t, _): &(Instant, u8)| now.duration_since(*t) > LAST;
        while self.steps.len() > ENOUGH && self.steps.front().is_some_and(old) {
            self.steps.pop_front();
        }
        let ((from, high), (to, low)) = (*self.steps.front()?, *self.steps.back()?);
        let fell = u32::from(high - low);
        if fell < FELL {
            return None;
        }
        let each = to.duration_since(from) / fell;
        let left = (each * u32::from(low)).saturating_sub(now.duration_since(to));
        Some((left.as_secs() / 60) as u32)
    }
}

pub fn begin(app: Arc<App>) {
    let run = move || {
        let (mut watch, mut drain) = (Watch::default(), Drain::default());
        while app.link.open() {
            look(&app, &mut watch, &mut drain);
            thread::sleep(LOOK);
        }
    };
    if let Err(e) = thread::Builder::new().name("health".into()).spawn(run) {
        log::line(&format!("health: {e}"));
    }
}

fn look(app: &App, watch: &mut Watch, drain: &mut Drain) {
    // without an answer of the Push for a moment, what we know of the battery stays
    if let Some((level, state)) = app.battery() {
        let level = (state == "Discharging").then_some(level);
        let left = drain.hear(Instant::now(), level);
        app.minutes_left.store(left.unwrap_or(0), Ordering::Relaxed);
    }
    let free = |path: &Path| Some((stats::disk(path).ok()?[1] >> 20) as i64);
    let facts = Facts {
        battery: app.battery().map(|(level, state)| match state {
            "Discharging" => level.into(),
            _ => 100,
        }),
        memory: stats::memory_free(Path::new("/proc")).map(|n| (n >> 20) as i64),
        shared: free(Path::new("/dev/shm")),
        disk: app.hello.roots.first().and_then(|root| free(root)),
        heat: stats::temperature(Path::new("/sys")).map(|heat| 100 - heat),
    };
    watch.step(&facts, |kind, room| {
        // its own messages are more urgent
        if app.quiet() || app.link.in_system_update() {
            return false;
        }
        let left = Some(app.minutes_left.load(Ordering::Relaxed)).filter(|n| *n > 0);
        let [first, second] = words(kind, room, left);
        let shown = app.say(&[&first, &second], TIME);
        if shown {
            log::line(&format!("health: {first}"));
        }
        shown
    });
}

#[cfg(test)]
mod tests;
