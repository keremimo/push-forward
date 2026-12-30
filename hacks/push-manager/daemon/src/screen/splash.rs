//! The splash at power on: between the boot logo and Live's screen. When it comes and when it goes; what it
//! looks like: stars.rs.
//!
//! The hook leaves the screen alone for its first 8 s. The mode SPLASH is the one way in, and works only in its
//! first 12 s.
//!
//! The panel gets a picture only when Push3 sends one, and we change what is in it. So Push3's rhythm is ours.

use super::stars::{Splash, TIME_MS};
use super::{LIVE, Push, SPLASH, log};
use crate::brand;
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, encode, new_frame};
use push_screen::Mirror;
use std::sync::atomic::Ordering;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Our start is at 5 s. Later than this it is no power on, but an update or a crash of ours.
const POWER_ON: f64 = 60.0;
/// Push3 opens the screen 13 s after power on. It has not come by then: no splash.
const WAIT: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(10);
/// While pictures come.
const LOOK_SOON: Duration = Duration::from_millis(1);
/// Push3 sends 60 pictures a second, 19 ms apart at most. While it loads it can stop for a moment, and stars
/// that fly would stop too.
const EVEN: Duration = Duration::from_millis(30);
/// So long without such a stop: it has loaded.
const CALM: Duration = Duration::from_millis(500);
/// From the start of the hook. Later we begin all the same: it gives the screen back after 12 s, or 11, as it
/// counts whole seconds.
const LATEST: Duration = Duration::from_millis(8000);

/// Not after a restart of Live or of ours: somebody can be in the middle of a song.
pub fn wanted(p: &Push) -> bool {
    let up = std::fs::read_to_string(p.at.proc.join("uptime")).unwrap_or_default();
    let up = up.split_whitespace().next().and_then(|s| s.parse().ok());
    let young = up.is_some_and(|up: f64| (0.0..POWER_ON).contains(&up));
    young && !p.app.quiet() && !p.app.hello.again && !brand::SPLASH.is_empty()
}

pub fn at_power_on(p: &Push) {
    play(p, WAIT, LATEST);
}

fn play(p: &Push, wait: Duration, latest: Duration) {
    let mut show = Show {
        splash: Splash::new(brand::SPLASH, &p.app.hello.version),
        canvas: Canvas::new(FRAME_W, FRAME_H),
        frame: new_frame(),
    };
    let mut beat = Beat::new(Mirror::at(&p.at.display.join("mirror")));
    if let Err(why) = push3_is_ready(p, &mut show, &mut beat, wait, latest) {
        p.screen.swap_mode(SPLASH, LIVE);
        return log!("splash: {why}, left out");
    }
    let (waited, worst) = (beat.first.elapsed(), beat.longest);
    beat.longest = Duration::ZERO;
    let start = Instant::now();
    let mut pictures = 0;
    loop {
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        // not the mode of ours: somebody else has the screen now, or Push3 has started again
        if ms >= TIME_MS || others(p) || p.screen.mode() != SPLASH {
            break;
        }
        if !show.put(p, |splash, canvas| splash.draw(canvas, ms)) {
            break;
        }
        pictures += 1;
        // one picture of ours for each of Push3
        let drawn = Instant::now();
        while !beat.look() && drawn.elapsed() < EVEN {
            sleep(LOOK_SOON);
        }
    }
    p.screen.swap_mode(SPLASH, LIVE);
    log!(
        "splash: {pictures} pictures in {:.1} s, {} ms between two at most. Before: {:.1} s, {} ms",
        start.elapsed().as_secs_f64(),
        beat.longest.as_millis(),
        waited.as_secs_f64(),
        worst.as_millis()
    );
}

struct Show {
    splash: Splash,
    canvas: Canvas,
    frame: Box<Frame>,
}

impl Show {
    fn put(&mut self, p: &Push, draw: impl FnOnce(&mut Splash, &mut Canvas)) -> bool {
        draw(&mut self.splash, &mut self.canvas);
        encode(&self.canvas, &mut self.frame);
        p.write(&self.frame).is_ok()
    }
}

/// The pictures that Push3 sends to the screen.
struct Beat {
    mirror: Mirror,
    seq: u32,
    sent: u32,
    first: Instant,
    last: Instant,
    /// Since then no stop.
    calm: Instant,
    longest: Duration,
}

impl Beat {
    fn new(mirror: Mirror) -> Beat {
        let now = Instant::now();
        Beat {
            seq: mirror.seq(),
            mirror,
            sent: 0,
            first: now,
            last: now,
            calm: now,
            longest: Duration::ZERO,
        }
    }

    /// Push3 has started: from the beginning.
    fn again(&mut self) {
        (self.seq, self.sent, self.longest) = (self.mirror.seq(), 0, Duration::ZERO);
    }

    /// Is there a new one?
    fn look(&mut self) -> bool {
        let seq = self.mirror.seq();
        if seq == self.seq {
            return false;
        }
        let now = Instant::now();
        (self.seq, self.sent) = (seq, self.sent + 1);
        // a hook that starts can count one up that the last one left half done
        if self.sent <= 2 {
            (self.first, self.calm) = (now, now);
        } else {
            let gap = now - self.last;
            self.longest = self.longest.max(gap);
            if gap > EVEN {
                self.calm = now;
            }
        }
        self.last = now;
        true
    }

    fn even(&self) -> bool {
        self.sent > 2 && self.last - self.calm >= CALM
    }
}

fn others(p: &Push) -> bool {
    p.osd.shown.load(Ordering::SeqCst) || p.list.active() || !p.surface_outside() || p.app.quiet()
}

/// Takes the screen before Push3 has it, so that Live's never shows, and waits until pictures go to it evenly.
/// Until then: still stars, from Push3's first picture on.
///
/// Push3 can start twice at power on, the first one finds no Push. At each start the hook sets the mode back.
fn push3_is_ready(
    p: &Push,
    show: &mut Show,
    beat: &mut Beat,
    wait: Duration,
    latest: Duration,
) -> Result<(), &'static str> {
    let begin = Instant::now();
    let mut hook = begin;
    while begin.elapsed() < wait {
        if others(p) {
            return Err("somebody else has the screen");
        }
        p.ensure_screen();
        beat.mirror.ensure();
        // without the mirror we never know, and the screen would stay black
        if beat.mirror.connected() && p.screen.connected() {
            if p.screen.swap_mode(LIVE, SPLASH) {
                hook = Instant::now();
                beat.again();
                show.splash.again();
                show.put(p, Splash::wait);
            } else if p.screen.mode() != SPLASH {
                return Err("somebody else has the screen");
            }
            if beat.look() {
                show.put(p, Splash::wait);
            }
            if beat.even() || beat.sent >= 2 && hook.elapsed() >= latest {
                return Ok(());
            }
        }
        sleep(if beat.sent == 0 { LOOK } else { LOOK_SOON });
    }
    Err("the Push app sends no pictures")
}

#[cfg(test)]
#[path = "splash_tests.rs"]
mod tests;
