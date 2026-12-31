//! The loop against a made-up Push Manager and a made-up Live, on free ports of this computer. Presses come as the
//! kernel gives them.

use super::*;
use push_draw::Rgba;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};

const WAIT: Duration = Duration::from_secs(5);
const AT: Addr = Addr {
    client: 16,
    port: 0,
};
const CONFIG: Config = Config {
    id: "braids",
    name: "Braids",
    version: "1.2.3",
    pass: &[3, 9],
    pads_to_live: false,
    region: None,
};
const FOCUS: News = News::Focus { device_view: false };

fn listener() -> (TcpListener, SocketAddr) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    (l, addr)
}

/// Push Manager: `sessions` has each new session, `posts` what came in: path, body.
struct Manager {
    addr: SocketAddr,
    sessions: Receiver<TcpStream>,
    posts: Receiver<(String, Vec<u8>)>,
    /// Held: no answer to what is sent.
    gate: Arc<Mutex<()>>,
    /// The next answers, from the end. Then always 200.
    says: Arc<Mutex<Vec<u16>>>,
}

fn manager() -> Manager {
    let (l, addr) = listener();
    let (session, sessions) = channel();
    let (post, posts) = channel();
    let gate = Arc::new(Mutex::new(()));
    let says = Arc::new(Mutex::new(vec![]));
    let (g, a) = (gate.clone(), says.clone());
    thread::spawn(move || {
        for s in l.incoming() {
            let (session, post, gate, says) = (session.clone(), post.clone(), g.clone(), a.clone());
            thread::spawn(move || serve(s.unwrap(), &session, &post, &gate, &says));
        }
    });
    Manager {
        addr,
        sessions,
        posts,
        gate,
        says,
    }
}

fn serve(
    s: TcpStream,
    session: &Sender<TcpStream>,
    post: &Sender<(String, Vec<u8>)>,
    gate: &Mutex<()>,
    says: &Mutex<Vec<u16>>,
) {
    let mut r = BufReader::new(s);
    loop {
        let (mut path, mut n) = (String::new(), 0);
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let line = line.trim_end();
            if path.is_empty() {
                path = line.split(' ').nth(1).unwrap().into();
            } else if let Some(v) = line.strip_prefix("Content-Length: ") {
                n = v.parse().unwrap();
            } else if line.is_empty() {
                break;
            }
        }
        if path.starts_with("/api/surface/session") {
            assert_eq!(path, "/api/surface/session?app=braids&pass_cc=3,9");
            r.get_mut()
                .write_all(b"HTTP/1.0 200 OK\r\n\r\nevent: ready\ndata: {}\n\n")
                .unwrap();
            let _ = session.send(r.into_inner());
            return;
        }
        let mut body = vec![0; n];
        r.read_exact(&mut body).unwrap();
        let _ = post.send((path, body));
        drop(gate.lock().unwrap());
        let status = says.lock().unwrap().pop().unwrap_or(200);
        r.get_mut()
            .write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n").as_bytes())
            .unwrap();
    }
}

fn say(s: &mut TcpStream, event: &str) {
    s.write_all(format!("event: {event}\ndata: {{}}\n\n").as_bytes())
        .unwrap();
}

/// Says what it hears, and does what a button tells it.
struct Probe(Sender<News>, Sender<Wake>);

const DRAW: u8 = 20;
const DRAW_MANY: u8 = 21;
const LIGHT: u8 = 22;
const LINE: u8 = 23;
const CARD: u8 = 24;
const HANG_UP: u8 = 25;
const LEAVE: u8 = 26;
const INPUT: u8 = 27;
const OPEN: u8 = 28;
const SAVE_IT: u8 = 29;
const FLAGS: u8 = 30;
const FORGET: u8 = 31;

fn plain(red: u8) -> Vec<u8> {
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    paint(&mut c, red);
    let mut f = new_frame();
    encode(&c, &mut f);
    f.to_vec()
}
fn paint(c: &mut Canvas, red: u8) {
    c.fill(
        0,
        0,
        FRAME_W as i32,
        FRAME_H as i32,
        Rgba {
            r: red,
            g: 0,
            b: 0,
            a: 255,
        },
    );
}

impl App for Probe {
    fn start(&mut self, wake: Wake) {
        self.1.send(wake).unwrap();
    }

    fn on(&mut self, news: News, _: Duration, out: &mut Out) {
        match news {
            News::Tick => return, // too many to look at
            News::Control { cc: DRAW, value } => out.frame(|c| paint(c, value)),
            News::Control { cc: DRAW_MANY, .. } => {
                (1..=20).for_each(|i| out.frame(|c| paint(c, i * 8)))
            }
            News::Control { cc: LIGHT, value } => out.light(Light::Pad { note: 36, value }),
            News::Control { cc: LINE, value } => out.live(&json!({"n": value})),
            News::Control { cc: CARD, value: 1 } => out.card(["ONE".into(), "TWO".into()]),
            News::Control { cc: CARD, value } => out.card([value.to_string(), String::new()]),
            News::Control { cc: HANG_UP, .. } => out.hang_up(),
            News::Control { cc: LEAVE, value } => {
                out.leave(if value == 0 { To::Live } else { To::Home })
            }
            News::Control { cc: INPUT, value } => out.input(value > 0),
            News::Control { cc: OPEN, .. } => out.open(),
            News::Control { cc: SAVE_IT, value } => out.save(json!({"grid": value})),
            News::Control { cc: FLAGS, .. } => {
                let (plugin, region) = (out.plugin_view(), out.region());
                out.card([format!("plugin {plugin}"), format!("region {region}")]);
            }
            News::Control { cc: FORGET, .. } => out.forget_lights(),
            News::Woken => out.card(["WOKEN".into(), String::new()]),
            News::Blur => {
                // too late: both are Live's again
                out.frame(|c| paint(c, 255));
                out.light(Light::Button { cc: 85, value: 127 });
            }
            _ => {}
        }
        self.0.send(news).unwrap();
    }

    fn web(&mut self, ask: &Request, _: Duration, out: &mut Out) -> Answer {
        assert!(ask.path != "/bug", "a bug");
        out.page(&json!({"asked": ask.path}));
        out.frame(|c| paint(c, 64));
        Answer::json(&ask.json())
    }
}

struct Rig {
    news: Receiver<News>,
    lamps: Receiver<(Addr, Light)>,
    tx: Sender<Inside>,
    open: Arc<AtomicBool>,
    wake: Wake,
}

/// A folder of its own for the settings, not there yet.
fn folder() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, Relaxed);
    let f = std::env::temp_dir().join(format!("push-app-run-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&f);
    f
}

fn rig(manager: SocketAddr, script: SocketAddr) -> Rig {
    rig_in(manager, script, folder(), Value::Null)
}

fn rig_in(manager: SocketAddr, script: SocketAddr, data: PathBuf, saved: Value) -> Rig {
    rig_at(manager, script, data, saved, None)
}

fn rig_at(
    manager: SocketAddr,
    script: SocketAddr,
    data: PathBuf,
    saved: Value,
    web: Option<u16>,
) -> Rig {
    let (quiet, pause) = (WAIT, Duration::from_millis(20));
    let (sides, rx) = start(
        CONFIG,
        Where {
            manager,
            script,
            quiet,
            pause,
            data,
            web,
        },
    );
    let (tx, open) = (sides.tx.clone(), sides.open.clone());
    let (n, news) = channel();
    let (l, lamps) = channel();
    let (w, wakes) = channel();
    thread::spawn(move || {
        work(&rx, &sides, saved, &mut Probe(n, w), &|at, light| {
            l.send((at, light)).unwrap()
        })
    });
    Rig {
        news,
        lamps,
        tx,
        open,
        wake: wakes.recv_timeout(WAIT).unwrap(),
    }
}

impl Rig {
    fn next(&self) -> News {
        self.news.recv_timeout(WAIT).unwrap()
    }
    fn until(&self, n: &News) {
        while self.next() != *n {}
    }
    /// 28 bytes of the kernel, as listen gives them.
    fn midi(&self, kind: u8, data: [u8; 12]) {
        if let Some(n) = hear(
            Got::Event(Event::Fixed {
                kind,
                from: AT,
                data,
            }),
            &self.open,
        ) {
            self.tx.send(n).unwrap();
        }
    }
    fn press(&self, cc: u8, value: u8) {
        self.midi(kind::CONTROLLER, [0, 0, 0, 0, cc, 0, 0, 0, value, 0, 0, 0]);
    }
    fn push(&self) {
        self.tx
            .send(hear(Got::Connected { from: AT }, &self.open).unwrap())
            .unwrap();
    }
}

fn nobody() -> SocketAddr {
    listener().1 // closed again
}

#[test]
fn a_press_counts_only_while_the_screen_is_ours() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    r.press(DRAW, 8);
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS); // and not the press
    r.press(DRAW, 16);
    r.midi(kind::NOTE_ON, [0, 36, 90, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    r.midi(kind::NOTE_OFF, [0, 36, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    r.midi(kind::KEY_PRESS, [0, 36, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    r.midi(kind::CHANNEL_PRESS, [0, 0, 0, 0, 9, 9, 9, 9, 65, 0, 0, 0]);
    for v in [-8192_i32, 0, 8191] {
        let [a, b, c, d] = v.to_le_bytes();
        r.midi(kind::PITCH_BEND, [0, 0, 0, 0, 9, 9, 9, 9, a, b, c, d]);
    }
    r.midi(kind::CLOCK, [0; 12]); // not for us
    r.press(DRAW + 100, 127);
    let got: Vec<_> = (0..9).map(|_| r.next()).collect();
    let want = [
        News::Control {
            cc: DRAW,
            value: 16,
        },
        News::Note {
            note: 36,
            velocity: 90,
        },
        News::Note {
            note: 36,
            velocity: 0,
        },
        News::Pressure {
            note: Some(36),
            value: 64,
        },
        News::Pressure {
            note: None,
            value: 65,
        },
        News::Strip(-8192),
        News::Strip(0),
        News::Strip(8191),
        News::Control {
            cc: DRAW + 100,
            value: 127,
        },
    ];
    assert_eq!(got, want);
    let (path, body) = m.posts.recv_timeout(WAIT).unwrap();
    assert!(path == "/api/display/frame" && body == plain(16));
    say(&mut s, "blur");
    assert_eq!(r.next(), News::Blur);
    assert!(!r.open.load(Relaxed)); // else each pad played in Live wakes the loop
    r.press(DRAW, 24);
    // some that were on their way when the screen went
    let late = [
        News::Strip(5),
        News::Pressure {
            note: None,
            value: 5,
        },
    ];
    for n in late {
        r.tx.send(Inside::News(n)).unwrap();
    }
    r.tx.send(Inside::News(News::Control {
        cc: DRAW,
        value: 32,
    }))
    .unwrap();
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS);
    // and what was drawn after the blur went nowhere
    r.press(DRAW, 40);
    assert!(m.posts.recv_timeout(WAIT).unwrap().1 == plain(40));
}

#[test]
fn lights_go_to_push_when_it_is_there_and_ours() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS);
    r.press(LIGHT, 1); // no Push yet
    r.push();
    r.press(LIGHT, 2);
    r.until(&News::Push);
    assert_eq!(
        r.lamps.recv_timeout(WAIT).unwrap(),
        (AT, Light::Pad { note: 36, value: 2 })
    );
    say(&mut s, "blur");
    r.until(&News::Blur); // sends a light
    say(&mut s, "focus");
    r.until(&FOCUS);
    r.press(LIGHT, 3);
    assert_eq!(
        r.lamps.recv_timeout(WAIT).unwrap(),
        (AT, Light::Pad { note: 36, value: 3 })
    );
    // Push came back under another number
    let new = Addr {
        client: 20,
        port: 1,
    };
    r.tx.send(hear(Got::Connected { from: new }, &r.open).unwrap())
        .unwrap();
    r.press(LIGHT, 4);
    assert_eq!(
        r.lamps.recv_timeout(WAIT).unwrap(),
        (new, Light::Pad { note: 36, value: 4 })
    );
}

#[test]
fn a_slow_push_manager_gets_only_the_newest_picture() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS);
    let slow = m.gate.lock().unwrap();
    r.press(DRAW, 8);
    assert!(m.posts.recv_timeout(WAIT).unwrap().1 == plain(8)); // it has no answer yet
    r.press(DRAW_MANY, 1);
    r.press(CARD, 1);
    r.until(&News::Control { cc: CARD, value: 1 });
    drop(slow);
    assert!(m.posts.recv_timeout(WAIT).unwrap().1 == plain(160));
    let (path, body) = m.posts.recv_timeout(WAIT).unwrap();
    assert_eq!(
        (path.as_str(), body.as_slice()),
        (
            "/api/surface/status",
            &br#"{"app":"braids","lines":["ONE","TWO"]}"#[..]
        )
    );
    assert!(m.posts.recv_timeout(Duration::from_millis(100)).is_err());
}

#[test]
fn a_new_push_manager_gets_the_card_again() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS);
    r.press(CARD, 1);
    let card = m.posts.recv_timeout(WAIT).unwrap();
    assert_eq!(card.0, "/api/surface/status");
    r.until(&News::Control { cc: CARD, value: 1 });
    s.shutdown(Shutdown::Both).unwrap();
    assert_eq!(r.next(), News::Blur); // the screen went with it
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    assert_eq!(m.posts.recv_timeout(WAIT).unwrap(), card);
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS);
}

#[test]
fn live_can_go_and_come_back() {
    let m = manager();
    let (l, live) = listener();
    let r = rig(m.addr, live);
    let talk = || {
        let s = l.accept().unwrap().0;
        let mut b = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        b.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"cmd\":\"hello\",\"id\":0}\n");
        (&s).write_all(b"{\"id\":0,\"ok\":true,\"data\":{\"script_version\":\"0.6.2\"}}\n")
            .unwrap();
        (s, b)
    };
    let up = News::Live(LiveMsg::Up("0.6.2".into()));
    let (mut s, mut b) = talk();
    assert_eq!(r.next(), up); // also while the screen is Live's
    s.write_all(b"{\"id\":7}\n").unwrap();
    assert_eq!(r.next(), News::Live(LiveMsg::Line(json!({"id": 7}))));
    let mut home = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut home, "focus");
    assert_eq!(r.next(), FOCUS);
    r.press(LINE, 5);
    let mut line = String::new();
    b.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"n\":5}\n");
    r.press(HANG_UP, 1);
    r.until(&News::Live(LiveMsg::Lost));
    let _new = talk();
    assert_eq!(r.next(), up);
}

#[test]
fn ticks_only_while_the_screen_is_ours() {
    struct Count(Arc<Mutex<Vec<Duration>>>, Sender<News>);
    impl App for Count {
        fn on(&mut self, news: News, now: Duration, _: &mut Out) {
            if news == News::Tick {
                self.0.lock().unwrap().push(now)
            } else {
                self.1.send(news).unwrap()
            }
        }
    }
    let m = manager();
    let (sides, rx) = start(
        CONFIG,
        Where {
            manager: m.addr,
            script: nobody(),
            quiet: WAIT,
            pause: WAIT,
            data: folder(),
            web: None,
        },
    );
    let (tx, news) = channel();
    let ticks = Arc::new(Mutex::new(vec![]));
    let t = ticks.clone();
    let inside = sides.tx.clone();
    thread::spawn(move || work(&rx, &sides, Value::Null, &mut Count(t, tx), &|_, _| {}));
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    let count = || ticks.lock().unwrap().len();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(count(), 0);
    say(&mut s, "focus");
    assert_eq!(news.recv_timeout(WAIT), Ok(FOCUS));
    let end = Instant::now() + WAIT;
    while count() < 5 && Instant::now() < end {
        inside.send(Inside::Push(AT)).unwrap(); // much news: no more ticks for it
        thread::sleep(Duration::from_millis(2));
    }
    say(&mut s, "blur");
    while news.recv_timeout(WAIT).unwrap() != News::Blur {}
    let all = ticks.lock().unwrap().clone();
    assert!(
        all.len() >= 5
            && all
                .windows(2)
                .all(|w| w[1] - w[0] >= TICK - Duration::from_millis(1)),
        "{all:?}"
    );
    thread::sleep(Duration::from_millis(100));
    inside.send(Inside::Push(AT)).unwrap();
    assert_eq!(news.recv_timeout(WAIT), Ok(News::Push));
    inside.send(Inside::Push(AT)).unwrap();
    assert_eq!(news.recv_timeout(WAIT), Ok(News::Push)); // the first one is over
    assert_eq!(count(), all.len());
}

#[test]
fn reads_its_arguments() {
    let args = |a: &[&str]| read_args("braids", a.iter().map(|s| s.to_string()));
    let normal = args(&["-config", "/data/push-hack/hacks/braids/hack.json"]).unwrap();
    assert_eq!((normal.manager.port(), normal.script.port()), (7701, 7704));
    assert!(normal.manager.ip().is_loopback() && normal.script.ip().is_loopback());
    assert_eq!(normal.data, Path::new("/data/push-hack/data/braids"));
    assert_eq!(args(&[]).unwrap().data, normal.data);
    let moved = args(&["-config", "/x/hacks/braids/hack.json"]).unwrap();
    assert_eq!(moved.data, Path::new("/x/data/braids"));
    assert_eq!(args(&["-config", "hack.json"]).unwrap().data, normal.data);
    let other = args(&["--manager", "127.0.0.1:1", "-live", "127.0.0.1:2"]).unwrap();
    assert_eq!((other.manager.port(), other.script.port()), (1, 2));
    assert!(args(&["-version"]).is_none());
}

/// With MPE each finger on a pad has a channel of its own, 2 to 16, and says there how far up its pad it is (controller
/// 74) and how far sideways (pitch bend). Knob 4 is controller 74 too, and the touch strip is a pitch bend: on channel 1.
#[test]
fn a_finger_on_a_pad_is_no_knob_and_no_touch_strip() {
    let open = AtomicBool::new(true);
    let said = |kind: u8, channel: u8, number: u8, value: i32| {
        let mut data = [0; 12];
        (data[0], data[4]) = (channel, number);
        data[8..].copy_from_slice(&value.to_le_bytes());
        let got = Got::Event(Event::Fixed {
            kind,
            from: AT,
            data,
        });
        match hear(got, &open) {
            Some(Inside::News(n)) => Some(n),
            _ => None,
        }
    };
    let knob = News::Control { cc: 74, value: 1 };
    assert_eq!(said(kind::CONTROLLER, 0, 74, 1), Some(knob));
    assert_eq!(
        said(kind::PITCH_BEND, 0, 0, -8192),
        Some(News::Strip(-8192))
    );
    for finger in 1..16 {
        assert_eq!(said(kind::CONTROLLER, finger, 74, 100), None, "{finger}");
        assert_eq!(said(kind::PITCH_BEND, finger, 0, 300), None, "{finger}");
    }
}

/// The pads are played in Live then: the loop shall sleep.
#[test]
fn a_press_in_live_does_not_wake_the_loop() {
    let open = AtomicBool::new(false);
    let press = Event::Fixed {
        kind: kind::NOTE_ON,
        from: AT,
        data: [0, 36, 90, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    };
    assert!(hear(Got::Event(press), &open).is_none());
    open.store(true, Relaxed);
    assert!(hear(Got::Event(press), &open).is_some());
}

#[test]
fn what_was_not_taken_is_sent_again_if_nothing_is_newer() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS);
    let next = || m.posts.recv_timeout(WAIT).unwrap();
    *m.says.lock().unwrap() = vec![409, 503, 503];
    r.press(DRAW, 8);
    assert!(next().1 == plain(8));
    r.press(DRAW, 16); // newer than the one that failed
    assert!(next().1 == plain(16));
    assert!(next().1 == plain(16)); // again, and now 409: the screen is not ours
    assert!(m.posts.recv_timeout(Duration::from_millis(700)).is_err());
    *m.says.lock().unwrap() = vec![503];
    r.press(CARD, 1);
    let card = next();
    assert!(card.0 == "/api/surface/status" && next() == card);
    assert!(m.posts.recv_timeout(Duration::from_millis(700)).is_err());
}

#[test]
fn a_light_goes_out_only_when_it_changes_or_is_forgotten() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    let lamp = |value| (AT, Light::Pad { note: 36, value });
    say(&mut s, "focus");
    r.until(&FOCUS);
    r.push();
    for v in [2, 2, 0, 0, 2] {
        r.press(LIGHT, v);
    }
    for v in [2, 0, 2] {
        assert_eq!(r.lamps.recv_timeout(WAIT).unwrap(), lamp(v));
    }
    r.push(); // it has forgotten
    r.press(LIGHT, 2);
    assert_eq!(r.lamps.recv_timeout(WAIT).unwrap(), lamp(2));
    say(&mut s, "blur");
    r.until(&News::Blur);
    say(&mut s, "focus"); // Live had them
    r.until(&FOCUS);
    r.press(LIGHT, 2);
    r.press(LIGHT, 2);
    r.press(CARD, 1);
    r.until(&News::Control { cc: CARD, value: 1 });
    assert_eq!(r.lamps.try_iter().collect::<Vec<_>>(), [lamp(2)]);
    // Live painted over a pad beside the ones that it plays: the add-on sends its light again
    r.press(FORGET, 1);
    r.press(LIGHT, 2);
    assert_eq!(r.lamps.recv_timeout(WAIT).unwrap(), lamp(2));
}

/// An add-on for a plugin's window: how it got the screen, and if its part of the pads is its own.
#[test]
fn says_how_the_screen_came_and_what_of_the_pads_is_ours() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    let card = || loop {
        let (path, body) = m.posts.recv_timeout(WAIT).unwrap();
        if path == "/api/surface/status" {
            return String::from_utf8(body).unwrap();
        }
    };
    r.press(FLAGS, 1); // not ours: not heard
    let all = br#"{"device_view": true, "plugin_view": true, "region": true}"#;
    s.write_all(&[b"event: focus\ndata: ", &all[..], b"\n\n"].concat())
        .unwrap();
    assert_eq!(r.next(), News::Focus { device_view: true });
    r.press(FLAGS, 1);
    assert!(card().contains(r#"["plugin true","region true"]"#));
    say(&mut s, "blur");
    r.until(&News::Blur);
    say(&mut s, "focus"); // from Home, and with an older Push Display
    r.until(&FOCUS);
    r.press(FLAGS, 2);
    assert!(card().contains(r#"["plugin false","region false"]"#));
}

/// A pad and a button with the same number are two lights.
#[test]
fn each_light_is_remembered_for_itself() {
    let mut lit = Lit([None; 256]);
    for i in 0..128 {
        assert!(lit.change(Light::Pad { note: i, value: i }));
        assert!(lit.change(Light::Button {
            cc: i,
            value: 127 - i
        }));
    }
    for i in 0..128 {
        assert!(!lit.change(Light::Pad { note: i, value: i }));
        assert!(!lit.change(Light::Button {
            cc: i,
            value: 127 - i
        }));
    }
}

#[test]
fn of_many_cards_few_go_out_and_the_last_one_does() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut s, "focus");
    r.until(&FOCUS);
    let start = Instant::now();
    for v in 2..100 {
        r.press(CARD, v);
        r.press(CARD, v);
        thread::sleep(Duration::from_millis(7));
    }
    let mut got = vec![];
    while got.last() != Some(&json!({"app": "braids", "lines": ["99", ""]})) {
        let (path, body) = m.posts.recv_timeout(WAIT).unwrap();
        assert_eq!(path, "/api/surface/status");
        got.push(serde_json::from_slice(&body).unwrap());
    }
    let most = start.elapsed().as_millis() / CARD_PAUSE.as_millis() + 1;
    assert!(got.len() as u128 <= most, "{got:?}");
    r.press(CARD, 99);
    assert!(m.posts.recv_timeout(Duration::from_millis(700)).is_err());
    // a picture does not wait for the card
    r.press(CARD, 98);
    m.posts.recv_timeout(WAIT).unwrap();
    r.press(CARD, 97);
    r.press(DRAW, 8);
    assert_eq!(
        m.posts.recv_timeout(CARD_PAUSE / 2).unwrap().0,
        "/api/display/frame"
    );
    assert_eq!(m.posts.recv_timeout(WAIT).unwrap().0, "/api/surface/status");
}

#[test]
fn the_screen_can_be_given_away_and_asked_for() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut s, "focus");
    r.until(&FOCUS);
    let sent = || {
        let (path, body) = m.posts.recv_timeout(WAIT).unwrap();
        (path, serde_json::from_slice::<Value>(&body).unwrap())
    };
    for (cc, value, path, want) in [
        (LEAVE, 0, "leave", json!({"app": "braids", "to": "live"})),
        (LEAVE, 1, "leave", json!({"app": "braids", "to": "home"})),
        (OPEN, 0, "open", json!({"id": "braids"})),
        (INPUT, 0, "input", json!({"app": "braids", "input": false})),
    ] {
        r.press(cc, value);
        assert_eq!(sent(), (format!("/api/surface/{path}"), want));
    }
    // refused, or nobody there: not again, the screen can be somebody else's by then
    *m.says.lock().unwrap() = vec![503, 409];
    r.press(LEAVE, 0);
    r.press(LEAVE, 1);
    assert_eq!(
        (sent().1["to"].clone(), sent().1["to"].clone()),
        (json!("live"), json!("home"))
    );
    assert!(m.posts.recv_timeout(Duration::from_millis(700)).is_err());
}

#[test]
fn live_can_have_the_buttons_while_we_keep_the_screen() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    let lamp = |value| (AT, Light::Pad { note: 36, value });
    s.write_all(b"event: focus\ndata: {\"input\":true,\"device_view\":true}\n\n")
        .unwrap();
    let focus = News::Focus { device_view: true };
    assert_eq!(r.next(), focus);
    r.push();
    r.press(LIGHT, 2);
    assert_eq!(r.lamps.recv_timeout(WAIT).unwrap(), lamp(2));
    r.press(INPUT, 0);
    m.posts.recv_timeout(WAIT).unwrap();
    r.press(LIGHT, 3); // Live's now
    r.press(DRAW, 8); // still ours, and the press is heard
    assert_eq!(m.posts.recv_timeout(WAIT).unwrap().0, "/api/display/frame");
    r.press(INPUT, 1);
    r.until(&focus); // all lights again
    r.press(LIGHT, 2);
    assert_eq!(r.lamps.recv_timeout(WAIT).unwrap(), lamp(2));
    m.posts.recv_timeout(WAIT).unwrap();
    // refused: then we do not have them
    *m.says.lock().unwrap() = vec![409];
    r.press(INPUT, 0);
    m.posts.recv_timeout(WAIT).unwrap();
    // an answer that comes after the screen went
    say(&mut s, "blur");
    r.until(&News::Blur);
    r.tx.send(Inside::Input).unwrap();
    say(&mut s, "focus");
    assert_eq!(r.next(), FOCUS);
    assert!(r.news.recv_timeout(Duration::from_millis(100)).is_err());
}

#[test]
fn settings_are_kept_and_the_same_again_is_not_written() {
    let m = manager();
    let data = folder();
    let r = rig_in(m.addr, nobody(), data.clone(), json!({"grid": 1}));
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    say(&mut s, "focus");
    r.until(&FOCUS);
    r.press(SAVE_IT, 1); // what was loaded
    r.press(CARD, 1);
    r.until(&News::Control { cc: CARD, value: 1 });
    thread::sleep(Duration::from_millis(50));
    assert!(!data.exists());
    let until = |want: Value| {
        let end = Instant::now() + WAIT;
        while store::load(&data) != want {
            assert!(Instant::now() < end, "{want}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    r.press(SAVE_IT, 2);
    until(json!({"grid": 2}));
    for v in 3..60 {
        r.press(SAVE_IT, v);
    }
    until(json!({"grid": 59}));
    std::fs::remove_dir_all(&data).unwrap();
}

#[test]
fn the_web_page_asks_the_add_on_itself() {
    let m = manager();
    let port = nobody().port();
    let r = rig_at(m.addr, nobody(), folder(), Value::Null, Some(port));
    let send = |text: &str| {
        let end = Instant::now() + WAIT;
        loop {
            match TcpStream::connect(("127.0.0.1", port)) {
                Ok(mut s) => {
                    s.write_all(text.as_bytes()).unwrap();
                    return BufReader::new(s);
                }
                Err(e) => assert!(Instant::now() < end, "{e}"),
            }
        }
    };
    let ask = || {
        let mut all = String::new();
        let mut s = send("POST /api/x HTTP/1.1\r\nContent-Length: 7\r\n\r\n{\"a\":1}");
        s.read_to_string(&mut all).unwrap();
        assert!(
            all.starts_with("HTTP/1.1 200 ") && all.ends_with("\r\n\r\n{\"a\":1}"),
            "{all}"
        );
    };
    let mut page = send("GET /events HTTP/1.1\r\n\r\n");
    let mut hear = |want: &str| {
        let mut line = String::new();
        while line.trim_end() != want {
            line.clear();
            assert!(page.read_line(&mut line).unwrap() > 0);
        }
    };
    hear(": hello");
    let mut s = m.sessions.recv_timeout(WAIT).unwrap();
    ask(); // the screen is not ours: no picture
    hear(r#"data: {"asked":"/api/x"}"#);
    say(&mut s, "focus");
    r.until(&FOCUS);
    ask();
    let (path, body) = m.posts.recv_timeout(WAIT).unwrap();
    assert!(path == "/api/display/frame" && body == plain(64));
    assert!(m.posts.try_recv().is_err());
}

#[test]
fn a_bug_in_the_page_ends_only_that_request() {
    let r = rig(nobody(), nobody());
    let ask = |path: &str, until: Instant| {
        let (tx, rx) = sync_channel(1);
        let q = Request {
            path: path.into(),
            ..Request::default()
        };
        r.tx.send(Inside::Web(q, until, tx)).unwrap();
        rx.recv_timeout(WAIT).ok().map(|a| a.status)
    };
    let later = Instant::now() + WAIT;
    assert_eq!(ask("/bug", later), Some(500));
    assert_eq!(ask("/", later), Some(200));
    // the browser was told "no answer": it must not happen after that
    assert_eq!(ask("/", Instant::now()), None);
}

#[test]
fn the_port_of_the_page_is_in_hack_json() {
    let f = folder().join("hacks/braids");
    std::fs::create_dir_all(&f).unwrap();
    let path = f.join("hack.json");
    let port = |text: &str| {
        std::fs::write(&path, text).unwrap();
        let args = ["-config".to_owned(), path.to_str().unwrap().into()];
        read_args("braids", args.into_iter()).unwrap().web
    };
    assert_eq!(
        port(r#"{"port": 7712, "web_ui": {"label": "B", "path": "/"}}"#),
        Some(7712)
    );
    assert_eq!(
        port(r#"{"port": 7712, "shadow_ui": {"label": "B", "path": "/"}}"#),
        Some(7712)
    );
    for none in [
        r#"{"port": 7712}"#,
        r#"{"port": 0, "web_ui": {}}"#,
        r#"{"port": 99999, "web_ui": {}}"#,
        "no",
    ] {
        assert_eq!(port(none), None, "{none}");
    }
    assert_eq!(read_args("braids", std::iter::empty()).unwrap().web, None);
}

/// The add-on's own thread has something for the loop, also while the screen is not ours.
#[test]
fn a_thread_of_the_add_on_wakes_the_loop() {
    let m = manager();
    let r = rig(m.addr, nobody());
    let session = m.sessions.recv_timeout(WAIT).unwrap();
    let wake = r.wake.clone();
    thread::spawn(move || wake.wake()).join().unwrap();
    r.until(&News::Woken);
    let (path, body) = m.posts.recv_timeout(WAIT).unwrap();
    assert_eq!(path, "/api/surface/status");
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["lines"], json!(["WOKEN", ""]));
    r.wake.wake();
    r.until(&News::Woken); // each time again
    drop(session);
}

/// Not one news for each: a fast thread must not fill the queue of a slow add-on.
#[test]
fn many_wakes_are_one_news() {
    let (tx, rx) = channel();
    let wake = Wake::new(tx);
    (0..1000).for_each(|_| wake.clone().wake());
    assert_eq!(rx.try_iter().count(), 1);
    wake.taken();
    wake.wake();
    assert_eq!(rx.try_iter().count(), 1);
}
