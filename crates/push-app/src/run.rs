//! The threads and the loop of an add-on: one thread for each side that can make us wait, one that does the work.

use crate::home::{self, Home};
use crate::http::Poster;
use crate::live::{self, LiveMsg};
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, encode, new_frame};
use push_midi::{Addr, Event, Got, Names, Source, Stop, kind};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const PUSH: &str = "Ableton Push 3 Live Port";
const TICK: Duration = Duration::from_millis(25);

/// Who the add-on is.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// As in `hack.json`.
    pub id: &'static str,
    /// The MIDI ports are called "NAME In" and "NAME Out".
    pub name: &'static str,
    /// What `-version` prints: `env!("CARGO_PKG_VERSION")`.
    pub version: &'static str,
    /// Controllers that stay with Live while the screen is ours, for example Volume.
    pub pass: &'static [u8],
}

/// The add-on itself. All of it runs in one thread: never wait in here.
pub trait App {
    /// `now`: since the start of the program.
    fn on(&mut self, news: News, now: Duration, out: &mut Out);
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// The screen, the buttons and the pads are ours. Draw all, and send all lights.
    Focus,
    /// They are not any more. Nothing is held.
    Blur,
    /// Push is there, or there again: it has forgotten its lights, and the end of a press can be lost. That it is
    /// gone is not said.
    Push,
    /// Each 25 ms, only while the screen is ours.
    Tick,
    Live(LiveMsg),
    /// A pad, or a finger on a knob. Only while the screen is ours. Let go: velocity 0.
    Note {
        note: u8,
        velocity: u8,
    },
    /// A button or a knob. Only while the screen is ours.
    Control {
        cc: u8,
        value: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Pad { note: u8, value: u8 },
    Button { cc: u8, value: u8 },
}

/// Where the add-on's answers go. Pictures and lights only while the screen is ours, else they are dropped.
pub struct Out<'a> {
    canvas: &'a mut Canvas,
    card: &'a mut Option<[String; 2]>,
    push: Option<Addr>,
    open: bool,
    to: &'a Sides,
    lamps: &'a dyn Fn(Addr, Light),
}

impl Out<'_> {
    /// Draws the next picture on the one before. If Push Manager is slow, only the newest is sent.
    pub fn frame(&mut self, draw: impl FnOnce(&mut Canvas)) {
        if !self.open {
            return;
        }
        draw(self.canvas);
        let mut f = new_frame();
        encode(self.canvas, &mut f);
        self.to.post.put(Some(f), None);
    }

    /// Only what changed: Push keeps its lights. All of them after [`News::Focus`] and [`News::Push`].
    pub fn light(&mut self, l: Light) {
        if let Some(at) = self.push
            && self.open
        {
            (self.lamps)(at, l);
        }
    }

    /// One JSON object for the Remote Script. Lost if Live is not there.
    pub fn live(&mut self, line: &Value) {
        self.to.live.send(line);
    }

    /// Live does not answer any more: end the line. A new one is tried, and [`LiveMsg::Lost`] comes.
    pub fn hang_up(&mut self) {
        self.to.live.hang_up();
    }

    /// The two lines on the add-on's card in Home. ASCII, about 14 characters show. When they change, at most twice a
    /// second.
    pub fn card(&mut self, lines: [String; 2]) {
        *self.card = Some(lines.clone());
        self.to.post.put(None, Some(lines));
    }
}

/// What the threads tell the one that works.
enum Inside {
    News(News),
    /// Push is there: send lights to this port.
    Push(Addr),
    NewSession,
}

/// What the loop has of the others.
struct Sides {
    tx: Sender<Inside>,
    open: Arc<AtomicBool>,
    post: Arc<Post>,
    live: live::Sender,
}

#[derive(Clone, Copy, Debug)]
struct Where {
    manager: SocketAddr,
    script: SocketAddr,
    /// Push Manager writes a line each second. Longer without one: it is gone.
    quiet: Duration,
    /// Before the next try to reach Live.
    pause: Duration,
}

type Next = (Option<Box<Frame>>, Option<[String; 2]>);

/// The newest of each for Push Manager. An older picture that did not go out yet is not worth sending.
#[derive(Default)]
struct Post {
    next: Mutex<Next>,
    there: Condvar,
}

impl Post {
    fn put(&self, frame: Option<Box<Frame>>, card: Option<[String; 2]>) {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        next.0 = frame.or(next.0.take());
        next.1 = card.or(next.1.take());
        self.there.notify_one();
    }

    /// Never ends. What Push Manager did not take is sent again, if nothing newer is there.
    fn run(&self, manager: SocketAddr, app: &'static str) {
        let mut to = Poster::new(manager, app);
        loop {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            while next.0.is_none() && next.1.is_none() {
                next = self
                    .there
                    .wait(next)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            let (frame, card) = std::mem::take(&mut *next);
            drop(next);
            // 409: the screen is not ours any more, or no session yet. Then all comes again by itself
            let lost = |r: std::io::Result<u16>| !matches!(r, Ok(200..=299 | 409));
            let mut again = (None, None);
            if let Some(f) = frame
                && lost(to.post("/api/display/frame", "application/octet-stream", &f[..]))
            {
                again.0 = Some(f);
            }
            if let Some(lines) = card {
                let body = json!({"app": app, "lines": lines}).to_string();
                if lost(to.post("/api/surface/status", "application/json", body.as_bytes())) {
                    again.1 = Some(lines);
                }
            }
            if again.0.is_some() || again.1.is_some() {
                thread::sleep(Duration::from_millis(500));
                let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
                next.0 = next.0.take().or(again.0);
                next.1 = next.1.take().or(again.1);
            }
        }
    }
}

/// A press from Push, as the loop wants it. None: not for us.
fn hear(got: Got, open: &AtomicBool) -> Option<Inside> {
    let news = match got {
        Got::Connected { from } => return Some(Inside::Push(from)),
        Got::Event(Event::Fixed { kind, data, .. }) if open.load(Relaxed) => match kind {
            kind::NOTE_ON => News::Note {
                note: data[1],
                velocity: data[2],
            },
            kind::NOTE_OFF => News::Note {
                note: data[1],
                velocity: 0,
            },
            kind::CONTROLLER => News::Control {
                cc: data[4],
                value: data[8] & 0x7F,
            },
            _ => return None,
        },
        _ => return None,
    };
    Some(Inside::News(news))
}

/// The threads for Push Manager, Home and Live.
fn start(c: Config, at: Where) -> (Sides, Receiver<Inside>) {
    let (tx, rx) = channel();
    let sides = Sides {
        tx,
        open: Arc::default(),
        post: Arc::default(),
        live: live::Sender::default(),
    };
    let p = sides.post.clone();
    thread::spawn(move || p.run(at.manager, c.id));
    let (t, to) = (sides.tx.clone(), sides.live.clone());
    thread::spawn(move || {
        live::run(at.script, &to, at.pause, |m| {
            match &m {
                LiveMsg::Up(v) => eprintln!("live: PushHack {v}"),
                LiveMsg::Lost => eprintln!("live: gone"),
                LiveMsg::Line(_) => {}
            }
            t.send(Inside::News(News::Live(m))).is_ok()
        });
    });
    let t = sides.tx.clone();
    thread::spawn(move || {
        home::run(at.manager, c.id, c.pass, at.quiet, |h| {
            t.send(match h {
                Home::Ready => Inside::NewSession,
                Home::Focus => Inside::News(News::Focus),
                Home::Blur => Inside::News(News::Blur),
            })
            .is_ok()
        });
    });
    (sides, rx)
}

/// The loop. Sleeps until something happens while the screen is not ours.
fn work(rx: &Receiver<Inside>, sides: &Sides, app: &mut impl App, lamps: &dyn Fn(Addr, Light)) {
    let start = Instant::now();
    let mut canvas = Canvas::new(FRAME_W, FRAME_H);
    let (mut card, mut push, mut open) = (None, None, false);
    let mut ticked = Instant::now();
    loop {
        let got = if open {
            match rx.recv_timeout(TICK.saturating_sub(ticked.elapsed())) {
                Err(RecvTimeoutError::Disconnected) => return,
                got => got.ok(),
            }
        } else {
            let Ok(n) = rx.recv() else { return };
            Some(n)
        };
        let news = match got {
            Some(Inside::News(n)) => Some(n),
            Some(Inside::Push(at)) => {
                push = Some(at);
                Some(News::Push)
            }
            Some(Inside::NewSession) => {
                sides.post.put(None, card.clone());
                None
            }
            None => None,
        };
        match news {
            Some(News::Focus) => open = true,
            Some(News::Blur) => open = false,
            // it was on its way when the screen went
            Some(News::Note { .. } | News::Control { .. }) if !open => continue,
            _ => {}
        }
        sides.open.store(open, Relaxed);
        let mut out = Out {
            canvas: &mut canvas,
            card: &mut card,
            push,
            open,
            to: sides,
            lamps,
        };
        if let Some(n) = news {
            app.on(n, start.elapsed(), &mut out);
        }
        if open && ticked.elapsed() >= TICK {
            ticked = Instant::now();
            app.on(News::Tick, start.elapsed(), &mut out);
        }
    }
}

/// None: only the version was asked for.
fn read_args(mut args: impl Iterator<Item = String>) -> Option<Where> {
    let here = |port| SocketAddr::from(([127, 0, 0, 1], port));
    let mut at = Where {
        manager: here(7701),
        script: here(7704),
        quiet: Duration::from_secs(5),
        pause: Duration::from_secs(2),
    };
    while let Some(a) = args.next() {
        match a.trim_start_matches('-') {
            "version" => return None,
            "manager" => {
                at.manager = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(at.manager)
            }
            "live" => {
                at.script = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(at.script)
            }
            _ => {} // -config FILE of the service
        }
    }
    Some(at)
}

/// Runs the add-on. Never ends.
///
/// Reads the arguments of the program: `-version`, and for tests `-manager` and `-live` with an address.
pub fn run(config: Config, app: &mut impl App) {
    let Some(at) = read_args(std::env::args().skip(1)) else {
        return println!("{}", config.version);
    };
    let (sides, rx) = start(config, at);
    let port = |what| &*Box::leak(format!("{} {what}", config.name).into_boxed_str()); // twice in a program's life

    // Not before 30 s after power on: see push-midi, "USB-A". Nobody opens us that early
    let settled = push_midi::wait_settled();
    let lamps = push_midi::Out::open(&settled, port("Out"))
        .inspect_err(|e| eprintln!("no lights: {e}"))
        .ok();
    let (open, tx, me) = (
        sides.open.clone(),
        sides.tx.clone(),
        Names {
            client: Some(config.name),
            port: port("In"),
        },
    );
    thread::spawn(move || {
        let Ok(stop) = Stop::new() else { return };
        push_midi::listen(
            &settled,
            me,
            Source::Named {
                name: PUSH,
                or: None,
            },
            &stop,
            |got| {
                if let Some(n) = hear(got, &open) {
                    let _ = tx.send(n);
                }
            },
        );
    });
    work(&rx, &sides, app, &|to, light| {
        let Some(lamps) = &lamps else { return };
        let _ = match light {
            Light::Pad { note, value } => lamps.note(to, 0, note, value),
            Light::Button { cc, value } => lamps.cc(to, 0, cc, value.into()),
        };
    });
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
