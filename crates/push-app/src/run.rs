//! The threads and the loop of an add-on: one thread for each side that can make us wait, one that does the work.

use crate::home::{self, Home};
use crate::http::Poster;
use crate::live::{self, LiveMsg};
use crate::screen;
use crate::store;
use crate::web::{self, Answer, Pages, Request};
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, encode, new_frame};
use push_midi::{Addr, Event, Got, Names, Source, Stop, kind};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{
    AtomicBool,
    Ordering::{AcqRel, Relaxed},
};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const PUSH: &str = "Ableton Push 3 Live Port";
const TICK: Duration = Duration::from_millis(25);
/// Between two cards.
const CARD_PAUSE: Duration = Duration::from_millis(500);
/// A page waits no longer for the add-on.
const WEB: Duration = Duration::from_secs(10);
/// Between two writes of the settings.
const SAVE_PAUSE: Duration = Duration::from_secs(1);
/// Between two looks for Push Display.
const LOOK: Duration = Duration::from_secs(15);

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
    /// The pads, their pressure and the touch strip play in Live also while the screen is ours. We hear them too. Put the
    /// buttons that change what the pads do (Note, Layout, Scale, the octaves) into `pass` then.
    pub pads_to_live: bool,
    /// With `pads_to_live`: these pads are only ours while the screen is ours, and Live plays the others. Column and row
    /// of the first one from the bottom left (0 to 7), then width and height: `[6, 0, 2, 2]` is the corner at the bottom
    /// right. Only a newer Push Display can do that: [`Out::region`] says after each [`News::Focus`] if it is so. If
    /// not, Live plays all pads, and we must not use ours.
    pub region: Option<[u8; 4]>,
}

/// The add-on itself. All of it runs in one thread: never wait in here.
pub trait App {
    /// Once, before all news. For an add-on with threads of its own: give each a clone.
    fn start(&mut self, _wake: Wake) {}

    /// `now`: since the start of the program.
    fn on(&mut self, news: News, now: Duration, out: &mut Out);

    /// A request to the port of the add-on, if `hack.json` has `web_ui` or `shadow_ui`. A GET must change nothing: a page
    /// of another site can send one too. `/events` never comes: pages hear there what [`Out::page`] sends.
    fn web(&mut self, _ask: &Request, _now: Duration, _out: &mut Out) -> Answer {
        Answer::not_found()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// The screen, the buttons and the pads are ours. Draw all, and send all lights. Can come again.
    /// `device_view`: in place of Push's device view, because one of our Live devices is selected
    /// (`surface.device_view` in `hack.json`), or a plugin whose own window we show (`surface.plugin_view`:
    /// then [`Out::plugin_view`] says so).
    Focus {
        device_view: bool,
    },
    /// They are not any more. Nothing is held.
    Blur,
    /// Push is there, or there again: it has forgotten its lights, and the end of a press can be lost. That it is
    /// gone is not said.
    Push,
    /// Each 25 ms, only while the screen is ours.
    Tick,
    Live(LiveMsg),
    /// One of your own threads called [`Wake::wake`]. Also while the screen is not ours.
    Woken,
    /// A pad, or a finger on a knob. Only while the screen is ours. Let go: velocity 0.
    Note {
        note: u8,
        velocity: u8,
    },
    /// How hard a pad is held, 0 to 127. None: all of them together. Only while the screen is ours.
    Pressure {
        note: Option<u8>,
        value: u8,
    },
    /// Where a finger is on the touch strip: -8192 (bottom) to 8191. That it comes and goes is a [`News::Note`], number 12.
    /// Only while the screen is ours.
    Strip(i16),
    /// A button or a knob. Only while the screen is ours. Where a finger is on its pad (MPE) does not come here: listen to
    /// Push yourself for that, with `push_midi::listen`.
    Control {
        cc: u8,
        value: u8,
    },
}

/// Lets a thread of the add-on reach its [`App`]: put what you have where both find it (a channel, a mutex), then `wake`.
/// [`News::Woken`] comes, once for many calls, so take all that is there. Not for the thread that makes sound: that one
/// must not wait. The loop looks at its values in [`News::Tick`].
#[derive(Clone, Debug)]
pub struct Wake {
    tx: Sender<Inside>,
    /// The loop did not hear of the last one yet.
    waits: Arc<AtomicBool>,
}

impl Wake {
    fn new(tx: Sender<Inside>) -> Self {
        let waits = Arc::default();
        Self { tx, waits }
    }

    pub fn wake(&self) {
        // both with AcqRel: if it waits already, the loop still sees what we put there before
        if !self.waits.swap(true, AcqRel) {
            let _ = self.tx.send(Inside::Woken);
        }
    }

    /// Before the add-on looks: what comes from now on needs a new one.
    fn taken(&self) {
        self.waits.swap(false, AcqRel);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Pad { note: u8, value: u8 },
    Button { cc: u8, value: u8 },
}

/// Who gets the screen after us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Live,
    Home,
}

/// What each light shows now, as far as we know. Pads from 0, buttons from 128.
struct Lit([Option<u8>; 256]);

impl Lit {
    fn change(&mut self, l: Light) -> bool {
        let (at, value) = match l {
            Light::Pad { note, value } => (note & 127, value),
            Light::Button { cc, value } => (cc | 128, value),
        };
        self.0[at as usize].replace(value) != Some(value)
    }
}

/// What the loop keeps between two news.
struct Kept {
    canvas: Canvas,
    card: Option<[String; 2]>,
    lit: Lit,
    saved: Value,
    push: Option<Addr>,
    open: bool,
    /// The buttons are ours too.
    input: bool,
    /// The screen is ours for the window of the plugin that is selected.
    plugin_view: bool,
    /// Our part of the pads is only ours.
    region: bool,
}

/// Where the add-on's answers go. Pictures and lights only while the screen is ours, else they are dropped.
pub struct Out<'a> {
    kept: &'a mut Kept,
    to: &'a Sides,
    lamps: &'a dyn Fn(Addr, Light),
}

impl Out<'_> {
    /// Draws the next picture on the one before. If Push Manager is slow, only the newest is sent.
    pub fn frame(&mut self, draw: impl FnOnce(&mut Canvas)) {
        if !self.kept.open {
            return;
        }
        draw(&mut self.kept.canvas);
        let mut f = new_frame();
        encode(&self.kept.canvas, &mut f);
        self.to.post.put(|next| next.frame = Some(f));
    }

    /// The screen is ours because Device View was pressed on a plugin: we show the plugin's own window (`surface.plugin_view`
    /// in `hack.json`, see [`crate::window`]). It stays ours while that plugin is selected.
    pub fn plugin_view(&self) -> bool {
        self.kept.open && self.kept.plugin_view
    }

    /// The pads of [`Config::region`] are only ours now, and Live plays the others. false: Live plays all of them, and
    /// hears ours too.
    pub fn region(&self) -> bool {
        self.kept.open && self.kept.region
    }

    /// Live lights the pads that it plays, and paints over ours beside them from time to time. After this, each light
    /// goes out again, also one that we think is on.
    pub fn forget_lights(&mut self) {
        self.kept.lit = Lit([None; 256]);
    }

    /// Goes out only if the light shows something else now. After [`News::Focus`] and [`News::Push`] we know of none, so
    /// send all of them then.
    pub fn light(&mut self, l: Light) {
        if let Some(at) = self.kept.push
            && self.kept.open
            && self.kept.input
            && self.kept.lit.change(l)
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

    /// The two lines on the add-on's card in Home. ASCII, about 14 characters show. The same again costs nothing, and of
    /// many changes only the newest goes out.
    pub fn card(&mut self, lines: [String; 2]) {
        if self.kept.card.as_ref() != Some(&lines) {
            self.kept.card = Some(lines.clone());
            self.to.post.put(|next| next.card = Some(lines));
        }
    }

    /// Keeps this for the next start: [`run`] gives it back. On disk within about a second. The same again costs nothing.
    pub fn save(&mut self, settings: Value) {
        if self.kept.saved != settings {
            self.kept.saved = settings.clone();
            let _ = self.to.save.send(settings);
        }
    }

    /// To each web page that listens: `new EventSource("/events")`. A page that opens later does not hear it, so let it ask
    /// first.
    pub fn page(&mut self, news: &Value) {
        self.to.pages.send(news);
    }

    /// Gives the screen away. [`News::Blur`] comes when it is gone.
    pub fn leave(&mut self, to: To) {
        let to = if to == To::Home { "home" } else { "live" };
        self.act("leave", json!({"app": self.to.id, "to": to}));
    }

    /// false: Live has buttons, pads and lights, we keep the screen. We hear the presses too. true: they are ours again,
    /// and [`News::Focus`] comes. Only while the screen is ours.
    pub fn input(&mut self, on: bool) {
        if self.kept.open {
            self.kept.input &= on;
            self.act("input", json!({"app": self.to.id, "input": on}));
        }
    }

    /// Asks for the screen, as if the user had chosen us in Home. No [`News::Focus`] if another add-on has it.
    pub fn open(&mut self) {
        self.act("open", json!({"id": self.to.id}));
    }

    fn act(&self, what: &'static str, body: Value) {
        self.to.post.put(|next| next.acts.push_back((what, body)));
    }
}

/// What the threads tell the one that works.
#[derive(Debug)]
enum Inside {
    News(News),
    /// The screen is ours: how, and what of the pads.
    Focus {
        device_view: bool,
        plugin_view: bool,
        region: bool,
    },
    /// Push is there: send lights to this port.
    Push(Addr),
    NewSession,
    /// Push Manager gave us the buttons again.
    Input,
    Woken,
    Web(Request, Instant, SyncSender<Answer>),
}

/// What the loop has of the others.
struct Sides {
    tx: Sender<Inside>,
    open: Arc<AtomicBool>,
    post: Arc<Post>,
    live: live::Sender,
    save: Sender<Value>,
    pages: Pages,
    id: &'static str,
}

#[derive(Clone, Debug)]
struct Where {
    manager: SocketAddr,
    script: SocketAddr,
    /// Push Manager writes a line each second. Longer without one: it is gone.
    quiet: Duration,
    /// Before the next try to reach Live.
    pause: Duration,
    /// Where the settings are.
    data: PathBuf,
    /// Port of the web page.
    web: Option<u16>,
}

/// The newest of each for Push Manager. An older picture that did not go out yet is not worth sending.
#[derive(Default)]
struct Next {
    frame: Option<Box<Frame>>,
    card: Option<[String; 2]>,
    /// All of them, in this order: the last part of the path, and the body.
    acts: VecDeque<(&'static str, Value)>,
}

#[derive(Default)]
struct Post {
    next: Mutex<Next>,
    there: Condvar,
}

impl Post {
    fn put(&self, f: impl FnOnce(&mut Next)) {
        f(&mut self.next.lock().unwrap_or_else(PoisonError::into_inner));
        self.there.notify_one();
    }

    /// Waits for work. A card waits until `card_at`.
    fn take(&self, card_at: Instant) -> Next {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let wait = card_at.saturating_duration_since(Instant::now());
            let card = next.card.is_some();
            if next.frame.is_some() || !next.acts.is_empty() || (card && wait.is_zero()) {
                let card = next.card.take_if(|_| wait.is_zero());
                return Next {
                    frame: next.frame.take(),
                    card,
                    acts: std::mem::take(&mut next.acts),
                };
            }
            next = if card {
                let got = self.there.wait_timeout(next, wait);
                got.unwrap_or_else(PoisonError::into_inner).0
            } else {
                let got = self.there.wait(next);
                got.unwrap_or_else(PoisonError::into_inner)
            };
        }
    }

    /// Ends with the loop. A picture or a card that Push Manager did not take is sent again, if nothing newer is there.
    fn run(&self, manager: SocketAddr, app: &'static str, tell: &Sender<Inside>) {
        let mut to = Poster::new(manager, app);
        let mut card_at = Instant::now();
        loop {
            let next = self.take(card_at);
            // not again: the screen can be somebody else's by then
            for (what, body) in next.acts {
                let path = format!("/api/surface/{what}");
                match to.post(&path, "application/json", body.to_string().as_bytes()) {
                    Ok(200) if body["input"] == true => {
                        if tell.send(Inside::Input).is_err() {
                            return;
                        }
                    }
                    Ok(200) => {}
                    Ok(n) => eprintln!("{what}: status {n}"),
                    Err(e) => eprintln!("{what}: {e}"),
                }
            }
            // 409: the screen is not ours any more, or no session yet. Then all comes again by itself
            let lost = |r: std::io::Result<u16>| !matches!(r, Ok(200..=299 | 409));
            let (mut frame, mut card) = (None, None);
            if let Some(f) = next.frame
                && lost(to.post("/api/display/frame", "application/octet-stream", &f[..]))
            {
                frame = Some(f);
            }
            if let Some(lines) = next.card {
                card_at = Instant::now() + CARD_PAUSE;
                let body = json!({"app": app, "lines": lines}).to_string();
                if lost(to.post("/api/surface/status", "application/json", body.as_bytes())) {
                    card = Some(lines);
                }
            }
            if frame.is_some() || card.is_some() {
                thread::sleep(Duration::from_millis(500));
                self.put(|next| {
                    next.frame = next.frame.take().or(frame);
                    next.card = next.card.take().or(card);
                });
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
            kind::KEY_PRESS => News::Pressure {
                note: Some(data[1]),
                value: data[2],
            },
            kind::CHANNEL_PRESS => News::Pressure {
                note: None,
                value: data[8] & 0x7F,
            },
            // With MPE a finger on a pad has a channel of its own, and says there how far sideways and how far up its pad
            // it is: a pitch bend and controller 74. The touch strip, the buttons and the knobs are on the first channel.
            // The kernel has a bend as a number with a sign
            kind::PITCH_BEND if data[0] == 0 => News::Strip(i16::from_le_bytes([data[8], data[9]])),
            kind::CONTROLLER if data[0] == 0 => News::Control {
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
    let (save, values) = channel();
    let sides = Sides {
        tx,
        open: Arc::default(),
        post: Arc::default(),
        live: live::Sender::default(),
        save,
        pages: Pages::default(),
        id: c.id,
    };
    if let Some(port) = at.web {
        let (pages, t) = (sides.pages.clone(), Mutex::new(sides.tx.clone()));
        thread::spawn(move || {
            web::run(port, &pages, move |ask| {
                let (tx, rx) = sync_channel(1);
                let t = t.lock().unwrap_or_else(PoisonError::into_inner).clone();
                t.send(Inside::Web(ask, Instant::now() + WEB, tx)).ok()?;
                rx.recv_timeout(WEB).ok()
            });
        });
    }
    thread::spawn(move || store::run(&at.data, &values, SAVE_PAUSE));
    let (p, t) = (sides.post.clone(), sides.tx.clone());
    thread::spawn(move || p.run(at.manager, c.id, &t));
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
        let (pads, region) = (c.pads_to_live, c.region);
        home::run(at.manager, c.id, c.pass, pads, region, at.quiet, |h| {
            t.send(match h {
                Home::Ready => Inside::NewSession,
                Home::Focus {
                    device_view,
                    plugin_view,
                    region,
                } => Inside::Focus {
                    device_view,
                    plugin_view,
                    region,
                },
                Home::Blur => Inside::News(News::Blur),
            })
            .is_ok()
        });
    });
    (sides, rx)
}

/// The loop. Sleeps until something happens while the screen is not ours.
fn work(
    rx: &Receiver<Inside>,
    sides: &Sides,
    saved: Value,
    app: &mut impl App,
    lamps: &dyn Fn(Addr, Light),
) {
    let start = Instant::now();
    let mut kept = Kept {
        canvas: Canvas::new(FRAME_W, FRAME_H),
        card: None,
        lit: Lit([None; 256]),
        saved,
        push: None,
        open: false,
        input: false,
        plugin_view: false,
        region: false,
    };
    let mut focus = News::Focus { device_view: false };
    let wake = Wake::new(sides.tx.clone());
    app.start(wake.clone());
    let mut ticked = Instant::now();
    loop {
        let got = if kept.open {
            match rx.recv_timeout(TICK.saturating_sub(ticked.elapsed())) {
                Err(RecvTimeoutError::Disconnected) => return,
                got => got.ok(),
            }
        } else {
            let Ok(n) = rx.recv() else { return };
            Some(n)
        };
        let mut ask = None;
        let news = match got {
            // the browser was told that there is no answer, and the user maybe pressed again
            Some(Inside::Web(_, until, _)) if Instant::now() >= until => None,
            Some(Inside::Web(q, _, to)) => {
                ask = Some((q, to));
                None
            }
            Some(Inside::News(n)) => Some(n),
            Some(Inside::Focus {
                device_view,
                plugin_view,
                region,
            }) => {
                (kept.plugin_view, kept.region) = (plugin_view, region);
                Some(News::Focus { device_view })
            }
            Some(Inside::Woken) => {
                wake.taken();
                Some(News::Woken)
            }
            Some(Inside::Push(at)) => {
                kept.push = Some(at);
                Some(News::Push)
            }
            Some(Inside::NewSession) => {
                if let Some(card) = kept.card.clone() {
                    sides.post.put(|next| next.card = Some(card));
                }
                None
            }
            // too late: the screen went in the meantime
            Some(Inside::Input) => kept.open.then(|| focus.clone()),
            None => None,
        };
        match &news {
            Some(n @ News::Focus { .. }) => {
                focus = n.clone();
                (kept.open, kept.input, kept.lit) = (true, true, Lit([None; 256]));
            }
            Some(News::Blur) => kept.open = false,
            Some(News::Push) => kept.lit = Lit([None; 256]),
            // it was on its way when the screen went
            Some(
                News::Note { .. } | News::Control { .. } | News::Pressure { .. } | News::Strip(_),
            ) if !kept.open => continue,
            _ => {}
        }
        sides.open.store(kept.open, Relaxed);
        let open = kept.open;
        let mut out = Out {
            kept: &mut kept,
            to: sides,
            lamps,
        };
        if let Some(n) = news {
            app.on(n, start.elapsed(), &mut out);
        }
        if let Some((q, to)) = ask {
            // a bug in the page must not end the music
            let web = catch_unwind(AssertUnwindSafe(|| app.web(&q, start.elapsed(), &mut out)));
            let _ = to.send(web.unwrap_or_else(|_| Answer::text(500, "the add-on has a bug")));
        }
        if open && ticked.elapsed() >= TICK {
            ticked = Instant::now();
            app.on(News::Tick, start.elapsed(), &mut out);
        }
    }
}

/// Push Catalog writes the port into `hack.json`. None: the add-on says there that it has no page.
fn web_port(hack: &Path) -> Option<u16> {
    let v: Value = serde_json::from_slice(&std::fs::read(hack).ok()?).ok()?;
    let page = v["web_ui"].is_object() || v["shadow_ui"].is_object();
    let port = u16::try_from(v["port"].as_u64()?).ok()?;
    (page && port > 0).then_some(port)
}

/// None: only the version was asked for.
fn read_args(id: &str, mut args: impl Iterator<Item = String>) -> Option<Where> {
    let here = |port| SocketAddr::from(([127, 0, 0, 1], port));
    let mut at = Where {
        manager: here(7701),
        script: here(7704),
        quiet: Duration::from_secs(5),
        pause: Duration::from_secs(2),
        data: Path::new("/data/push-hack/data").join(id),
        web: None,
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
            // of the service: FOLDER/hacks/ID/hack.json, and data/ is beside hacks/
            "config" => {
                let Some(file) = args.next().map(PathBuf::from) else {
                    break;
                };
                if let Some(top) = file.ancestors().nth(3) {
                    at.data = top.join("data").join(id);
                }
                at.web = web_port(&file);
            }
            _ => {}
        }
    }
    Some(at)
}

/// Where Push Manager is: on this computer, or where the argument `-manager` says (tests).
pub(crate) fn manager() -> SocketAddr {
    let here = SocketAddr::from(([127, 0, 0, 1], 7701));
    read_args("", std::env::args().skip(1)).map_or(here, |at| at.manager)
}

/// Runs the add-on. Never ends. `make` gets what [`Out::save`] kept, Null at the first start.
///
/// Reads the arguments of the program: `-version`, `-config` with the path of `hack.json`, and for tests `-manager` and
/// `-live` with an address.
pub fn run<A: App>(config: Config, make: impl FnOnce(&Value) -> A) {
    let Some(at) = read_args(config.id, std::env::args().skip(1)) else {
        return println!("{}", config.version);
    };
    let saved = store::load(&at.data);
    let mut app = make(&saved);
    let manager = at.manager;
    thread::spawn(move || {
        screen::watch(manager, LOOK, |line| {
            eprintln!("{line}");
            true
        });
    });
    let (sides, rx) = start(config, at);
    let port = |what| &*Box::leak(format!("{} {what}", config.name).into_boxed_str()); // twice in a program's life

    let lamps = Arc::new(OnceLock::new());
    let (open, tx, me) = (
        sides.open.clone(),
        sides.tx.clone(),
        Names {
            client: Some(config.name),
            port: port("In"),
        },
    );
    let (name, l) = (port("Out"), lamps.clone());
    // Not before 30 s after power on: see push-midi, "USB-A". The page and Live do not wait for that. No light is lost:
    // they go out only after `listen` has found Push
    thread::spawn(move || {
        let settled = push_midi::wait_settled();
        match push_midi::Out::open(&settled, name) {
            Ok(out) => _ = l.set(out),
            Err(e) => eprintln!("no lights: {e}"),
        }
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
    work(&rx, &sides, saved, &mut app, &|to, light| {
        let Some(lamps) = lamps.get() else { return };
        let _ = match light {
            Light::Pad { note, value } => lamps.note(to, 0, note, value),
            Light::Button { cc, value } => lamps.cc(to, 0, cc, value.into()),
        };
    });
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
