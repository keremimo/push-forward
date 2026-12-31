//! A plugin's window for an app, on a Push without devices: a made-up Live, made-up routes of the plugins'
//! part, a made-up /proc with a Push app in it, and the screen file that the hook would make.

use super::super::ask::{Answer, Ask as Asks};
use super::super::lock;
use super::super::surface::Event;
use super::super::tests::push_at;
use super::*;
use crate::strip::{self, Head};
use crate::tests::go::until;
use crate::tests::part::Part;
use push_draw::new_frame;
use push_midi::buttons::*;
use push_screen::{Pass, Region};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Instant;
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

    fn select(&self, name: &str) {
        let now = json!({"track": 0, "device": 1, "name": name});
        self.p.selected(&now);
    }

    fn press(&self, cc: u8) {
        self.p.button(0, cc, 127);
        self.p.button(0, cc, 0);
    }
}

fn wait(done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > Duration::from_secs(10) {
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

const VIEWER: &str = "viewer";
/// The corner of the pads that the app wants.
const REGION: Region = Region {
    column: 6,
    row: 0,
    width: 2,
    height: 2,
};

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

/// Live has all: nobody took the surface, the buttons or the screen.
#[track_caller]
fn nothing_opened(b: &Bench) {
    assert_eq!(shown(b), (Owner::Outside, None));
    assert!(b.p.with_surface(|_, io| io.live_owns()));
    assert!(!b.p.intercept());
}

#[test]
fn without_an_app_the_press_is_pushs_alone() {
    // no add-on for it is installed
    let b = bench(Some(true));
    b.select("Bass");
    b.p.window_wanted();
    nothing_opened(&b);
    assert_eq!(b.asked(), [""; 0]);
    // it is installed, but it has stopped
    let (b, _events) = with_viewer(Some(true));
    let number =
        b.p.with_surface(|s, io| s.connect(io, VIEWER, Pass::default(), None).0);
    b.p.with_surface(|s, io| s.close(io, VIEWER, number));
    b.select("Bass");
    b.p.window_wanted();
    nothing_opened(&b);
    // and nobody else takes its routes
    assert_eq!(host(&b, VIEWER, "/api/window/open", json!({})).0, 409);
    assert_eq!(b.asked(), [""; 0]);
}

#[test]
fn nothing_opens_without_the_hook_in_the_push_app() {
    // no Push app at all
    let (b, mut events) = with_viewer(None);
    b.select("Bass");
    b.p.window_wanted();
    nothing_opened(&b);
    // a start left the hook out: nothing of the app would show, and Live would get each press too
    let process = b.p.at.proc.join("901");
    fs::create_dir_all(&process).unwrap();
    fs::write(process.join("comm"), "Push3\n").unwrap();
    let maps = "7f00-7f01 r-xp 0 fd:01 5 /opt/push3/Push3\n";
    fs::write(process.join("maps"), maps).unwrap();
    fs::write(process.join("environ"), "HOME=/root\0").unwrap();
    b.p.window_wanted();
    nothing_opened(&b);
    assert!(events.try_recv().is_err());
    assert!(b.asked().is_empty(), "{:?}", b.asked());
}

#[test]
fn nothing_opens_when_there_is_no_plugin_or_the_push_is_not_lives() {
    let (b, mut events) = with_viewer(Some(true));
    // nothing is selected yet
    b.p.window_wanted();
    nothing_opened(&b);
    // a device of Live's own
    b.select("Bass");
    lock(&b.live).plugins = json!({"track": 0, "name": "Bass", "plugins": []});
    b.p.window_wanted();
    nothing_opened(&b);
    // Live does not answer
    lock(&b.live).plugins = Value::Null;
    b.p.window_wanted();
    nothing_opened(&b);
    // somebody has the buttons: our list, an old hack
    lock(&b.live).plugins = json!({"track": 0, "name": "Bass", "plugins": [vital()]});
    b.p.set_filter(true, Pass::default());
    b.p.window_wanted();
    assert_eq!(shown(&b), (Owner::Outside, None));
    assert_eq!(b.p.filter().unwrap().pass(), Pass::default());
    b.p.set_filter(false, Pass::default());
    // Push shows another view by now: Device View was pressed, and Mix right after
    b.p.push_lights(CC_DEVICE_VIEW.into(), 20);
    b.p.window_wanted();
    nothing_opened(&b);
    assert!(events.try_recv().is_err());
    assert!(b.asked().is_empty());
    // and now it can
    b.p.push_lights(CC_DEVICE_VIEW.into(), 127);
    b.p.window_wanted();
    assert_eq!(shown(&b).0, Owner::App);
    assert_eq!(events.try_recv().unwrap().0, "focus");
}

#[test]
fn two_of_the_same_plugin_are_never_a_guess() {
    let (b, _events) = with_viewer(Some(true));
    b.select("Bass");
    b.p.window_wanted();
    lock(&b.made).find = (200, json!({"bundle": "A.vst3", "devices": [3, 5]}));
    // what Live shows of the selected one fits one of them
    lock(&b.made).fits = (200, json!({"fits": [5], "sure": true, "busy": []}));
    let (_, opened) = host(&b, VIEWER, "/api/window/open", json!({}));
    assert_eq!(opened["window"], "w1");
    b.hears("match [[\"Cutoff\",0.5]]");
    assert_eq!(b.count("open A.vst3 5"), 1);

    // both fit: the screen says what to do
    lock(&b.made).fits = (200, json!({"fits": [3, 5], "sure": false, "busy": []}));
    let (status, said) = host(&b, VIEWER, "/api/window/open", json!({}));
    assert_eq!((status, &said["error"]), (200, &json!(SAME)));
    assert_eq!(b.count("open A.vst3 5"), 1);
    assert_eq!(b.count("open A.vst3 3"), 0);

    // a window keeps one of them, with a menu open: nobody can ask it, so that one comes first
    lock(&b.made).fits = (200, json!({"fits": [3, 5], "sure": false, "busy": [3]}));
    lock(&b.made).open = (200, json!({"window": "w3", "over": true}));
    let (_, opened) = host(&b, VIEWER, "/api/window/open", json!({}));
    assert_eq!(
        opened,
        json!({"window": "w3", "bundle": "A.vst3", "over": true})
    );
    assert_eq!(b.count("open A.vst3 3"), 1);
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

/// An old hack takes the screen by itself: the app's window ends first, as our own list does.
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
