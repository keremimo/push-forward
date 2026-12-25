//! Messages over whatever is on the screen: text for a moment, and the PIN of the web page. One at a time.
//! After it, the screen is as before.

use super::{LIVE, OURS, Push, lock, log};
use push_draw::text::draw_basic;
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, Rgba, encode, new_frame};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Text, and how large.
pub type Line = (String, i32);

/// Dropped when the PIN is no longer in the picture.
pub type Away = tokio::sync::oneshot::Sender<()>;

enum Wish {
    Show {
        lines: Vec<Line>,
        time: Duration,
        /// It is the PIN: stays on top.
        pin: Option<Away>,
    },
    /// Take the PIN away now. Dropped when done.
    PinAway(#[allow(dead_code)] Sender<()>),
}

pub struct Osd {
    send: Mutex<Sender<Wish>>,
    wishes: Mutex<Option<Receiver<Wish>>>,
}

impl Osd {
    pub fn new() -> Osd {
        let (send, wishes) = channel();
        Osd {
            send: Mutex::new(send),
            wishes: Mutex::new(Some(wishes)),
        }
    }

    pub fn show(&self, lines: Vec<Line>, time: Duration, pin: Option<Away>) {
        let _ = lock(&self.send).send(Wish::Show { lines, time, pin });
    }

    /// Comes back when it is away, or after a moment.
    pub fn pin_away(&self) {
        let (done, wait) = channel();
        if lock(&self.send).send(Wish::PinAway(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_millis(250));
        }
    }
}

/// What is on the screen now.
struct Shown {
    until: Instant,
    pin: Option<(Away, Box<Frame>)>,
}

/// What was there before the first of them.
struct Before {
    mode: u32,
    frame: Box<Frame>,
}

pub fn run(p: &Arc<Push>) {
    let Some(wishes) = lock(&p.osd.wishes).take() else {
        return;
    };
    let mut shown: Option<(Shown, Before)> = None;
    loop {
        let wish = match &shown {
            None => wishes.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some((now, _)) => {
                let left = now.until.saturating_duration_since(Instant::now());
                // Live or a hack can draw over the PIN
                let most = if now.pin.is_some() { 1 } else { 3600 };
                wishes.recv_timeout(left.min(Duration::from_secs(most)))
            }
        };
        match wish {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => match shown.take() {
                Some((now, before)) if Instant::now() >= now.until => over(p, now, before),
                Some((now, before)) => {
                    if let Some((_, frame)) = &now.pin
                        && p.write(frame).is_ok()
                        && p.mode() != OURS
                    {
                        let _ = p.set_mode(OURS);
                    }
                    shown = Some((now, before));
                }
                None => {}
            },
            Ok(Wish::PinAway(_done)) => {
                if let Some((now, before)) = shown.take_if(|(now, _)| now.pin.is_some()) {
                    over(p, now, before);
                }
            }
            Ok(Wish::Show { lines, time, pin }) => {
                let old = shown.take();
                let (_old, before) = match old {
                    Some((old, before)) => (Some(old), before),
                    None => {
                        let mut frame = new_frame();
                        let mode = p.mode();
                        let _ = p.screen.read(&mut frame);
                        (None, Before { mode, frame })
                    }
                };
                let mut frame = new_frame();
                encode(&picture(&lines), &mut frame);
                if let Err(e) = p.write(&frame).and_then(|_| p.set_mode(OURS)) {
                    log!("osd: {e}");
                    continue; // `pin` drops: it was never shown
                }
                if pin.is_some() {
                    log!("PIN shown");
                }
                let now = Shown {
                    until: Instant::now() + time,
                    pin: pin.map(|away| (away, frame)),
                };
                shown = Some((now, before));
                // `_old` drops here: this one is over it
            }
        }
    }
}

fn over(p: &Push, now: Shown, before: Before) {
    if now.pin.is_some() {
        // also out of our own picture: that is /api/display/screenshot
        let done = p.write(&before.frame);
        if let Err(e) = done {
            log!("osd: PIN: {e}");
        }
    }
    // the list or Home came meanwhile: they have the mode
    let mode = if p.list.active() || !p.surface_outside() {
        OURS
    } else {
        before.mode
    };
    let mode = if mode > OURS { LIVE } else { mode };
    if let Err(e) = p.set_mode(mode) {
        log!("osd: restore mode: {e}");
    }
}

const WHITE: Rgba = Rgba {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};
const GAP: i32 = 6;

/// All lines in the middle, on black.
pub fn picture(lines: &[Line]) -> Canvas {
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    let lines = || {
        lines
            .iter()
            .filter(|(s, scale)| !s.is_empty() && *scale > 0)
    };
    let high = lines().map(|(_, scale)| 13 * scale + GAP).sum::<i32>() - GAP;
    let mut y = (FRAME_H as i32 - high) / 2;
    for (s, scale) in lines() {
        // each letter is 7 wide, the last without the space behind it
        let wide = (7 * s.chars().count() as i32 - 1) * scale;
        draw_basic(&mut c, (FRAME_W as i32 - wide) / 2, y, *scale, s, WHITE);
        y += 13 * scale + GAP;
    }
    c
}
