//! Messages over whatever is on the screen: text for a moment, and the PIN of the web page. One at a time.
//! After it, the screen is as before.

use super::{LIVE, OURS, Push, lock, log};
use push_draw::text::draw_basic;
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, Rgba, encode, new_frame};
use std::sync::atomic::{AtomicBool, Ordering};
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
    PinAway(#[allow(dead_code)] Option<Sender<()>>),
}

pub struct Osd {
    send: Mutex<Sender<Wish>>,
    wishes: Mutex<Option<Receiver<Wish>>>,
    /// A message is there.
    pub shown: AtomicBool,
    /// While the PIN is there: the picture below it. What others draw goes here. Take no other lock of the
    /// surface or the list with it: they draw with theirs held.
    pub under: Mutex<Option<Box<Frame>>>,
}

impl Osd {
    pub fn new() -> Osd {
        let (send, wishes) = channel();
        Osd {
            send: Mutex::new(send),
            wishes: Mutex::new(Some(wishes)),
            shown: AtomicBool::new(false),
            under: Mutex::default(),
        }
    }

    pub fn show(&self, lines: Vec<Line>, time: Duration, pin: Option<Away>) {
        let _ = lock(&self.send).send(Wish::Show { lines, time, pin });
    }

    /// Comes back when it is away, or after a moment.
    pub fn pin_away(&self) {
        let (done, wait) = channel();
        if lock(&self.send).send(Wish::PinAway(Some(done))).is_ok() {
            let _ = wait.recv_timeout(Duration::from_millis(250));
        }
    }

    /// The same without waiting. After each `show` before it.
    pub fn pin_away_soon(&self) {
        let _ = lock(&self.send).send(Wish::PinAway(None));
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
    /// The list, Home or an app had the screen: `mode` is theirs.
    ours: bool,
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
                // Live or a hack can take the screen from the PIN, and a new hook starts with an empty one
                let most = if now.pin.is_some() { 1 } else { 3600 };
                wishes.recv_timeout(left.min(Duration::from_secs(most)))
            }
        };
        match wish {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => match shown.take() {
                Some((now, before)) if Instant::now() >= now.until => over(p, now, before),
                Some((now, before)) => {
                    if let Some((_, frame)) = &now.pin {
                        let under = lock(&p.osd.under);
                        let done = p.put(frame);
                        drop(under);
                        if done.is_ok() && p.mode() != OURS {
                            let _ = p.set_mode(OURS);
                        }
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
                let first = old.is_none();
                let (old, mut before) = match old {
                    Some((old, before)) => (Some(old), before),
                    None => {
                        let ours = owned(p);
                        let mode = p.mode();
                        let frame = new_frame(); // read below
                        (None, Before { mode, ours, frame })
                    }
                };
                p.osd.shown.store(true, Ordering::SeqCst);
                let mut frame = new_frame();
                encode(&picture(&lines), &mut frame);
                let done = {
                    let mut under = lock(&p.osd.under);
                    if first {
                        let _ = p.screen.read(&mut before.frame);
                    } else if let Some(newer) = under.take() {
                        before.frame = newer;
                    }
                    *under = pin.is_some().then(|| before.frame.clone());
                    p.put(&frame)
                };
                if let Err(e) = done.and_then(|_| p.set_mode(OURS)) {
                    log!("osd: {e}");
                    match old {
                        Some(old) => over(p, old, before),
                        None => {
                            *lock(&p.osd.under) = None;
                            p.osd.shown.store(false, Ordering::SeqCst);
                        }
                    }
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
                // `old` drops here: this one is over it
            }
        }
    }
}

/// The list, a plugin's window, Home or an app has the screen.
fn owned(p: &Push) -> bool {
    p.list.active() || !p.surface_outside()
}

fn over(p: &Push, now: Shown, before: Before) {
    p.osd.shown.store(false, Ordering::SeqCst);
    {
        let mut under = lock(&p.osd.under);
        let frame = under.take().unwrap_or(before.frame);
        if now.pin.is_some() {
            // also out of our own picture: that is /api/display/screenshot
            let done = p.put(&frame);
            if let Err(e) = done {
                log!("osd: PIN: {e}");
            }
        }
    }
    // others can have come and gone meanwhile
    let mode = match owned(p) {
        true => OURS,
        false if before.ours || before.mode > OURS => LIVE,
        false => before.mode, // Live, or an old hack
    };
    if let Err(e) = p.set_mode(mode) {
        log!("osd: restore mode: {e}");
    }
    // Home draws only when something changes. The list draws all the time, an app when it likes
    p.surface_soon(|s, io| s.redraw(io));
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

#[cfg(test)]
mod tests {
    use super::super::tests::push_with;
    use super::*;
    use crate::tests::go::until;

    fn push() -> (Arc<Push>, crate::tests::part::Part) {
        let (p, part) = push_with(Box::new(super::super::tests::Nobody), |hello| {
            hello["again"] = true.into(); // no start picture by itself
        });
        let mut all = vec![0u8; 2 * new_frame().len() + 4096];
        all[..4].copy_from_slice(&0x5055_5348u32.to_le_bytes());
        std::fs::write(p.at.display.join("framebuf"), all).unwrap();
        for run in [run, |p: &Arc<Push>| p.run_surface()] {
            let p = p.clone();
            std::thread::spawn(move || run(&p));
        }
        assert_eq!(p.mode(), LIVE);
        (p, part)
    }

    fn pin(p: &Push) -> tokio::sync::oneshot::Receiver<()> {
        let (send, away) = tokio::sync::oneshot::channel();
        let lines = vec![("1234".into(), 4)];
        p.osd.show(lines, Duration::from_secs(60), Some(send));
        until("the PIN", || p.osd.shown.load(Ordering::SeqCst));
        until("our screen", || p.mode() == OURS);
        // `shown` comes first. This lock is held while the picture is drawn
        until("its picture", || lock(&p.osd.under).is_some());
        away
    }

    fn now(p: &Push) -> Box<Frame> {
        let mut frame = new_frame();
        p.screen.read(&mut frame);
        frame
    }

    /// Home had the screen, and the player went back to Live under the PIN.
    #[test]
    fn live_comes_back_when_home_has_gone() {
        let (p, _part) = push();
        p.with_surface(|s, io| s.gesture(io, 1));
        assert!(!p.surface_outside() && p.mode() == OURS);
        let away = pin(&p);
        p.with_surface(|s, io| s.power_press(io));
        until("the PIN is back on top", || p.mode() == OURS);
        p.osd.pin_away();
        assert_eq!(p.mode(), LIVE);
        assert!(away.blocking_recv().is_err());
    }

    /// Live had it, and Home came under the PIN: its picture, not the old one.
    #[test]
    fn home_comes_back_when_it_came_meanwhile() {
        let (p, _part) = push();
        let _away = pin(&p);
        let covered = now(&p);
        p.with_surface(|s, io| s.gesture(io, 1));
        let home = lock(&p.osd.under).clone().unwrap();
        assert!(home != covered && now(&p) == covered);
        p.osd.pin_away();
        until("Home", || now(&p) == home);
        assert_eq!(p.mode(), OURS);
    }

    /// The list and apps draw many times a second: the PIN stays, and their last picture comes after it.
    #[test]
    fn nobody_draws_over_the_pin() {
        let (p, _part) = push();
        p.set_mode(OURS).unwrap(); // the list has the screen
        let _away = pin(&p);
        let covered = now(&p);
        let mut other = new_frame();
        for i in 0..20 {
            other.fill(i);
            p.write(&other).unwrap();
            assert!(now(&p) == covered, "picture {i} is over the PIN");
        }
        p.osd.pin_away();
        assert!(now(&p) == other);
        other.fill(99);
        p.write(&other).unwrap();
        assert!(now(&p) == other);
    }

    /// Who asked hears if it was shown: the picture at power on and old hacks keep the screen.
    #[test]
    fn a_message_says_if_it_is_shown() {
        let (p, _part) = push();
        assert!(p.say(&["A", "b"], Duration::from_millis(50)));
        until("the message", || p.osd.shown.load(Ordering::SeqCst));
        until("Live again", || {
            !p.osd.shown.load(Ordering::SeqCst) && p.mode() == LIVE
        });
        p.set_mode(super::super::SPLASH).unwrap();
        assert!(!p.say(&["A", "b"], Duration::from_millis(50)));
    }

    /// Gone again before anybody saw it, and never the other way round.
    #[test]
    fn show_and_away_in_order() {
        let (p, _part) = push();
        for _ in 0..50 {
            let lines = vec![crate::link::Line::from(("1234".to_string(), 4))];
            p.show_pin(lines, 60).unwrap();
            p.show_pin(Vec::new(), 0).unwrap();
        }
        // `pin_away` waits only a moment, a busy computer needs longer for all of them
        let (done, wait) = channel();
        lock(&p.osd.send).send(Wish::PinAway(Some(done))).unwrap();
        let ended = wait.recv_timeout(Duration::from_secs(20));
        assert_eq!(ended, Err(RecvTimeoutError::Disconnected));
        assert!(p.mode() == LIVE && !p.osd.shown.load(Ordering::SeqCst));
    }
}
