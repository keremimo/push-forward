//! The layout on a Push without devices: a made-up Live, made-up routes of the plugins' part, a made-up
//! /proc with a Push app in it, and the screen file that the hook would make.

use super::super::ask::{Answer, Ask as Asks};
use super::super::surface::Event;
use super::super::tests::push_at;
use super::state::Place;
use super::*;
use crate::tests::go::until;
use crate::tests::part::Part;
use push_draw::decode;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::MetadataExt;
use tokio::sync::mpsc::Receiver;

/// What the plugins' part answers, and what it was asked.
struct Made {
    /// "find Vital", "match [..]", "open A.vst3 7", "rest w1", and each tell that had lines.
    asked: Vec<String>,
    find: (u16, Value),
    fits: (u16, Value),
    open: (u16, Value),
    tell: (u16, Value),
    /// To open a window takes until this is false again.
    hold: bool,
}

struct Routes(Arc<Mutex<Made>>);

impl Asks for Routes {
    fn ask(&self, _: &str, path: &str, body: &[u8], _: Duration) -> Answer {
        let body: Value = serde_json::from_slice(body).unwrap_or_default();
        let field = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
        let mut made = lock(&self.0);
        let (said, answer) = match path {
            "/inside/presets/find" => (format!("find {}", field("plugin")), made.find.clone()),
            "/inside/presets/match" => (format!("match {}", field("values")), made.fits.clone()),
            "/inside/window/open" => {
                let said = format!("open {} {}", field("plugin"), field("device"));
                (said, made.open.clone())
            }
            "/inside/window/tell" if field("lines").is_empty() => {
                (String::new(), made.tell.clone())
            }
            "/inside/window/tell" => {
                let said = format!("tell {} {}", field("window"), field("lines"));
                (said, made.tell.clone())
            }
            "/inside/window/rest" => (format!("rest {}", field("window")), (200, json!({}))),
            _ => (
                format!("? {path}"),
                (404, json!({"error": "no such route"})),
            ),
        };
        if !said.is_empty() {
            made.asked.push(said);
        }
        drop(made);
        while path.ends_with("/open") && lock(&self.0).hold {
            sleep(Duration::from_millis(5));
        }
        Ok((answer.0, answer.1.to_string().into_bytes()))
    }
}

/// What Live says: `data` of device.plugins and of device.params. Null: an error.
#[derive(Default)]
struct Live {
    plugins: Value,
    params: Value,
}

fn script(says: Arc<Mutex<Live>>) -> SocketAddr {
    let live = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = live.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut to in live.incoming().map_while(Result::ok) {
            let mut line = String::new();
            let read = to.try_clone().map(BufReader::new);
            let _ = read.and_then(|mut read| read.read_line(&mut line));
            let asked: Value = serde_json::from_str(&line).unwrap_or_default();
            let data = match asked["cmd"].as_str() {
                Some("plugins") => lock(&says).plugins.clone(),
                Some("params") => lock(&says).params.clone(),
                _ => Value::Null,
            };
            let answer = match data.is_null() {
                true => json!({"ok": false, "error": "no_selection"}),
                false => json!({"ok": true, "data": data}),
            };
            let _ = to.write_all(format!("{answer}\n").as_bytes());
        }
    });
    at
}

struct Bench {
    p: Arc<Push>,
    made: Arc<Mutex<Made>>,
    live: Arc<Mutex<Live>>,
    _part: Part,
}

fn vital() -> Value {
    json!({"path": [0], "name": "Bass", "plugin": "Vital"})
}

fn open_window() -> Value {
    json!({"phase": "open", "step": "", "error": "", "width": 1200, "height": 700,
        "over": false, "rests": false})
}

/// `hook`: the Push app runs with a hook that knows regions, or with an older one. None: no Push app.
fn bench(hook: Option<bool>) -> Bench {
    let made = Arc::new(Mutex::new(Made {
        asked: Vec::new(),
        find: (
            200,
            json!({"bundle": "A.vst3", "devices": [7], "presets": [], "undo": null}),
        ),
        fits: (200, json!({"fits": [], "sure": false, "busy": []})),
        open: (200, json!({"window": "w1", "over": false})),
        tell: (200, open_window()),
        hold: false,
    }));
    let live = Arc::new(Mutex::new(Live {
        plugins: json!({"track": 0, "name": "Bass", "plugins": [vital()]}),
        params: json!({"params": [
            {"name": "Device On", "v": 1, "min": 0, "max": 1},
            {"name": "Cutoff", "v": 5, "min": 0, "max": 10},
        ]}),
    }));
    let bridge = script(live.clone());
    let routes = Routes(made.clone());
    let (p, part) = push_at(Box::new(routes), |_| {}, |at| at.bridge = bridge);
    // the screen file, as the hook makes it: Live's picture is shown, all is black
    let head = [0x5055_5348u32, 1, 0, 1].map(u32::to_le_bytes).concat();
    let pixels = vec![0; 2 * new_frame().len()];
    fs::write(p.at.display.join("framebuf"), [head, pixels].concat()).unwrap();
    if let Some(knows) = hook {
        let file = p.at.etc.join("push_hook.so");
        let mut bytes = b"a hook ".to_vec();
        bytes.extend_from_slice(if knows {
            push_screen::CAN_REGION
        } else {
            b"old"
        });
        fs::write(&file, bytes).unwrap();
        let inode = fs::metadata(&file).unwrap().ino();
        let process = p.at.proc.join("900");
        fs::create_dir_all(&process).unwrap();
        fs::write(process.join("comm"), "Push3\n").unwrap();
        let line = format!("7f00-7f01 r-xp 0 fd:01 {inode} {}\n", file.display());
        fs::write(process.join("maps"), line).unwrap();
    }
    p.set_filter(false, Pass::default());
    // Push shows its device view, as its light says
    p.push_lights(CC_DEVICE_VIEW.into(), 127);
    let worker = p.clone();
    std::thread::spawn(move || worker.run_surface());
    Bench {
        p,
        made,
        live,
        _part: part,
    }
}

impl Bench {
    fn asked(&self) -> Vec<String> {
        lock(&self.made).asked.clone()
    }

    /// How often.
    fn count(&self, what: &str) -> usize {
        self.asked().iter().filter(|a| *a == what).count()
    }

    #[track_caller]
    fn hears(&self, what: &str) {
        let heard = || self.asked().iter().any(|a| a == what);
        if !wait(heard) {
            panic!("never asked: {what:?}. Asked: {:?}", self.asked());
        }
    }

    fn state<T>(&self, f: impl FnOnce(&State) -> T) -> T {
        f(&lock(&self.p.window.0))
    }

    fn select(&self, name: &str) {
        let now = json!({"track": 0, "device": 1, "name": name});
        self.p.selected(&now);
    }

    fn press(&self, cc: u8) {
        self.p.button(0, cc, 127);
        self.p.button(0, cc, 0);
    }

    /// A plugin is selected, Push shows its device view, and Device View was pressed again.
    #[track_caller]
    fn open(&self) {
        self.select("Bass");
        self.p.window_wanted();
        assert!(self.p.window.active());
        until("its window", || self.state(|s| s.open));
        // and its program knows where the part and the mouse are: the next lines are alone
        until("the first lines went", || !self.state(|s| s.waits()));
    }

    #[track_caller]
    fn closes(&self) {
        until("the layout closes", || !self.p.window.active());
        until("Live has the buttons", || !self.p.intercept());
        until("Live has the screen", || {
            self.p.mode() == super::super::LIVE
        });
    }

    fn line(&self) -> String {
        self.state(|s| s.line.clone())
    }

    /// The colour on the screen there. None: Live's picture is shown.
    fn pixel(&self, x: i32, y: i32) -> Option<(u8, u8, u8)> {
        let mut frame = new_frame();
        let mode = self.p.screen.read(&mut frame)?;
        let mut canvas = Canvas::new(FRAME_W, FRAME_H);
        decode(&frame, &mut canvas);
        let at = canvas.get(x, y);
        (mode == super::super::OURS).then_some((at.r, at.g, at.b))
    }

    /// As the kernel gives it.
    fn note(&self, note: u8, velocity: u8) {
        let kind = if velocity > 0 {
            kind::NOTE_ON
        } else {
            kind::NOTE_OFF
        };
        self.p
            .fixed(kind, &[1, note, velocity, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    fn controller(&self, channel: u8, number: u8, value: u8) {
        let data = [channel, 0, 0, 0, number, 0, 0, 0, value, 0, 0, 0];
        self.p.fixed(kind::CONTROLLER, &data);
    }
}

fn wait(done: impl Fn() -> bool) -> bool {
    within(Duration::from_secs(10), done)
}

fn within(limit: Duration, done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > limit {
            return false;
        }
        sleep(Duration::from_millis(5));
    }
    true
}

/// A picture of the window in one colour, in a file as the window's program writes it.
fn picture(b: &Bench, (red, green, blue): (u8, u8, u8), count: u32) -> Arc<File> {
    let path = b.p.at.etc.join("strip");
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .unwrap();
    let head = Head {
        count,
        x: 0,
        y: 0,
        zoom: 100,
        width: 1200,
        height: 700,
        over: false,
    };
    let pixels = [blue, green, red, 0].repeat(strip::PIXELS / 4);
    strip::show(&file, head, &pixels).unwrap();
    Arc::new(file)
}

/// As `picture`, with the columns 100 to 109 of the screen's part in blue.
fn striped(b: &Bench, count: u32) -> Arc<File> {
    let file = picture(b, (255, 0, 0), count);
    let mut pixels = Vec::new();
    let head = strip::read(&file, &mut pixels).unwrap();
    for row in pixels.chunks_exact_mut(strip::WIDE * 4) {
        let from = (strip::MORE.0 + 100) * 4;
        for pixel in row[from..from + 40].chunks_exact_mut(4) {
            pixel.copy_from_slice(&[255, 0, 0, 0]);
        }
    }
    strip::show(&file, head, &pixels).unwrap();
    file
}

#[test]
fn the_picture_goes_with_the_part_before_the_next_one_comes() {
    let b = bench(Some(true));
    b.open();
    let red = |at: Option<(u8, u8, u8)>| at.is_some_and(|(r, _, b)| r > 200 && b < 40);
    let blue = |at: Option<(u8, u8, u8)>| at.is_some_and(|(r, _, b)| r < 40 && b > 200);
    b.p.app.strip.set(Some(striped(&b, 2)));
    until("the window's picture", || blue(b.pixel(105, 40)));
    assert!(red(b.pixel(99, 40)) && red(b.pixel(110, 40)));
    // the pointer goes right, into the edge: 332 pixels, so the part goes 12 with it
    b.p.button(0, CC_ENCODER_1, 63);
    b.p.button(0, CC_ENCODER_1, 20);
    // in one request or in two: the knob turned twice
    until("the program hears of the new part", || {
        b.asked().iter().any(|a| a.contains("strip 12 0 100\n"))
    });
    assert_eq!(b.state(|s| s.place.pointer), (812, 80));
    // the program has not made a picture of that part yet. The one that is there is 12 pixels
    // further left, and the pointer is where it is
    until("the picture went with it", || blue(b.pixel(88, 40)));
    assert!(red(b.pixel(87, 40)) && blue(b.pixel(97, 40)) && red(b.pixel(98, 40)));
    assert_eq!(b.pixel(800, 80), Some((0, 0, 0)), "the tip of the pointer");
    // what it has more than the screen is at the right edge now, not black
    assert!(red(b.pixel(959, 40)));
}

#[test]
fn what_live_keeps_and_what_the_layout_takes() {
    let with = pass(true);
    assert_eq!((with.pads, with.region), (false, Some(REGION)));
    let has = |pass: &Pass, cc: u8| pass.ccs >> cc & 1 == 1;
    for cc in [
        CC_PLAY,
        CC_RECORD,
        CC_NOTE,
        CC_SESSION,
        CC_UNDO,
        CC_TEMPO,
        CC_SCENE_18,
    ] {
        assert!(has(&with, cc), "{cc}");
    }
    // ours, or nobody's while the window shows: never two meanings for one press
    let ours = [
        CC_DEVICE_VIEW,
        CC_HELP,
        CC_SHIFT,
        CC_JOG_WHEEL,
        CC_JOG_PRESS,
    ];
    let knobs = CC_ENCODER_1..=CC_ENCODER_8;
    let below = CC_SCREEN_BOT_1..=CC_SCREEN_BOT_8;
    for cc in ours.into_iter().chain(knobs).chain(below) {
        assert!(!has(&with, cc), "{cc}");
    }
    assert!(!has(&with, CC_MIXER_VIEW) && !has(&with, CC_SETTINGS));
    // an older hook cannot share the pads: Live has them all
    let without = pass(false);
    assert_eq!((without.pads, without.region), (true, None));
    assert_eq!(without.ccs, with.ccs);
    // the four pads at the bottom right: the stick is the corner of the Push
    let notes: Vec<u8> = region_notes().collect();
    assert_eq!(notes, [42, 43, 50, 51]);
    assert_eq!(
        (NOTES.left, NOTES.stick, NOTES.scroll, NOTES.right),
        (42, 43, 50, 51)
    );
    let lit: Vec<u8> = PADS_LIT.iter().map(|(note, _)| *note).collect();
    assert!(notes.iter().all(|note| lit.contains(note)) && lit.len() == notes.len());
}

#[test]
fn device_view_again_opens_the_window_and_once_more_gives_push_back() {
    let b = bench(Some(true));
    b.select("Bass");
    // Push shows another view: the press is Push's alone
    b.p.push_lights(CC_DEVICE_VIEW.into(), 20);
    b.press(CC_DEVICE_VIEW);
    sleep(Duration::from_millis(600));
    assert!(!b.p.window.active() && b.asked().is_empty());
    // now it shows its device view, as its light says, and the press comes again
    b.p.push_lights(CC_DEVICE_VIEW.into(), 127);
    b.press(CC_DEVICE_VIEW);
    until("the layout", || b.p.window.active());
    assert!(!b.p.with_surface(|_, io| io.live_owns()));
    assert!(b.p.surface_outside(), "no entry of Home, no app");
    let filter = b.p.filter().unwrap();
    assert!(filter.on());
    assert_eq!(filter.pass(), pass(true));
    b.hears("find Vital");
    b.hears("open A.vst3 7");
    // the program hears first where the part and the mouse are
    b.hears("tell w1 strip 0 0 100\nat 480 80\n");
    assert_eq!(b.line(), "");
    b.p.button(0, CC_ENCODER_1, 1);
    b.hears("tell w1 at 484 80\n");

    // the window's picture, with our mouse on it
    assert_eq!(b.pixel(5, 40), Some((0, 0, 0)));
    b.p.app.strip.set(Some(picture(&b, (255, 0, 0), 2)));
    let red = |at: Option<(u8, u8, u8)>| at.is_some_and(|(r, g, b)| r > 200 && g < 40 && b < 40);
    until("the window's picture", || red(b.pixel(5, 40)));
    assert_eq!(b.pixel(484, 80), Some((0, 0, 0)), "the tip of the pointer");
    // a new one of the plugin
    b.p.app.strip.set(Some(picture(&b, (0, 0, 255), 4)));
    until("the next picture", || {
        b.pixel(5, 40).is_some_and(|at| at.2 > 200)
    });

    // a pad that Live plays is no button of the mouse, and a finger that slides says so with a
    // controller on its own channel: that is no button of ours either
    b.note(36, 100);
    b.note(36, 0);
    b.note(41, 100);
    b.note(41, 0);
    b.controller(2, CC_SCREEN_BOT_4, 127);
    b.controller(2, 74, 90);
    sleep(Duration::from_millis(300));
    let pressed = |b: &Bench| b.asked().iter().filter(|a| a.contains("down")).count();
    assert_eq!(pressed(&b), 0, "{:?}", b.asked());
    // the pad left of the stick is the left button, for as long as a finger is on it
    b.note(42, 100);
    b.hears("tell w1 down 1\n");
    b.note(42, 0);
    b.hears("tell w1 up 1\n");
    // and the one above the stick the right one
    b.note(51, 100);
    b.hears("tell w1 down 3\n");
    b.note(51, 0);
    b.hears("tell w1 up 3\n");
    b.controller(0, CC_SCREEN_BOT_4, 127);
    until("HOLD", || b.count("tell w1 down 1\n") == 2);
    // knob 3 sets the speed of the stick, knob 4 how it grows
    let feel = b.state(|s| s.feel);
    b.p.button(0, CC_ENCODER_3, 12);
    b.p.button(0, CC_ENCODER_4, 116);
    let set = b.state(|s| s.feel);
    assert_eq!(
        (set.speed, set.curve),
        (feel.speed + 1, feel.curve - 1),
        "{set:?}"
    );

    // a mouse on the USB port is the same mouse, with a middle button
    b.p.window_mouse(mouse::Said::Down(mouse::Button::Middle));
    b.hears("tell w1 down 2\n");
    b.p.window_mouse(mouse::Said::Up(mouse::Button::Middle));
    b.hears("tell w1 up 2\n");

    // Device View once more: Push has its own view again, and nothing was pressed into Live
    b.press(CC_DEVICE_VIEW);
    b.closes();
    assert!(b.p.with_surface(|_, io| io.live_owns()));
    b.hears("rest w1");
    let touched = b.state(|s| s.touched);
    b.p.window_mouse(mouse::Said::Down(mouse::Button::Left));
    assert_eq!(
        b.state(|s| s.touched),
        touched,
        "no layout: the mouse is nothing"
    );
    let left = Place {
        pointer: (484, 80),
        part: (0, 0),
        zoom: 100,
    };
    until("its place is kept", || {
        places::place_of(&b.p.at.own, "A.vst3") == Some(left)
    });
    assert_eq!(b.pixel(5, 40), None, "Live's picture");

    // and again: the mouse is where the player left it
    sleep(Duration::from_millis(350)); // the press before is over for Push too
    b.press(CC_DEVICE_VIEW);
    until("the layout again", || b.p.window.active());
    b.hears("tell w1 strip 0 0 100\nat 484 80\n");
    assert_eq!(b.count("open A.vst3 7"), 2);
    assert_eq!(
        b.state(|s| s.feel),
        set,
        "the stick is as the player set it"
    );
}

#[test]
fn an_older_hook_leaves_all_pads_to_live() {
    let b = bench(Some(false));
    b.open();
    let filter = b.p.filter().unwrap();
    assert_eq!(filter.pass(), pass(false));
    assert!(b.state(|s| s.stick.is_none()));
    let said = b.state(|s| s.shot(None, Instant::now()).notice);
    assert!(said.contains("restart Live once"), "{said}");
    // a pad is a pad
    b.note(42, 100);
    b.note(42, 0);
    sleep(Duration::from_millis(100));
    b.p.button(0, CC_ENCODER_2, 1);
    b.hears("tell w1 at 480 76\n");
    assert!(
        !b.asked().iter().any(|a| a.contains("down")),
        "{:?}",
        b.asked()
    );
}

#[test]
fn nothing_opens_without_the_hook_in_the_push_app() {
    // no Push app at all
    let b = bench(None);
    b.select("Bass");
    b.p.window_wanted();
    assert!(!b.p.window.active());
    // a start left the hook out: nothing of ours would show, and Live would get each press too
    let process = b.p.at.proc.join("901");
    fs::create_dir_all(&process).unwrap();
    fs::write(process.join("comm"), "Push3\n").unwrap();
    let maps = "7f00-7f01 r-xp 0 fd:01 5 /opt/push3/Push3\n";
    fs::write(process.join("maps"), maps).unwrap();
    fs::write(process.join("environ"), "HOME=/root\0").unwrap();
    b.p.window_wanted();
    assert!(!b.p.window.active());
    assert!(b.asked().is_empty(), "{:?}", b.asked());
    assert!(b.p.with_surface(|_, io| io.live_owns()));
    assert!(!b.p.intercept());
}

fn post(b: &Bench, path: &str, body: Vec<u8>) -> axum::http::StatusCode {
    let router = match path.starts_with("/api/midi") {
        true => super::super::midi_http::routes(&b.p),
        false => super::super::display_http::routes(&b.p),
    };
    let ask = axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    let ask = ask.body(axum::body::Body::from(body)).unwrap();
    Part::ask(router, ask).status()
}

#[test]
fn who_takes_screen_or_buttons_by_the_old_routes_ends_the_layout_first() {
    use axum::http::StatusCode;
    let b = bench(Some(true));
    b.open();
    // a picture of somebody else never goes over the plugin's window
    let frame = vec![0; size_of::<Frame>()];
    let taken = post(&b, "/api/display/frame", frame.clone());
    assert_eq!(taken, StatusCode::CONFLICT);
    assert!(b.p.window.active());
    // an old hack opens itself: it takes the screen
    let mode = |mode: u32| json!({ "mode": mode }).to_string().into_bytes();
    assert_eq!(post(&b, "/api/display/mode", mode(2)), StatusCode::OK);
    assert!(!b.p.window.active());
    assert_eq!(b.p.mode(), super::super::OURS);
    assert!(!b.p.intercept(), "Live has the buttons until the hack asks");
    assert_eq!(b.p.filter().unwrap().pass(), Pass::default());
    b.hears("rest w1");
    assert_eq!(post(&b, "/api/display/frame", frame), StatusCode::OK);
    assert_eq!(post(&b, "/api/display/mode", mode(0)), StatusCode::OK);

    // or the buttons: it gets its own list, with nothing of the layout's in it
    b.open();
    let buttons = json!({"enabled": true, "pass_cc": [85]}).to_string();
    let took = post(&b, "/api/midi/filter", buttons.into_bytes());
    assert_eq!(took, StatusCode::OK);
    assert!(!b.p.window.active());
    let filter = b.p.filter().unwrap();
    let theirs = Pass {
        ccs: 1 << 85,
        pads: false,
        region: None,
    };
    assert!(filter.on());
    assert_eq!(filter.pass(), theirs);
    until("its program rests", || b.count("rest w1") == 2);
    let off = json!({"enabled": false, "pass_cc": []}).to_string();
    assert_eq!(
        post(&b, "/api/midi/filter", off.into_bytes()),
        StatusCode::OK
    );

    // a hack that gives back what it does not have: the layout does not go on with half of its things
    b.open();
    assert_eq!(post(&b, "/api/display/mode", mode(0)), StatusCode::OK);
    assert!(!b.p.window.active());
    assert_eq!(b.p.mode(), super::super::LIVE);
    assert!(!b.p.intercept());
    until("its program rests", || b.count("rest w1") == 3);
}

#[test]
fn nothing_opens_when_there_is_no_plugin_or_the_push_is_not_lives() {
    let b = bench(Some(true));
    // nothing is selected yet
    b.p.window_wanted();
    assert!(!b.p.window.active());
    // a device of Live's own
    b.select("Bass");
    lock(&b.live).plugins = json!({"track": 0, "name": "Bass", "plugins": []});
    b.p.window_wanted();
    assert!(!b.p.window.active());
    // Live does not answer
    lock(&b.live).plugins = Value::Null;
    b.p.window_wanted();
    assert!(!b.p.window.active());
    // somebody has the buttons: Home, an app, our list, an old hack
    lock(&b.live).plugins = json!({"track": 0, "name": "Bass", "plugins": [vital()]});
    b.p.set_filter(true, Pass::default());
    b.p.window_wanted();
    assert!(!b.p.window.active());
    assert!(b.asked().is_empty());
    assert_eq!(b.p.filter().unwrap().pass(), Pass::default());
    b.p.set_filter(false, Pass::default());
    // Push shows another view by now: Device View was pressed, and Mix right after
    b.p.push_lights(CC_DEVICE_VIEW.into(), 20);
    b.p.window_wanted();
    assert!(!b.p.window.active());
    assert!(b.asked().is_empty());
    // and now it can
    b.p.push_lights(CC_DEVICE_VIEW.into(), 127);
    b.p.window_wanted();
    assert!(b.p.window.active());
}

#[test]
fn the_screen_says_why_there_is_no_window() {
    let b = bench(Some(true));
    let off = "Edit live is off for this plugin. Turn it on in Push Manager, Plugins.";
    lock(&b.made).find = (409, json!({"error": off}));
    b.select("Bass");
    b.p.window_wanted();
    until("the reason", || b.line().contains("Edit live is off"));
    assert_eq!(b.line(), format!("{CANNOT}\n{off}"));
    assert!(b.p.window.active() && !b.state(|s| s.open));
    assert_eq!(b.asked(), ["find Vital", "find Bass"]);
    // the buttons still work: back to Live
    b.press(CC_SCREEN_BOT_8);
    b.closes();

    // a rack with two plugins: we do not choose
    let other = json!({"path": [1], "name": "Keys", "plugin": "Surge"});
    lock(&b.live).plugins = json!({"track": 0, "name": "Rack", "plugins": [vital(), other]});
    b.p.window_wanted();
    until("the rack", || b.line() == RACK);
    assert_eq!(b.asked().len(), 2, "nothing was asked for it");
    b.p.button(0, CC_HELP, 127);
    b.p.button(0, CC_HELP, 0);
    b.closes();
    assert!(b.p.surface_outside());

    // the plugins' part refuses: its own words, they say all
    let page = "This plugin's window cannot be shown here: a web page shows a plugin's window. Close it there first.";
    lock(&b.live).plugins = json!({"track": 0, "name": "Bass", "plugins": [vital()]});
    let mut made = lock(&b.made);
    made.find = (200, json!({"bundle": "A.vst3", "devices": [7]}));
    made.open = (409, json!({"error": page}));
    drop(made);
    b.p.window_wanted();
    until("the refusal", || b.line() == page);
    b.press(CC_SCREEN_BOT_8);
    b.closes();

    // the window ended with a reason
    let late = "The plugin did not open its window in time.";
    let mut made = lock(&b.made);
    made.open = (200, json!({"window": "w2", "over": false}));
    made.tell = (200, json!({"phase": "ended", "error": late}));
    drop(made);
    b.p.window_wanted();
    until("the end", || b.line() == format!("{CANNOT}\n{late}"));
    assert_eq!(b.count("open A.vst3 7"), 2, "not opened again");
}

#[test]
fn two_of_the_same_plugin_are_never_a_guess() {
    let b = bench(Some(true));
    lock(&b.made).find = (200, json!({"bundle": "A.vst3", "devices": [3, 5]}));
    // what Live shows of the selected one fits one of them
    lock(&b.made).fits = (200, json!({"fits": [5], "sure": true, "busy": []}));
    b.open();
    b.hears("match [[\"Cutoff\",0.5]]");
    b.hears("open A.vst3 5");
    b.press(CC_SCREEN_BOT_8);
    b.closes();

    // both fit: the screen says what to do
    lock(&b.made).fits = (200, json!({"fits": [3, 5], "sure": false, "busy": []}));
    b.p.window_wanted();
    until("the question", || b.line() == SAME);
    assert_eq!(b.count("open A.vst3 5"), 1);
    assert_eq!(b.count("open A.vst3 3"), 0);
    b.press(CC_SCREEN_BOT_8);
    b.closes();

    // a window keeps one of them, with a menu open: nobody can ask it, so that one comes first
    lock(&b.made).fits = (200, json!({"fits": [3, 5], "sure": false, "busy": [3]}));
    lock(&b.made).open = (200, json!({"window": "w3", "over": true}));
    b.p.window_wanted();
    b.hears("open A.vst3 3");
    until("the notice", || {
        b.state(|s| s.shot(None, Instant::now()).notice == MENU)
    });
}

#[test]
fn another_selection_home_and_a_web_page_close_it() {
    let b = bench(Some(true));
    b.open();
    // another device in Live
    b.select("Keys");
    b.closes();
    b.hears("rest w1");

    // Help held: Home, which has screen and buttons then
    b.open();
    b.p.button(0, CC_HELP, 127);
    until("Home", || !b.p.surface_outside());
    b.p.button(0, CC_HELP, 0);
    assert!(!b.p.window.active());
    assert_eq!(b.p.filter().unwrap().pass(), Pass::default());
    until("its program rests", || b.count("rest w1") == 2);
    // Help alone: back to Live
    b.p.button(0, CC_HELP, 127);
    b.p.button(0, CC_HELP, 0);
    until("Live", || b.p.surface_outside() && !b.p.intercept());

    // a page of ours wants the screen
    b.open();
    b.p.make_way();
    assert!(!b.p.window.active() && !b.p.intercept());
    until("its program rests", || b.count("rest w1") == 3);

    // a long time without a touch
    b.open();
    let long_ago = Instant::now().checked_sub(IDLE + Duration::from_secs(1));
    if let Some(long_ago) = long_ago {
        lock(&b.p.window.0).touched = long_ago;
        b.closes();
    }
}

#[test]
fn another_view_button_closes_it_and_reaches_push() {
    let b = bench(Some(true));
    b.open();
    b.press(CC_MIXER_VIEW);
    b.closes();
    b.hears("rest w1");
    // no Push app has an input here: the press is lost, and says so in the log. No panic
    sleep(Duration::from_millis(100));
    assert!(b.p.with_surface(|_, io| io.live_owns()));
}

#[test]
fn a_window_that_ends_without_a_reason_comes_again_twice() {
    let b = bench(Some(true));
    lock(&b.made).tell = (200, json!({"phase": "ended", "error": ""}));
    b.select("Bass");
    b.p.window_wanted();
    until("it gives up", || b.line() == CLOSED);
    assert_eq!(b.count("open A.vst3 7"), 1 + AGAIN as usize);
    sleep(Duration::from_millis(400));
    assert_eq!(b.count("open A.vst3 7"), 1 + AGAIN as usize, "and stays so");
    assert!(b.p.window.active() && !b.state(|s| s.open));
}

#[test]
fn a_question_of_the_plugin_away_from_its_window_is_shown() {
    let b = bench(Some(true));
    b.open();
    b.hears("tell w1 strip 0 0 100\nat 480 80\n");
    // the program found a window of the plugin in the middle of Live's screen
    let mut far = open_window();
    (far["width"], far["height"]) = (2000.into(), 1000.into());
    far["look"] = json!([1500, 900]);
    lock(&b.made).tell = (200, far);
    b.hears("tell w1 strip 1020 820 100\nat 1500 900\n");
    assert_eq!(b.state(|s| s.place.pointer), (1500, 900));
}

#[test]
fn a_window_that_was_put_to_rest_wakes_and_keeps_the_place() {
    let b = bench(Some(true));
    b.open();
    b.hears("tell w1 strip 0 0 100\nat 480 80\n");
    b.p.button(0, CC_ENCODER_1, 10);
    b.hears("tell w1 at 520 80\n");
    // the plugins' part put it to rest: a page wanted to open, or we were silent too long
    let mut rests = open_window();
    rests["rests"] = true.into();
    lock(&b.made).tell = (200, rests);
    until("it is asked for again", || b.count("open A.vst3 7") >= 2);
    lock(&b.made).tell = (200, open_window());
    // awake: it starts at the top left again, so it hears the place once more
    b.hears("tell w1 strip 0 0 100\nat 520 80\n");
    assert!(b.state(|s| s.open));
}

#[test]
fn closed_while_its_window_opens_the_program_still_rests() {
    let b = bench(Some(true));
    lock(&b.made).hold = true;
    b.select("Bass");
    b.p.window_wanted();
    b.hears("open A.vst3 7");
    // nobody knows the window's name yet
    b.press(CC_SCREEN_BOT_8);
    b.closes();
    assert_eq!(b.count("rest w1"), 0);
    lock(&b.made).hold = false;
    b.hears("rest w1");
    sleep(Duration::from_millis(100));
    assert_eq!(b.count("rest w1"), 1);
    assert!(!b.asked().iter().any(|a| a.starts_with("tell")));
}

// ---- an app shows the window, and we only open it for the app (host.rs)

const VIEWER: &str = "viewer";

/// A Push with an app for a plugin's window, which runs and is connected. It wants the corner of the pads.
fn with_viewer(hook: Option<bool>) -> (Bench, Receiver<Event>) {
    let b = bench(hook);
    let hack = b.p.at.hacks.join(VIEWER);
    fs::create_dir_all(&hack).unwrap();
    let text = r#"{"id":"viewer","name":"Viewer","port":7790,"surface":{"label":"VIEW","plugin_view":true}}"#;
    fs::write(hack.join("hack.json"), text).unwrap();
    let pass = Pass {
        ccs: 1 << CC_PLAY,
        pads: true,
        region: None,
    };
    let (_, events) =
        b.p.with_surface(|s, io| s.connect(io, VIEWER, pass, Some(REGION)));
    (b, events)
}

/// A POST of an app to a route of host.rs: status and answer.
fn host(b: &Bench, app: &str, path: &str, body: Value) -> (u16, Value) {
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("x-push-hack-app", app)
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let answer = Part::ask(host::routes(&b.p), request);
    let said = serde_json::from_slice(answer.body()).unwrap_or_default();
    (answer.status().as_u16(), said)
}

/// Who has the surface, and the selection whose window the app shows.
fn shown(b: &Bench) -> (Owner, Option<String>) {
    b.p.with_surface(|s, _| (s.owner().0, s.plugin_shown(VIEWER).map(String::from)))
}

#[test]
fn device_view_gives_the_window_to_its_app() {
    let (b, mut events) = with_viewer(Some(true));
    b.select("Bass");
    b.p.window_wanted();
    assert!(!b.p.window.active()); // not our own layout
    let (owner, key) = shown(&b);
    assert_eq!(owner, Owner::App);
    assert!(key.is_some_and(|key| key.ends_with("Bass")));
    // the corner is the app's, Live plays the other pads
    let pass = b.p.filter().unwrap().pass();
    assert_eq!((pass.pads, pass.region), (false, Some(REGION)));
    assert_eq!(pass.ccs, 1 << CC_PLAY);
    let (name, said) = events.try_recv().unwrap();
    assert_eq!(name, "focus");
    assert_eq!(said["plugin_view"], true);
    assert_eq!(said["region"], true);
    // the plugins' part is asked only when the app asks
    assert_eq!(b.asked(), [""; 0]);
    // another device in Live: the window is not the selection's any more
    b.select("Lead");
    until("Live has the surface", || shown(&b).0 == Owner::Outside);
    until("Live has the buttons", || !b.p.intercept());
    assert_eq!(events.try_recv().unwrap().0, "blur");
}

#[test]
fn an_app_with_an_older_hook_gets_no_pads() {
    let (b, mut events) = with_viewer(Some(false));
    b.select("Bass");
    b.p.window_wanted();
    assert_eq!(shown(&b).0, Owner::App);
    let pass = b.p.filter().unwrap().pass();
    assert_eq!((pass.pads, pass.region), (true, None)); // Live plays all of them
    assert_eq!(events.try_recv().unwrap().1["region"], false);
}

#[test]
fn without_its_app_the_window_is_our_own_layout() {
    let (b, _events) = with_viewer(Some(true));
    // the app has stopped
    let number =
        b.p.with_surface(|s, io| s.connect(io, VIEWER, Pass::default(), None).0);
    b.p.with_surface(|s, io| s.close(io, VIEWER, number));
    b.open();
    assert_eq!(shown(&b).0, Owner::Outside);
}

#[test]
fn the_app_opens_its_window_and_tells_it() {
    let (b, _events) = with_viewer(Some(true));
    let nothing = json!({});
    // only while it shows a plugin's window
    assert_eq!(host(&b, VIEWER, "/api/window/open", nothing.clone()).0, 409);
    b.select("Bass");
    b.p.window_wanted();
    assert_eq!(
        host(&b, "another", "/api/window/open", nothing.clone()).0,
        409
    );
    assert_eq!(b.asked(), [""; 0]);
    let (status, opened) = host(&b, VIEWER, "/api/window/open", nothing.clone());
    assert_eq!(status, 200);
    assert_eq!(
        opened,
        json!({"window": "w1", "bundle": "A.vst3", "over": false})
    );
    assert_eq!(b.asked(), ["find Vital", "open A.vst3 7"]);
    let lines = json!({"window": "w1", "lines": "at 10 20\n"});
    let (status, said) = host(&b, VIEWER, "/api/window/tell", lines.clone());
    assert_eq!(status, 200);
    assert_eq!(
        (&said["phase"], &said["width"]),
        (&json!("open"), &json!(1200))
    );
    assert!(said["picture"].is_null()); // the plugins' part has no picture yet
    assert_eq!(b.count("tell w1 at 10 20\n"), 1);
    assert_eq!(
        host(&b, "another", "/api/window/tell", lines.clone()).0,
        409
    );
    assert_eq!(b.count("tell w1 at 10 20\n"), 1);
    // the picture: a file of this process, and which one it is
    let file = picture(&b, (255, 0, 0), 2);
    b.p.app.strip.set(Some(file.clone()));
    let (_, said) = host(
        &b,
        VIEWER,
        "/api/window/tell",
        json!({"window": "w1", "lines": ""}),
    );
    let path = said["picture"]["path"].as_str().unwrap();
    assert!(path.starts_with(&format!("/proc/{}/fd/", std::process::id())));
    let is = file.metadata().unwrap();
    assert_eq!(said["picture"]["inode"], is.ino());
    assert_eq!(said["picture"]["device"], is.dev());
    if cfg!(target_os = "linux") {
        let mut pixels = Vec::new();
        let read = strip::read(&File::open(path).unwrap(), &mut pixels);
        assert_eq!(read.map(|head| head.count), Some(2));
    }
    // a window at rest has no picture for the app
    lock(&b.made).tell.1["rests"] = json!(true);
    let (_, said) = host(
        &b,
        VIEWER,
        "/api/window/tell",
        json!({"window": "w1", "lines": ""}),
    );
    assert!(said["picture"].is_null());
}

#[test]
fn the_app_hears_why_there_is_no_window() {
    let (b, _events) = with_viewer(Some(true));
    b.select("Bass");
    b.p.window_wanted();
    lock(&b.made).open = (
        409,
        json!({"error": "Close the plugin's window in the page first."}),
    );
    let (status, said) = host(&b, VIEWER, "/api/window/open", json!({}));
    assert_eq!(status, 200);
    let why = said["error"].as_str().unwrap();
    assert!(
        why.starts_with(CANNOT) && why.contains("in the page first"),
        "{why}"
    );
    assert!(said["window"].is_null());
    // a rack with two plugins: no guess
    lock(&b.live).plugins["plugins"] = json!([vital(), vital()]);
    let (_, said) = host(&b, VIEWER, "/api/window/open", json!({}));
    assert_eq!(said["error"], RACK);
    // the window's program says why it ended
    lock(&b.made).tell = (
        200,
        json!({"phase": "ended", "error": "The plugin has no window."}),
    );
    let (_, said) = host(
        &b,
        VIEWER,
        "/api/window/tell",
        json!({"window": "w1", "lines": ""}),
    );
    let why = said["error"].as_str().unwrap();
    assert!(
        why.starts_with(CANNOT) && why.ends_with("The plugin has no window."),
        "{why}"
    );
    // the plugins' part does not know the window any more: it has ended, and the app opens it again
    lock(&b.made).tell = (404, json!({"error": "no such window"}));
    let (status, said) = host(
        &b,
        VIEWER,
        "/api/window/tell",
        json!({"window": "w1", "lines": ""}),
    );
    assert_eq!((status, &said["phase"]), (200, &json!("ended")));
}

#[test]
fn a_window_rests_when_its_app_goes() {
    let (b, _events) = with_viewer(Some(true));
    b.select("Bass");
    b.p.window_wanted();
    host(&b, VIEWER, "/api/window/open", json!({}));
    // not a window that we did not give
    let (_, said) = host(&b, VIEWER, "/api/window/rest", json!({"window": "w9"}));
    assert_eq!(said["ok"], false);
    assert_eq!(b.count("rest w9"), 0);
    // Device View again: Push's own view of the plugin, and nobody looks at the window
    std::thread::sleep(Duration::from_millis(350)); // not the press that opened it
    b.press(CC_DEVICE_VIEW);
    until("Live has the surface", || shown(&b).0 == Owner::Outside);
    b.hears("rest w1");
    // and once only: the app says it too, late
    let (_, said) = host(&b, VIEWER, "/api/window/rest", json!({"window": "w1"}));
    assert_eq!(said["ok"], false);
    assert_eq!(b.count("rest w1"), 1);
    // the app itself says it
    b.p.window_wanted();
    assert_eq!(shown(&b).0, Owner::App);
    host(&b, VIEWER, "/api/window/open", json!({}));
    let (_, said) = host(&b, VIEWER, "/api/window/rest", json!({"window": "w1"}));
    assert_eq!(said["ok"], true);
    assert_eq!(b.count("rest w1"), 2);
}

#[test]
fn a_window_that_opens_for_an_app_that_went_rests_at_once() {
    let (b, _events) = with_viewer(Some(true));
    b.select("Bass");
    b.p.window_wanted();
    lock(&b.made).hold = true;
    let asks = b.p.clone();
    let opened = std::thread::spawn(move || {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/api/window/open")
            .header("x-push-hack-app", VIEWER)
            .body(axum::body::Body::from("{}"))
            .unwrap();
        Part::ask(host::routes(&asks), request).status().as_u16()
    });
    b.hears("open A.vst3 7");
    // the app gives the surface away while the window opens
    b.p.with_surface(|s, io| s.leave(io, VIEWER, false))
        .unwrap();
    lock(&b.made).hold = false;
    assert_eq!(opened.join().unwrap(), 409);
    b.hears("rest w1");
}

/// An old hack takes the screen by itself: the app's window ends first, as our own layout does.
#[test]
fn the_apps_window_gives_way_to_an_old_hack() {
    let (b, mut events) = with_viewer(Some(true));
    b.select("Bass");
    b.p.window_wanted();
    host(&b, VIEWER, "/api/window/open", json!({}));
    assert!(b.p.surface().may_take("").is_ok());
    b.p.window_gives_way();
    assert_eq!(shown(&b).0, Owner::Outside);
    b.hears("rest w1");
    assert_eq!(events.try_recv().unwrap().0, "focus");
    assert_eq!(events.try_recv().unwrap().0, "blur");
}
