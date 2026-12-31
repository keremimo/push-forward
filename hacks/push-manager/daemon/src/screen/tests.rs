//! Shared by the tests of the screens: a Push without devices, and what crates/compare recorded from Go.

use super::ask::{Answer, Ask};
use super::*;
use crate::tests::go::until;
use crate::tests::part::Part;
use push_midi::buttons::{CC_NOTE, CC_SESSION};
use serde_json::Value;
use std::io::ErrorKind;

/// Nobody answers.
pub struct Nobody;

impl Ask for Nobody {
    fn ask(&self, _: &str, _: &str, _: &[u8], _: Duration) -> Answer {
        Err(ErrorKind::NotFound.into())
    }
}

pub fn push() -> (Arc<Push>, Part) {
    push_with(Box::new(Nobody), |_| {})
}

pub fn push_with(ask: Box<dyn Ask>, change: impl FnOnce(&mut Value)) -> (Arc<Push>, Part) {
    push_at(ask, change, |_| {})
}

pub fn push_at(
    ask: Box<dyn Ask>,
    change: impl FnOnce(&mut Value),
    place: impl FnOnce(&mut At),
) -> (Arc<Push>, Part) {
    let part = Part::with(|hello| {
        hello["version"] = "1.2.3".into();
        change(hello);
    });
    let top = std::fs::canonicalize(&part.folder.0).unwrap();
    let dir = |name: &str| {
        let dir = top.join("screen").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let mut at = At {
        own: dir("own"),
        display: dir("display"),
        proc: dir("proc"),
        hacks: dir("hacks"),
        etc: dir("etc"),
        scripts: dir("scripts"),
        vst3: dir("vst3"),
        icons: dir("icons"),
        bridge: SocketAddr::from(([127, 0, 0, 1], 9)),
        catalog: 9,
        ports: || Ok(Vec::new()),
    };
    place(&mut at);
    (Push::new(part.app.clone(), at, ask), part)
}

/// Lines of a file in crates/compare/rec.
pub fn recording(file: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../../crates/compare/rec/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(path).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// FNV-1a, as in the recordings.
pub fn hash(bytes: impl IntoIterator<Item = u8>) -> String {
    let step = |h: u64, b: u8| (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    format!("{:016x}", bytes.into_iter().fold(0xcbf29ce484222325, step))
}

pub fn hash_canvas(c: &push_draw::Canvas) -> String {
    hash(c.pixels().iter().flat_map(|p| [p.r, p.g, p.b, p.a]))
}

fn check(case: &str, c: &push_draw::Canvas, end: &Value) -> usize {
    let mut frame = new_frame();
    push_draw::encode_fit(c, &mut frame);
    // Go paints messages line by line, so what is empty differs. On the screen it is black
    if !case.starts_with("message/") {
        assert_eq!(hash_canvas(c), end[1], "{case}");
    }
    if !end[2].is_null() {
        assert_eq!(hash(frame.iter().copied()), end[2], "{case}");
    }
    1
}

/// Home and messages.
/// The worker sleeps without the lock of the surface: routes and buttons need it.
#[test]
fn the_worker_waits_without_the_lock() {
    let (p, _part) = push();
    std::thread::spawn({
        let p = p.clone();
        move || p.run_surface()
    });
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(p.surface.try_lock().is_ok());
    }
}

#[test]
fn same_pictures_as_go() {
    let canvas = || push_draw::Canvas::new(push_draw::FRAME_W, push_draw::FRAME_H);
    let (mut case, mut drawn, mut seen) = (String::new(), None, [0; 2]);
    let mut home = home::View::default();
    for line in recording("screens.txt") {
        let v = &line[1];
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        match line[0].as_str().unwrap() {
            "case" => (case, drawn) = (text(v), None),
            "input" if case.starts_with("Home/") => {
                home = home_view(v);
                let mut c = canvas();
                home::render(&mut c, &home);
                drawn = Some((0, c));
            }
            "homeLEDs" => {
                let (pads, ccs) = home::lights(&home);
                assert_eq!(
                    serde_json::json!([pads, ccs]),
                    serde_json::json!([v, line[2]]),
                    "{case}"
                );
            }
            // "splash/": the start picture is gone, its cases are not drawn
            "input" if case.starts_with("message/") && v.is_array() => {
                let one = |l: &Value| (text(&l["Text"]), l["Scale"].as_i64().unwrap_or(0) as i32);
                let lines: Vec<_> = v.as_array().unwrap().iter().map(one).collect();
                drawn = Some((1, osd::picture(&lines)));
            }
            "end" => {
                if let Some((kind, c)) = drawn.take() {
                    seen[kind] += check(&case, &c, &line);
                }
            }
            _ => {}
        }
    }
    assert_eq!(seen, [23, 6]);
}

fn home_view(v: &Value) -> home::View {
    let entry = |v: &Value| {
        let text = |key: &str| v[key].as_str().unwrap_or("").to_string();
        let yes = |key: &str| v[key] == true;
        let two = |key: &str| [0, 1].map(|i| v[key][i].as_str().unwrap_or("").to_string());
        home::Entry {
            id: text("ID"),
            label: text("Label"),
            app: yes("App"),
            color: text("Color"),
            star: yes("Star"),
            first: yes("Super"),
            has_device_view: yes("HasDeviceView"),
            device_view: yes("DeviceView"),
            session_button: false,
            about: two("About"),
            running: yes("Running"),
            starting: yes("Starting"),
            status: two("Status"),
        }
    };
    home::View {
        entries: v["Entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(entry)
            .collect(),
        cursor: v["Cursor"].as_u64().unwrap_or(0) as usize,
        last: v["Last"].as_str().unwrap_or("").into(),
        notice: v["Notice"].as_str().unwrap_or("").into(),
        load: None,
    }
}

/// How the monitor names what comes in.
#[test]
fn same_words_as_go() {
    let mut seen = 0;
    for line in recording("monitor.txt").iter().filter(|l| l[0] == "event") {
        let hex = line[3].as_str().unwrap();
        let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        let data: Vec<u8> = (0..hex.len()).step_by(2).map(byte).collect();
        assert_eq!(decode::text(&data), line[4], "{line}");
        seen += 1;
    }
    assert_eq!(seen, 1542);
}

/// From hack.json, the presses on the Push and Push3's lights, to the app.
#[test]
fn session_button_opens_its_app() {
    let (p, _part) = push();
    let hack = p.at.hacks.join("song");
    std::fs::create_dir_all(&hack).unwrap();
    let text = r#"{"id":"song","name":"Song","port":7790,"surface":{"label":"SONG","session_button":true}}"#;
    std::fs::write(hack.join("hack.json"), text).unwrap();
    p.set_filter(false, Pass::default());
    let worker = p.clone();
    std::thread::spawn(move || worker.run_surface());
    let (_, events) = p.with_surface(|s, io| s.connect(io, "song", Pass::default(), None));
    let press = |cc, time| {
        p.button(0, cc, 127);
        std::thread::sleep(Duration::from_millis(time));
        p.button(0, cc, 0);
    };
    let events = Mutex::new(events);
    let hears = |want: &str| until(want, || lock(&events).try_recv().is_ok_and(|e| e.0 == want));
    p.push_lights(CC_NOTE.into(), 127);
    press(CC_SESSION, 20);
    p.push_lights(CC_NOTE.into(), 14);
    p.push_lights(CC_SESSION.into(), 127);
    press(CC_SESSION, 20);
    hears("focus");
    p.button(0, CC_NOTE, 127); // as in Live: at the press
    hears("blur");
    p.button(0, CC_NOTE, 0);
    assert_eq!(p.pad_mode(), CC_NOTE);
    // held, or with a pad: Live's, though the app was last
    let nothing = || {
        std::thread::sleep(Duration::from_millis(200));
        assert!(p.surface_outside() && lock(&events).try_recv().is_err());
    };
    press(CC_SESSION, 350);
    nothing();
    p.button(0, CC_SESSION, 127);
    p.surface_pad(40, 90);
    p.button(0, CC_SESSION, 0);
    nothing();
    press(CC_SESSION, 20);
    hears("focus");
    assert!(!p.surface_outside());
}

fn drawn(v: &home::View) -> push_draw::Canvas {
    let mut c = push_draw::Canvas::new(push_draw::FRAME_W, push_draw::FRAME_H);
    home::render(&mut c, v);
    c
}

/// Where two pictures differ: from x, y to x, y.
fn differs(a: &push_draw::Canvas, b: &push_draw::Canvas) -> Option<[usize; 4]> {
    let all = a.pixels().iter().zip(b.pixels()).enumerate();
    all.filter(|(_, (a, b))| a != b).fold(None, |r, (i, _)| {
        let (x, y) = (i % push_draw::FRAME_W, i / push_draw::FRAME_W);
        let [x1, y1, x2, y2] = r.unwrap_or([x, y, x, y]);
        Some([x1.min(x), y1.min(y), x2.max(x), y2.max(y)])
    })
}

/// A bar in the bottom row, left of LIVE. It grows with the load, and changes nothing else.
#[test]
fn home_shows_how_full_live_is() {
    let load = |average, peak| home::View {
        load: Some(home::Load { average, peak }),
        ..Default::default()
    };
    let (none, low) = (drawn(&home::View::default()), drawn(&load(5, 5)));
    let [x1, y1, x2, y2] = differs(&none, &low).expect("a bar");
    assert!(
        x1 >= 720 && x2 < 840 && y1 > 142 && y2 < 160,
        "{x1} {y1} {x2} {y2}"
    );
    let wide = |average| {
        let c = drawn(&load(average, average));
        let row = &c.pixels()[(y1 + 1) * push_draw::FRAME_W..][x1..=x2];
        let fill = row[0];
        row.iter().take_while(|p| **p == fill).count()
    };
    assert!(wide(50) > wide(25) + 20 && wide(90) > wide(50) + 30);
    // more than full is full
    assert_eq!(differs(&drawn(&load(100, 100)), &none).unwrap()[2], x2);
    let _ = drawn(&load(255, 255));
    // each step has a colour of its own, a peak that is too much is red too
    let color =
        |average, peak| drawn(&load(average, peak)).pixels()[(y1 + 1) * push_draw::FRAME_W + x1];
    let (good, much, full) = (color(30, 30), color(60, 60), color(85, 85));
    assert!(good != much && much != full && full != good);
    assert_eq!(color(30, 100), full);
}

/// Live's script, once for each answer in the list. "": it does not answer in time.
fn script(answers: &'static [&'static str]) -> SocketAddr {
    use std::io::{BufRead, BufReader, Write};
    let all = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = all.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for answer in answers {
            let (mut to, _) = all.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&to).read_line(&mut line).unwrap();
            assert!(line.contains(r#""ns":"usage""#), "{line}");
            match *answer {
                "" => held.push(to),
                answer => writeln!(to, "{answer}").unwrap(),
            }
        }
        std::thread::sleep(Duration::from_secs(30)); // later ones wait
    });
    at
}

const FULL_17: &str = r#"{"id":1,"ok":true,"data":{"average":16.6,"peak":20.4,"tracks":[]}}"#;

#[test]
fn the_meter_reads_only_for_home() {
    let at = script(&[FULL_17, FULL_17, "", "", ""]);
    let (p, _part) = push_at(Box::new(Nobody), |_| {}, |here| here.bridge = at);
    assert!(!meter::step(&p)); // Live has the screen: nobody is asked
    p.with_surface(|s, io| s.gesture(io, 1));
    assert!(!p.surface_outside());
    let seen = || p.with_surface(|s, io| s.view(io)).load;
    assert_eq!(seen(), None);
    let full = Some(home::Load {
        average: 17,
        peak: 20,
    });
    assert!(meter::step(&p));
    assert_eq!(seen(), full);
    assert!(!meter::step(&p)); // the same: nothing to draw
    // Live is busy for a moment
    assert!(!meter::step(&p) && !meter::step(&p));
    assert_eq!(seen(), full);
    assert!(meter::step(&p));
    assert_eq!(seen(), None);
}

/// It would draw Home over the message.
#[test]
fn the_meter_waits_for_a_message() {
    let at = script(&[FULL_17]);
    let (p, _part) = push_at(Box::new(Nobody), |_| {}, |here| here.bridge = at);
    p.with_surface(|s, io| s.gesture(io, 1));
    p.osd.shown.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(!meter::step(&p));
    p.osd
        .shown
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(meter::step(&p));
}

#[test]
fn the_system_card_has_heat_and_battery() {
    let (p, part) = push();
    let card = || {
        let all = p.with_surface(|s, io| s.view(io)).entries;
        all.into_iter().find(|e| e.id == "stats").unwrap().about
    };
    assert_eq!(card(), ["CPU, MEMORY", "TEMPERATURE"]);
    assert_eq!(meter::card(Some(64), None), ["64 C", ""]);
    assert_eq!(meter::card(None, Some(85)), ["BATTERY 85%", ""]);
    lock(&p.meter.seen).card = meter::card(Some(64), Some(85));
    assert_eq!(card(), ["64 C", "BATTERY 85%"]);
    drop(part);
}
