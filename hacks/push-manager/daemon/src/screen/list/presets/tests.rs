use super::super::super::ask::{Answer, Ask as Asks};
use super::super::super::tests::{push_at, push_with};
use super::*;
use crate::tests::part::Part;
use push_screen::Pass;
use std::io::{BufRead, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc::{Receiver, Sender, channel};

/// Our own routes: says what was asked, and gives what the test wants.
struct Routes {
    asked: Mutex<Sender<String>>,
    answers: Mutex<Receiver<(u16, Value)>>,
}

impl Asks for Routes {
    fn ask(&self, method: &str, path: &str, body: &[u8], _: Duration) -> Answer {
        let body: Value = serde_json::from_slice(body).unwrap();
        let what = path.strip_prefix("/inside/presets/").unwrap();
        assert_eq!(method, "POST");
        let _ = lock(&self.asked).send(format!("{what} {body}"));
        if what == "forget" {
            return Ok((200, b"{}".to_vec()));
        }
        let next = lock(&self.answers).recv_timeout(Duration::from_secs(10));
        let (status, answer) = next.expect("no answer in the test");
        Ok((status, answer.to_string().into_bytes()))
    }
}

struct Bench {
    p: Arc<Push>,
    tab: Arc<Presets>,
    asked: Receiver<String>,
    answers: Sender<(u16, Value)>,
    /// `data` of the Remote Script's next answers. An error: a text.
    live: Arc<Mutex<Vec<Value>>>,
    _part: Part,
}

fn script(answers: Arc<Mutex<Vec<Value>>>) -> SocketAddr {
    let live = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = live.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut to in live.incoming().map_while(Result::ok) {
            let mut line = String::new();
            BufReader::new(to.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let next = lock(&answers).remove(0);
            let answer = match next.is_string() {
                true => json!({"ok": false, "error": next}),
                false => json!({"ok": true, "data": next}),
            };
            let _ = to.write_all(format!("{answer}\n").as_bytes());
        }
    });
    at
}

fn bench() -> Bench {
    let (asked, hears) = channel();
    let (answers, gives) = channel();
    let routes = Routes {
        asked: Mutex::new(asked),
        answers: Mutex::new(gives),
    };
    let live = Arc::<Mutex<Vec<Value>>>::default();
    let bridge = script(live.clone());
    let (p, part) = push_at(Box::new(routes), |_| {}, |at| at.bridge = bridge);
    let tab = Arc::new(Presets::default());
    p.list.put(vec![tab.clone()], 0);
    lock(&p.list.now).active = true;
    Bench {
        p,
        tab,
        asked: hears,
        answers,
        live,
        _part: part,
    }
}

fn vital(path: Value) -> Value {
    json!({"path": path, "name": "Bass", "plugin": "Vital"})
}

fn found(devices: &[u64], presets: &[(&str, &str)]) -> Value {
    let presets: Vec<_> = presets
        .iter()
        .map(|(folder, name)| json!({"name": name, "folder": folder}))
        .collect();
    json!({"bundle": "Vital.vst3", "devices": devices, "presets": presets, "undo": null})
}

const THREE: [(&str, &str); 3] = [("Bass", "Deep"), ("Bass", "Growl"), ("Pads", "Warm")];

impl Bench {
    fn says(&self, data: Value) {
        lock(&self.live).push(data);
    }

    fn answers(&self, status: u16, answer: Value) {
        self.answers.send((status, answer)).unwrap();
    }

    fn select(&self, name: &str) {
        self.p
            .selected(&json!({"track": 0, "device": 0, "name": name}));
        self.draw();
    }

    fn draw(&self) -> Canvas {
        let mut c = Canvas::new(FRAME_W, FRAME_H);
        self.tab.draw(&self.p, &mut c);
        c
    }

    fn key(&self, cc: u8) {
        self.p.list.key(&self.p, cc, 127);
    }

    #[track_caller]
    fn asked(&self, what: &str) {
        let next = self.asked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(next, what);
    }

    #[track_caller]
    fn until(&self, what: impl Fn(&State) -> bool) {
        for _ in 0..1000 {
            if what(&lock(&self.tab.0)) {
                return;
            }
            sleep(Duration::from_millis(10));
        }
        let s = lock(&self.tab.0);
        panic!("{:?} {} {:?}", s.view, s.why, s.cursor);
    }

    /// Vital is selected, with its three presets.
    fn open(&self) {
        self.says(json!({"track": 0, "name": "Bass", "plugins": [vital(json!([0]))]}));
        self.answers(200, found(&[4], &THREE));
        self.select("Bass");
        self.asked(r#"find {"plugin":"Vital"}"#);
        self.until(|s| s.view == View::List && !s.busy);
    }
}

#[test]
fn loads_one_after_the_other_and_goes_back() {
    let b = bench();
    b.open();
    b.answers(200, json!({"ok": true, "undo": true}));
    b.key(CC_JOG_PRESS);
    b.asked(r#"load {"device":"4","number":"0"}"#);
    b.until(|s| s.loaded == Some(0) && s.undo && !s.busy);
    assert!(b.p.list.active(), "the next one is one step away");

    // two presses while one loads: the last one counts, and is not lost
    b.p.list.key(&b.p, CC_JOG_WHEEL, 1);
    b.key(CC_JOG_PRESS);
    b.asked(r#"load {"device":"4","number":"1"}"#);
    b.key(CC_DPAD_UP);
    b.key(CC_SCREEN_BOT_1);
    b.key(CC_DPAD_DOWN);
    b.key(CC_DPAD_DOWN);
    b.key(CC_SCREEN_BOT_1);
    b.answers(200, json!({"ok": true, "undo": true}));
    b.answers(200, json!({"ok": true, "undo": true}));
    b.asked(r#"load {"device":"4","number":"2"}"#);
    b.until(|s| s.loaded == Some(2) && !s.busy);

    b.answers(200, json!({"ok": true, "undo": false}));
    b.key(CC_SCREEN_BOT_3);
    b.asked(r#"undo {"device":"4"}"#);
    b.until(|s| s.loaded.is_none() && !s.undo && !s.busy);
    b.key(CC_SCREEN_BOT_3); // nothing to undo: nothing is asked
    b.answers(
        409,
        json!({"ok": false, "error": "The plugin in Live does not answer."}),
    );
    b.key(CC_JOG_PRESS);
    b.asked(r#"load {"device":"4","number":"2"}"#);
    b.until(|s| !s.busy);
    let s = lock(&b.tab.0);
    assert_eq!(s.said.text(), "The plugin in Live does not answer.");
    assert_eq!((s.loaded, s.view), (None, View::List));
}

#[test]
fn folders_and_a_saved_sound() {
    let b = bench();
    b.open();
    b.key(CC_SCREEN_BOT_4);
    b.key(CC_DPAD_DOWN);
    b.key(CC_DPAD_DOWN);
    b.key(CC_JOG_PRESS);
    {
        let s = lock(&b.tab.0);
        assert_eq!((s.folder.as_deref(), &s.rows[..]), (Some("Pads"), &[2][..]));
    }
    let new = [&THREE[..], &[("Saved", "Vital 1")]].concat();
    b.says(json!({"params": []}));
    b.answers(200, json!({"name": "Vital 1"}));
    b.answers(200, found(&[4], &new));
    b.key(CC_SCREEN_BOT_5);
    b.asked(r#"save {"device":"4"}"#);
    b.asked(r#"find {"plugin":"Vital"}"#);
    b.until(|s| !s.busy && s.presets.len() == 4);
    let s = lock(&b.tab.0);
    assert_eq!(s.said.text(), "Saved: Vital 1");
    assert_eq!((s.loaded, &s.rows[..]), (Some(3), &[2][..]));
}

#[test]
fn asks_for_the_number_and_never_guesses() {
    let b = bench();
    let two = json!([vital(json!([1, 0, 0])), vital(json!([1, 1, 0]))]);
    b.says(json!({"track": 2, "name": "Rack", "plugins": two}));
    b.select("Rack");
    b.until(|s| s.view == View::Which && !s.busy);
    let param =
        |name: &str, v: f64, max: f64| json!({"name": name, "v": v, "min": 0.0, "max": max});
    b.says(json!({"params": [param("Device On", 1.0, 1.0), param("Cutoff", 5.0, 10.0)]}));
    b.answers(200, found(&[4, 7, 9], &THREE));
    b.answers(200, json!({"fits": [7, 9], "sure": false}));
    b.key(CC_DPAD_DOWN);
    b.key(CC_JOG_PRESS);
    b.asked(r#"find {"plugin":"Vital"}"#);
    b.asked(r#"match {"values":"[[\"Cutoff\",0.5]]"}"#);
    b.until(|s| s.view == View::Number && !s.busy);
    assert_eq!(lock(&b.tab.0).device, None);
    b.key(CC_SCREEN_BOT_5); // no device, nothing is saved
    b.key(CC_DPAD_DOWN);
    b.key(CC_JOG_PRESS);
    assert_eq!(lock(&b.tab.0).device, Some(9));
    b.key(CC_SCREEN_BOT_2); // folders
    b.key(CC_SCREEN_BOT_2);
    let s = lock(&b.tab.0);
    assert_eq!((s.view, s.cursor.at), (View::Which, 1), "the plugin it was");
}

#[test]
fn says_what_is_missing() {
    let b = bench();
    b.says("unknown_cmd".into());
    b.select("Vital");
    b.until(|s| s.why == OLD && !s.busy);
    b.says(json!({"track": 0, "name": "Operator", "plugins": []}));
    b.select("Operator");
    b.until(|s| s.why.starts_with("Operator is not a plugin.") && !s.busy);
    b.says(json!({"track": 0, "name": "Bass", "plugins": [vital(json!([0]))]}));
    let off = json!({"ok": false, "error": "Edit live is off for this plugin."});
    b.answers(409, off.clone());
    b.answers(409, off);
    b.select("Bass");
    b.asked(r#"find {"plugin":"Vital"}"#);
    b.asked(r#"find {"plugin":"Bass"}"#);
    b.until(|s| s.why == "Edit live is off for this plugin." && !s.busy);
    assert_eq!(b.tab.lights(&b.p), [0, 0, 0, 0, 0, 0, 0, LIT]);
}

#[test]
fn closing_forgets_and_an_old_answer_does_not_count() {
    let b = bench();
    b.open();
    b.key(CC_JOG_PRESS);
    b.asked(r#"load {"device":"4","number":"0"}"#);
    b.key(CC_SCREEN_BOT_8);
    b.asked("forget {}");
    assert!(!b.p.list.active());
    b.answers(200, json!({"ok": true, "undo": true}));
    sleep(Duration::from_millis(100));
    let s = lock(&b.tab.0);
    assert_eq!(
        (s.view, s.undo, s.loaded, s.busy),
        (View::Nothing, false, None, false)
    );
}

#[test]
fn live_has_the_pads_only_under_this_tab() {
    let b = bench();
    let system = Arc::new(system::System::default());
    lock(&system.facts).busy = true;
    b.p.list.put(vec![system, b.tab.clone()], 0);
    let filter = b.p.filter().unwrap();
    filter.set(true, Pass::default());
    let pads = || (filter.on(), filter.pass().pads);
    b.key(CC_SCREEN_TOP_1 + 1);
    assert_eq!(pads(), (true, true));
    b.key(CC_SCREEN_TOP_1);
    assert_eq!(pads(), (true, false));
    b.key(CC_SCREEN_TOP_1 + 1);
    // somebody else gives all back to Live at this moment: it stays off
    filter.set(false, filter.pass());
    b.p.list_pads();
    assert!(!filter.on());
    b.p.list_stop();
    assert_eq!(pads(), (false, false));
}

/// 10 000 presets: only those on the screen cost anything.
#[test]
fn a_long_list_is_drawn_fast_and_in_letters_of_the_screen() {
    let (p, _part) = push_with(Box::new(super::super::super::tests::Nobody), |_| {});
    let mut s = State {
        plugin: Some(Plugin {
            track: json!(0),
            path: json!([0]),
            name: "Vital".into(),
            plugin: "Vital".into(),
        }),
        presets: (0..10_000)
            .map(|i| (format!("Gl\u{f6}ckchen {i}"), "Factory".into()))
            .collect(),
        ..Default::default()
    };
    s.open_folder(None, Some(9_999));
    s.loaded = Some(9_998);
    assert_eq!(
        s.cursor,
        Cursor {
            at: 9_999,
            scroll: 9_994
        }
    );
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    paint(&s, &mut c);
    let start = Instant::now();
    for _ in 0..20 {
        paint(&s, &mut c);
    }
    assert!(
        start.elapsed() < Duration::from_millis(600),
        "{:?}",
        start.elapsed()
    );
    drop(p);
}
