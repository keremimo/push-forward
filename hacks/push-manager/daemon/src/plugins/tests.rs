//! The page over its routes, with a made-up Live, helper and net, and the start.

use super::job::tests::{Bench, classes, quick};
use super::recipe::Presets;
use super::store::tests::shop::{SO, Shop, VITAL, tree};
use super::windows::tests::{Wine, put_in};
use super::*;
use crate::link::Hello;
use crate::tests::go::{answer as answer_of, until};
use crate::tests::part::Part;
use axum::body::Body;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use rustix::io::Errno;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::RwLock;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};

/// What the made-up Live does.
struct Fake {
    scan: Scan,
    busy: bool,
    trouble: String,
    /// The scan of each restart.
    restarts: Vec<Option<bool>>,
    /// Live does not end.
    skips: bool,
    /// Live is off until something comes.
    hold: Option<Receiver<()>>,
    is_off: bool,
    started: Option<SystemTime>,
    racks: bool,
    racks_error: String,
    /// What the start did.
    did: Vec<&'static str>,
    /// Runs in `recover`.
    on_recover: Option<Box<dyn FnOnce() + Send>>,
    list: Vec<String>,
    list_error: String,
    lists: usize,
}

type Shared = Arc<Mutex<Fake>>;

struct Played(Shared);

impl Played {
    fn now(&self) -> MutexGuard<'_, Fake> {
        self.0.lock().unwrap()
    }
}

impl Others for Played {
    fn scan(&self) -> Scan {
        self.now().scan
    }

    fn busy(&self) -> bool {
        self.now().busy
    }

    fn asks(&self) -> bool {
        false
    }

    fn trouble(&self) -> String {
        self.now().trouble.clone()
    }

    fn restart(&self, work: Restart, scan: Option<bool>) -> Result<(), Refused> {
        let mut now = self.now();
        now.restarts.push(scan);
        now.busy = true;
        let (hold, skips, fake) = (now.hold.take(), now.skips, self.0.clone());
        thread::spawn(move || {
            let rest = match skips {
                true => work.skipped(),
                false => work.stopped(Instant::now() + Duration::from_secs(60)),
            };
            if let Some(hold) = hold {
                let _ = hold.recv();
            }
            fake.lock().unwrap().busy = false;
            rest.after();
        });
        Ok(())
    }

    fn is_off(&self) -> bool {
        self.now().is_off
    }

    fn recover(&self) {
        let on = self.now().on_recover.take();
        self.now().did.push("recover");
        if let Some(on) = on {
            on(); // a panic is only logged
            self.now().did.push("back");
        }
    }

    fn started(&self) -> Option<SystemTime> {
        self.now().started
    }

    fn racks_begin(&self) {
        self.now().did.push("racks");
    }

    fn racks_are_on(&self) -> bool {
        self.now().racks
    }

    fn racks_on(&self) -> Result<(), Refused> {
        let mut now = self.now();
        if !now.racks_error.is_empty() {
            return Err(failed(now.racks_error.clone()));
        }
        now.racks = true;
        Ok(())
    }
}

struct Push {
    all: Arc<Plugins>,
    fake: Shared,
    bench: Arc<RwLock<Bench>>,
    /// The folder of the shop, also when its store has ended.
    top: PathBuf,
    part: Part,
}

fn vital(bench: &Bench) -> Recipe {
    let (url, sha256, size) = bench.serve("https://127.0.0.1/v.zip", b"pkg".to_vec());
    Recipe {
        id: "vital".into(),
        name: "Vital".into(),
        kind: "synth".into(),
        homepage: "https://vital.audio".into(),
        package: super::recipe::Package {
            url,
            sha256,
            size,
            version: "1".into(),
            bundles: vec!["lib/Vital.vst3".into()],
            class_ids: vec![VITAL.into()],
            ..Default::default()
        },
        ..Recipe::default()
    }
}

impl Push {
    fn new() -> Push {
        Push::with(|_, _| {}, |_| {})
    }

    /// Changes of what we use, of the recipe that the rows know, and of what hello says.
    fn with(change: impl FnOnce(&mut Plugins, &mut Recipe), says: impl FnOnce(&mut Value)) -> Push {
        let part = Part::with(says);
        let mut bench = Bench::new();
        bench.helps = Arc::new(quick);
        bench.looks = Arc::new(|_| Ok(classes(&[VITAL])));
        let fake = Arc::new(Mutex::new(Fake {
            scan: Scan::On,
            busy: false,
            trouble: String::new(),
            restarts: Vec::new(),
            skips: false,
            hold: None,
            is_off: false,
            started: Some(SystemTime::UNIX_EPOCH),
            racks: false,
            racks_error: String::new(),
            did: Vec::new(),
            on_recover: None,
            list: Vec::new(),
            list_error: String::new(),
            lists: 0,
        }));
        let mut owner = part.owner.clone();
        let recipe = vital(&bench);
        let bench = Arc::new(RwLock::new(bench));
        let (tools, says) = (bench.clone(), fake.clone());
        let list = move || {
            let mut now = says.lock().unwrap();
            now.lists += 1;
            match now.list_error.is_empty() {
                true => Ok(now.list.clone()),
                false => Err(now.list_error.clone()),
            }
        };
        owner.paths = bench.read().unwrap().paths();
        let all = Plugins::new(
            owner,
            Box::new(Played(fake.clone())),
            Box::new(move |stop| tools.read().unwrap().tools(stop)),
            Box::new(list),
            None,
        );
        let mut all = Arc::into_inner(all).unwrap();
        let mut known = recipe.clone();
        all.recipes = Ok(vec![recipe]);
        change(&mut all, &mut known);
        let top = {
            let mut bench = bench.write().unwrap();
            bench.shop = Shop::with(vec![known]);
            all.owner.paths = bench.paths();
            fs::write(&all.owner.paths.database, "").unwrap();
            let _ = all.store.set(bench.shop.store.clone().unwrap());
            bench.shop.top.clone()
        };
        Push {
            all: Arc::new(all),
            fake,
            bench,
            top,
            part,
        }
    }

    fn fake(&self) -> MutexGuard<'_, Fake> {
        self.fake.lock().unwrap()
    }

    fn ask(&self, method: &str, path: &str, body: impl Into<Body>, kind: &str) -> (u16, Value) {
        let request = Request::builder().method(method);
        let request = request.uri(format!("/api/plugins{path}"));
        let request = request.header(CONTENT_TYPE, kind).body(body.into());
        let answer = Part::ask(self.all.clone().router(), request.unwrap());
        let status = answer.status().as_u16();
        let text = String::from_utf8(answer.into_body().to_vec()).unwrap();
        (status, serde_json::from_str(&text).unwrap_or(text.into()))
    }

    #[track_caller]
    fn get(&self) -> Value {
        let (status, all) = self.ask("GET", "", "", "");
        assert_eq!(status, 200, "{all}");
        all
    }

    /// Gives the answer, or its error.
    #[track_caller]
    fn post(&self, path: &str, body: &str, want: u16) -> String {
        let (status, all) = self.ask("POST", path, body.to_owned(), "application/json");
        assert_eq!(status, want, "{path} {body}: {all}");
        let error = all["error"].as_str().map(String::from);
        error.unwrap_or_else(|| all.to_string())
    }

    #[track_caller]
    fn wait(&self) -> Shown {
        until("the job ends", || !self.all.page().job.running);
        assert_eq!(self.all.owner.now(), Now::Nothing);
        self.all.page().job.clone()
    }

    #[track_caller]
    fn install(&self) -> Shown {
        self.post("/install", r#"{"id":"vital"}"#, 200);
        self.wait()
    }

    #[track_caller]
    fn restart(&self) {
        self.post("/restart", "", 200);
        self.idle();
    }

    #[track_caller]
    fn idle(&self) {
        until("idle", || self.all.owner.now() == Now::Nothing);
    }

    fn vst3(&self, name: &str) -> PathBuf {
        self.top.join("vst3").join(name)
    }

    fn tmp(&self) -> Vec<String> {
        tree(self.top.join("p/tmp"))
    }

    #[track_caller]
    fn phase(&self, want: &str) {
        let all = self.get();
        assert_eq!(all["rows"][0]["phase"], want, "{all}");
    }

    /// The next unpack waits for the end of what this gives. It says when it began.
    fn blocks(&self) -> (Sender<()>, Receiver<()>) {
        let ((go, waits), (say, began)) = (channel(), channel());
        let both = Mutex::new((waits, say));
        self.bench.write().unwrap().helps = Arc::new(move |args| {
            if args[0] == "unpack" {
                let both = both.lock().unwrap();
                let _ = both.1.send(());
                let _ = both.0.recv();
            }
            quick(args)
        });
        (go, began)
    }

    fn touch_database(&self, seconds: u64) {
        let file = fs::File::options()
            .write(true)
            .open(&self.all.owner.paths.database)
            .unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }

    /// A connection as front.rs hands it over.
    fn connect(&self) -> UnixStream {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        theirs.set_nonblocking(true).unwrap();
        let router = TowerToHyperService::new(self.all.clone().router());
        let all = self.all.clone();
        thread::spawn(move || {
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            runtime.enable_all().build().unwrap().block_on(async {
                let io = TokioIo::new(tokio::net::UnixStream::from_std(theirs).unwrap());
                let _ = http1::Builder::new()
                    .header_read_timeout(None)
                    .serve_connection(io, router)
                    .await;
                // the program goes on, so its tasks do too
                while all.page().job.running {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            });
        });
        ours
    }

    /// Begins an upload of this many bytes, and sends the first ones.
    fn begin_upload(&self, whole: &[u8], first: usize) -> UnixStream {
        let mut to = self.connect();
        let (kind, n) = (KIND, whole.len());
        write!(
            to,
            "POST /api/plugins/add HTTP/1.1\r\nHost: push\r\nContent-Type: {kind}\r\nContent-Length: {n}\r\n\r\n"
        )
        .unwrap();
        to.write_all(&whole[..first]).unwrap();
        until("claimed", || self.all.page().job.running);
        to
    }
}

pub const KIND: &str = "multipart/form-data; boundary=xXx";

/// relativePath or "", file name, content
pub type Files<'a> = &'a [(&'a [u8], &'a str, &'a [u8])];

pub fn form(parts: Files) -> Vec<u8> {
    let mut all = Vec::new();
    for (path, name, data) in parts {
        if !path.is_empty() {
            let head = "--xXx\r\nContent-Disposition: form-data; name=\"relativePath\"\r\n\r\n";
            all.extend([head.as_bytes(), *path, b"\r\n"].concat());
        }
        let head = format!(
            "--xXx\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
        );
        all.extend([head.as_bytes(), *data, b"\r\n"].concat());
    }
    all.extend(b"--xXx--\r\n");
    all
}

#[test]
fn install_restart_remove() {
    let f = Push::new();
    let a = f.get();
    assert_eq!(a["rows"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&a["rows"][0]["installed"], &a["job"]["notes"]),
        (&json!(false), &json!([]))
    );
    assert_eq!(a["scan"], "on");
    // the page asks this before an upload
    assert!(a["room"].as_u64().is_some_and(|room| room > 2 << 30));
    assert_eq!(
        (&a["restart_needed"], &a["error"]),
        (&json!(false), &json!(""))
    );
    let j = f.install();
    assert_eq!((&j.error[..], j.what, &j.id[..]), ("", "install", "vital"));
    let a = f.get();
    let row = &a["rows"][0];
    assert_eq!(
        (&a["restart_needed"], &row["phase"]),
        (&json!(true), &json!("restart"))
    );
    assert_eq!(
        (&row["installed"], &row["managed"]),
        (&json!(true), &json!(true))
    );
    f.fake().scan = Scan::Off;
    f.restart();
    assert_eq!(f.get()["restart_needed"], false);
    f.phase("ready");
    assert_eq!(f.part.newest(), ["Vital"]);
    f.post("/remove", r#"{"id":"vital"}"#, 200);
    assert_eq!(f.get()["restart_needed"], true);
    f.phase("removing");
    f.restart();
    let a = f.get();
    assert_eq!(
        (&a["restart_needed"], &a["rows"][0]["managed"]),
        (&json!(false), &json!(false))
    );
    assert!(!f.vst3("Vital.vst3").exists());
    // the scan goes on with a plugin of ours, not for one that leaves
    assert_eq!(f.fake().restarts, [Some(true), None]);
    assert_eq!(f.tmp(), [""; 0]);
    let e = f.post("/install", r#"{"id":"no"}"#, 404);
    assert_eq!(e, "There is no such plugin in the list.");
    let e = f.post("/remove", r#"{"id":"vital"}"#, 404);
    assert_eq!(e, "This plugin was not installed by Push Manager.");
    let e = f.post("/pack/remove", r#"{"plugin":"Vital","pack":"No"}"#, 404);
    assert_eq!(e, "there is no pack No for Vital");
    f.post("/install", "{", 400);
    f.post("/install", r#"{"id":3}"#, 400);
    let long = format!(r#"{{"id":"{}"}}"#, "a".repeat(5000));
    f.post("/install", &long, 400);
}

const OTHERS: [(&str, &str); 5] = [
    ("/install", r#"{"id":"vital"}"#),
    ("/remove", r#"{"id":"vital"}"#),
    ("/pack/remove", r#"{"plugin":"a","pack":"b"}"#),
    ("/restart", ""),
    ("/add", ""),
];

#[test]
fn busy() {
    let f = Push::new();
    let (go, began) = f.blocks();
    f.post("/install", r#"{"id":"vital"}"#, 200);
    began.recv().unwrap();
    for (path, body) in OTHERS {
        assert_eq!(f.post(path, body, 409), "Another job is running.");
    }
    let job = |f: &Push| f.get()["job"].clone();
    let j = job(&f);
    assert_eq!(j["step"], "Unpacking Vital");
    assert_eq!(
        (&j["running"], &j["stopping"]),
        (&json!(true), &json!(false))
    );
    f.post("/cancel", "", 200);
    let j = job(&f);
    assert_eq!(
        (&j["running"], &j["stopping"]),
        (&json!(true), &json!(true))
    );
    drop(go);
    let j = f.wait();
    assert_eq!((&j.error[..], j.stopping), ("The job was stopped.", false));
    assert_eq!(f.post("/cancel", "", 409), "No job is running.");
    assert!(f.fake().restarts.is_empty() && !f.vst3("Vital.vst3").exists());
    f.fake().busy = true;
    for (path, body) in OTHERS {
        assert_eq!(f.post(path, body, 409), "Live is restarting.");
    }
    assert_eq!(f.get()["restarting"], true);
    f.fake().busy = false;
    // another part of ours
    let turn = f.all.owner.begin(Turn::Change, |_| crate::web::busy());
    for (path, body) in OTHERS {
        assert_eq!(f.post(path, body, 409), HELD);
    }
    drop(turn);
}

/// Nobody asked for the originals of old sets: each one who asks for the turn gets it.
#[test]
fn the_way_over_gives_way() {
    let f = Push::new();
    let turn = f.all.begin(Turn::Job).ok().unwrap();
    let stop = Stop::default();
    let way = f.all.owner.yields(&stop);
    f.all.aside.store(true, Relaxed);
    let waits = thread::spawn(move || {
        while !stop.stopped() {
            thread::sleep(Duration::from_millis(5));
        }
        drop((way, turn));
    });
    assert!(f.all.begin(Turn::Change).is_ok());
    waits.join().unwrap();
}

/// The page sees the end of a job: the next one can begin at once.
#[test]
fn the_turn_is_free_when_the_job_ends() {
    let f = Push::new();
    f.install();
    for _ in 0..50 {
        f.post("/install", r#"{"id":"vital"}"#, 200);
        while f.all.page().job.running {}
        assert_eq!(f.all.owner.now(), Now::Nothing);
    }
}

#[test]
fn rows_hand_copied() {
    let f = Push::new();
    let put = |name: &str, data: &str| f.bench.read().unwrap().put(f.vst3(name), data);
    put(&format!("Vital.vst3/{SO}"), "by hand");
    put("Mine.vst3/a", "x");
    let a = f.get();
    assert_eq!(a["rows"].as_array().unwrap().len(), 2);
    let row = &a["rows"][0];
    assert_eq!(
        (&row["installed"], &row["managed"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(
        (&row["phase"], &a["rows"][1]["name"]),
        (&json!(""), &json!("Mine"))
    );
    f.install();
    f.restart();
    f.phase("ready");
    let notes = f.all.page().job.notes.clone();
    let last = notes.last().unwrap();
    assert!(last.starts_with("Your own copy of Vital.vst3"), "{notes:?}");
}

/// Presets of the recipe that are not here: in the JSON, but not while a job runs.
#[test]
fn missing_presets_shown() {
    let none = json!({ "names": [], "size": 0, "hosts": [], "removed": [] });
    let f = Push::new();
    f.install();
    assert_eq!(f.get()["rows"][0]["missing"], none);
    let more = |_: &mut Plugins, known: &mut Recipe| {
        known.presets = vec![Presets {
            name: "Inside".into(),
            from: "x/**".into(),
            ..Presets::default()
        }];
    };
    let f = Push::with(more, |_| {});
    f.install();
    let one = json!({ "names": ["Inside"], "size": 3, "hosts": ["127.0.0.1"], "removed": [] });
    assert_eq!(f.get()["rows"][0]["missing"], one);
    f.all.page().job.running = true;
    assert_eq!(f.get()["rows"][0]["missing"], none);
}

#[test]
fn install_turns_on_switches() {
    let f = Push::new();
    let folder = f.all.owner.paths.push_display.clone();
    let none = "Push Display is not installed, so Push does not show its Plugins category.";
    let racks = "Racks and encoders on Push are on now.";
    assert_eq!(f.install().notes, [none, racks]);
    assert!(f.fake().racks);
    fs::create_dir(&folder).unwrap();
    let notes = f.install().notes;
    let on = "Push's own Plugins category is on from the next restart.";
    assert_eq!(notes, ["Vital is already installed.", on]);
    assert!(folder.join(FLAG).exists());
    assert_eq!(f.install().notes, ["Vital is already installed."]);
    // what cannot be turned on
    let f = Push::new();
    let folder = &f.all.owner.paths.push_display;
    fs::create_dir(folder).unwrap();
    std::os::unix::fs::symlink("no/such", folder.join(FLAG)).unwrap();
    f.fake().racks_error = "disk full".into();
    let j = f.install();
    assert_eq!(j.error, "");
    let no = "Push's own Plugins category could not be turned on: No such file or directory";
    assert!(j.notes[0].starts_with(no), "{:?}", j.notes);
    let no = "Racks and encoders on Push could not be turned on: disk full";
    assert_eq!(j.notes[1], no);
    // failed: nothing goes on
    let f = Push::new();
    f.bench.write().unwrap().looks = Arc::new(|_| Err("no".into()));
    assert!(!f.install().error.is_empty() && !f.fake().racks);
}

#[test]
fn read_only_refused() {
    let f = Push::with(|_, _| {}, |hello| hello["read_only"] = json!(true));
    for path in [
        "/install",
        "/add",
        "/cancel",
        "/remove",
        "/pack/remove",
        "/restart",
    ] {
        let e = f.post(path, r#"{"id":"vital"}"#, 403);
        assert_eq!(e, "read-only mode");
        assert_eq!(f.ask("GET", path, "", ""), (405, "POST required\n".into()));
    }
    assert_eq!(f.ask("POST", "", "", ""), (405, "GET required\n".into()));
    f.get();
    assert!(f.fake().restarts.is_empty());
}

#[test]
fn panic_recorded() {
    let f = Push::new();
    f.bench.write().unwrap().looks = Arc::new(|_| panic!("boom"));
    assert_eq!(f.install().error, "panic: boom");
    f.bench.write().unwrap().looks = Arc::new(|_| Ok(classes(&[VITAL])));
    assert_eq!(f.install().error, "");
}

/// Someone power-cycled the Push: Live's list tells.
#[test]
fn restart_seen_in_database() {
    let f = Push::new();
    f.touch_database(5);
    f.install();
    f.get();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(f.fake().lists, 0, "asked with no change since the install");
    f.fake().started = Some(SystemTime::now() + Duration::from_secs(1));
    f.touch_database(6);
    f.get();
    until("first look", || f.fake().lists == 1);
    thread::sleep(Duration::from_millis(50));
    f.phase("restart");
    // Live's list cannot be read: again, but not at once
    f.fake().list_error = "bad list".into();
    f.touch_database(7);
    f.get();
    until("second look", || f.fake().lists == 2);
    for _ in 0..3 {
        thread::sleep(Duration::from_millis(20));
        f.get();
    }
    assert_eq!(f.fake().lists, 2);
    f.fake().list_error.clear();
    f.fake().list = vec![f.vst3("Vital.vst3").join(SO).to_str().unwrap().into()];
    until("ready", || f.get()["rows"][0]["phase"] == "ready");
    assert_eq!(f.fake().lists, 3);
    f.touch_database(8);
    f.get();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(f.fake().lists, 3);
}

/// Live is off: its old list says nothing.
#[test]
fn no_look_without_live() {
    let f = Push::new();
    f.install();
    f.fake().started = None;
    f.touch_database(6);
    f.get();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(f.fake().lists, 0);
}

#[test]
fn errors_shown() {
    let f = Push::new();
    let state = f.top.join("p/state.json");
    let cut = r#"{"version": 1, "pending": {"plugin": "..", "name": "P", "folder": "x"}}"#;
    fs::write(&state, cut).unwrap();
    until("the try to end it", || f.get()["error"] != "");
    let a = f.get();
    let e = a["error"].as_str().unwrap();
    assert!(e.contains("was not finished"), "{e}");
    assert_eq!(a["rows"].as_array().unwrap().len(), 1);
    until("no try", || !f.all.page().finishes);
    fs::write(&state, "{").unwrap();
    let a = f.get();
    assert_eq!((a["error"] == "", &a["rows"]), (false, &json!([])));
    f.all.owner.started(Err("no user ableton".into()));
    let a = f.get();
    assert_eq!(
        (&a["error"], &a["rows"]),
        (&json!("no user ableton"), &json!([]))
    );
    let e = f.post("/install", r#"{"id":"vital"}"#, 503);
    assert_eq!(e, "no user ableton");
}

/// An update has the turn: its words, and the turn here is free again.
#[test]
fn update_and_job() {
    let mut f = Push::new();
    f.part = Part::new();
    let mut owner = f.part.owner.clone();
    owner.paths = f.all.owner.paths.clone();
    let fake = f.fake.clone();
    let tools = |_: &Stop| -> Tools { panic!("no job may run") };
    let list = Box::new(|| Ok(Vec::new()));
    let all = Plugins::new(owner, Box::new(Played(fake)), Box::new(tools), list, None);
    let mut all = Arc::into_inner(all).unwrap();
    all.recipes = f.all.recipes.clone();
    let _ = all.store.set(f.all.store.get().unwrap().clone());
    f.all = Arc::new(all);
    let update = crate::turns::UPDATE;
    let held = f.part.app.link.turn(Turn::Update).unwrap();
    for (path, body) in OTHERS {
        assert_eq!(f.post(path, body, 409), update);
        assert_eq!(f.all.owner.now(), Now::Nothing);
    }
    drop(held);
    assert!(f.fake().restarts.is_empty() && !f.all.page().job.running);
}

#[test]
fn start_error_shown() {
    let f = Push::new();
    let why = "Live could not be started again: x. Turn Push off and on.";
    f.fake().trouble = why.into();
    assert_eq!(f.get()["error"], why);
    fs::write(f.top.join("p/state.json"), "{").unwrap();
    let e = f.get()["error"].as_str().unwrap().to_owned();
    assert!(e.starts_with(&format!("{why} ")), "{e}");
}

/// Parsing and text are kept, never what is shown: a change of the same length and time counts too.
#[test]
fn the_page_never_shows_an_old_state() {
    let f = Push::new();
    fs::write(f.top.join("p/state.json"), "").unwrap(); // the first look, too
    assert!(!f.get()["error"].as_str().unwrap().is_empty());
    fs::remove_file(f.top.join("p/state.json")).unwrap();
    f.install();
    let first = f.get();
    assert_eq!(
        (f.get(), &first["rows"][0]["phase"]),
        (first.clone(), &json!("restart"))
    );
    let path = f.top.join("p/state.json");
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("\"restart\"", "\"removed\"")).unwrap();
    let file = fs::File::options().append(true).open(&path).unwrap();
    file.set_modified(time).unwrap();
    assert_eq!(f.get()["rows"][0]["phase"], "removed");
    fs::write(&path, "{").unwrap();
    assert!(!f.get()["error"].as_str().unwrap().is_empty());
    fs::write(&path, &text).unwrap();
    assert_eq!(f.get(), first);

    f.fake().scan = Scan::Off;
    f.fake().busy = true;
    let now = f.get();
    assert_eq!(
        (&now["scan"], &now["restarting"]),
        (&json!("off"), &json!(true))
    );
    fs::remove_dir_all(f.vst3("Vital.vst3")).unwrap();
    assert_eq!(f.get()["rows"][0]["installed"], false);
    f.all.page().job.notes.push("news".into());
    assert_eq!(
        f.get()["job"]["notes"].as_array().unwrap().last().unwrap(),
        "news"
    );
    fs::remove_file(&path).unwrap();
    assert_eq!(f.get()["rows"][0]["managed"], false);
}

#[test]
fn read_only_keeps_state() {
    let f = Push::new();
    f.install();
    let hello = |hello: &mut Value| hello["read_only"] = json!(true);
    let part = Part::with(hello);
    let mut owner = part.owner.clone();
    assert!(matches!(
        &owner.app.hello,
        Hello {
            read_only: true,
            ..
        }
    ));
    owner.paths = f.all.owner.paths.clone();
    let says = f.fake.clone();
    let list = move || -> Result<Vec<String>, String> {
        says.lock().unwrap().lists += 1;
        Ok(Vec::new())
    };
    let tools = |_: &Stop| -> Tools { panic!("no job may run") };
    let others = Box::new(Played(f.fake.clone()));
    let all = Plugins::new(owner, others, Box::new(tools), Box::new(list), None);
    let _ = all.store.set(f.all.store.get().unwrap().clone());
    f.fake().started = Some(SystemTime::now());
    f.touch_database(9);
    all.look();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(all.look().rows[0].phase, "restart");
    assert_eq!(f.fake().lists, 0);
}

/// Presets of a removed plugin and old bundles go when Live is back. Until then no job starts.
#[test]
fn tidy_after_restart() {
    let f = Push::new();
    f.install();
    f.post("/remove", r#"{"id":"vital"}"#, 200);
    let (go, hold) = channel();
    f.fake().hold = Some(hold);
    f.post("/restart", "", 200);
    until("apply", || !f.vst3("Vital.vst3").exists());
    thread::sleep(Duration::from_millis(30));
    assert!(!f.tmp().is_empty(), "deleted while Live is stopped");
    f.post("/install", r#"{"id":"vital"}"#, 409);
    drop(go);
    until("tidy", || f.tmp().is_empty());
    f.idle();
    assert_eq!(f.install().error, "");
}

/// Live did not end: nothing changes, and nobody hears of new plugins.
#[test]
fn restart_without_a_stop() {
    let f = Push::new();
    f.install();
    f.fake().skips = true;
    f.restart();
    f.phase("restart");
    assert!(f.part.newest().is_empty());
    f.fake().skips = false;
    f.restart();
    f.phase("ready");
}

/// The store is taken for too long: Live is not stopped.
#[test]
fn restart_waits_for_the_store_first() {
    let f = Push::new();
    f.install();
    let held = f.all.store().unwrap().hold(Duration::ZERO).unwrap();
    f.post("/restart", "", 409);
    assert!(f.fake().restarts.is_empty());
    assert_eq!(f.all.owner.now(), Now::Nothing);
    drop(held);
    f.restart();
    f.phase("ready");
}

// ---- add ----

#[test]
fn add_upload() {
    let f = Push::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let say = seen.clone();
    f.bench.write().unwrap().helps = Arc::new(move |args| {
        assert_eq!(args[0], "scan");
        say.lock().unwrap().extend(tree(args[1])); // one for the folder, one for the loose file
        Some(Ok(
            br#"{"bundles": [], "presets": 0, "unknown": 0}"#.to_vec()
        ))
    });
    let body = form(&[
        (b"My Set/deep/a.vital", "a.vital", b"A"),
        (b"My Set/b.vital", "b.vital", b"B"),
        (b"", "c.txt", b"C"),
    ]);
    assert_eq!(
        f.ask("POST", "/add", body, KIND),
        (200, json!({ "ok": true }))
    );
    let j = f.wait();
    assert_eq!((&j.error[..], j.what), ("", "add"));
    assert_eq!(j.notes, ["No plugin or known preset in this file."]);
    let want = [
        "My Set",
        "My Set/b.vital",
        "My Set/deep",
        "My Set/deep/a.vital",
        "c.txt",
    ];
    assert_eq!(*seen.lock().unwrap(), want);
    assert_eq!(f.tmp(), [""; 0]);
    assert!(!f.fake().racks, "no plugin came, but racks went on");
}

/// A plugin came in: what it needs goes on.
#[test]
fn add_turns_on_switches() {
    let f = Push::new();
    let body = form(&[(b"a.zip", "f", b"PK\x03\x04")]);
    f.bench.write().unwrap().helps = Arc::new(|args| match args[0].to_str().unwrap() {
        "scan" => {
            let bundle = Path::new(args[1]).join("lib/Vital.vst3");
            let said = json!({ "bundles": [{ "path": bundle, "system": "linux" }] });
            Some(Ok(said.to_string().into_bytes()))
        }
        _ => quick(args),
    });
    assert_eq!(f.ask("POST", "/add", body, KIND).0, 200);
    let j = f.wait();
    assert_eq!((&j.error[..], j.notes.len()), ("", 2), "{:?}", j.notes);
    assert!(f.fake().racks);
}

#[test]
fn a_client_that_leaves_ends_the_upload() {
    let f = Push::new();
    let whole = form(&[(b"", "a.txt", b"slow")]);
    let to = f.begin_upload(&whole, whole.len() / 2);
    let other = form(&[(b"", "b", b"x")]);
    let (status, said) = f.ask("POST", "/add", other, KIND);
    assert_eq!(
        (status, &said["error"]),
        (409, &json!("Another job is running."))
    );
    to.shutdown(Shutdown::Both).unwrap();
    drop(to);
    let e = f.wait().error;
    assert!(e.starts_with("The upload was cut off: "), "{e}");
    assert_eq!(f.tmp(), [""; 0]);
}

#[test]
fn slow_uploads_come_in_and_cancel_ends_them() {
    let f = Push::new();
    let whole = form(&[(b"", "a.txt", b"slow")]);
    let half = whole.len() / 2;
    let mut to = f.begin_upload(&whole, half);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(f.all.page().job.step, "Uploading");
    to.write_all(&whole[half..]).unwrap();
    let (status, said) = answer_of(&mut to);
    assert_eq!((status, &said[..]), (200, "{\n  \"ok\": true\n}\n"));
    f.wait();

    let mut to = f.begin_upload(&whole, half);
    let start = Instant::now();
    f.post("/cancel", "", 200);
    assert_eq!(f.wait().error, "The job was stopped.");
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(answer_of(&mut to).0, 500);
    assert_eq!(f.tmp(), [""; 0]);
}

// ---- the start ----

impl Push {
    /// As after a new start of the program: the old store has ended.
    fn new_start(mut self) -> Push {
        let mut owner = Owner::new(&self.part.app).unwrap();
        owner.paths = self.all.owner.paths.clone();
        let (tools, says) = (self.bench.clone(), self.fake.clone());
        let list = move || Ok(says.lock().unwrap().list.clone());
        let all = Plugins::new(
            owner,
            Box::new(Played(self.fake.clone())),
            Box::new(move |stop| tools.read().unwrap().tools(stop)),
            Box::new(list),
            None,
        );
        let mut all = Arc::into_inner(all).unwrap();
        all.recipes = self.all.recipes.clone();
        self.all = Arc::new(all);
        self.fake().did.clear();
        self
    }

    fn end_store(&self) {
        self.bench.write().unwrap().shop.store = None;
    }
}

/// Live comes back before the slow part, and after its plugins are in place. If it is off, it comes
/// back first.
#[test]
fn start_order() {
    for is_off in [false, true] {
        let f = Push::new();
        f.bench
            .read()
            .unwrap()
            .put(f.vst3("Vital.vst3/a"), "by hand");
        f.install();
        fs::remove_dir_all(f.vst3("Vital.vst3")).unwrap(); // cut between two renames
        let junk = f
            .bench
            .read()
            .unwrap()
            .put(f.top.join("p/tmp/job-1/a"), "x");
        f.end_store();
        let f = f.new_start();
        f.fake().is_off = is_off;
        let (so, left, all) = (f.vst3("Vital.vst3").join(SO), junk.clone(), f.all.clone());
        f.fake().on_recover = Some(Box::new(move || {
            assert_eq!(so.exists(), !is_off, "Live and its plugin");
            assert!(left.exists(), "Live waits for the slow part");
            let e = all.begin(Turn::Job).map(drop).unwrap_err();
            assert_eq!((e.status.as_u16(), &e.text[..]), (409, STARTS));
        }));
        f.all.start();
        assert_eq!(f.fake().did, ["recover", "back", "racks"]);
        assert!(!junk.exists() && f.vst3("Vital.vst3").join(SO).exists());
        assert_eq!(f.all.owner.now(), Now::Nothing);
        assert_eq!(f.install().error, "");
    }
}

/// It would write into the work folder that the start empties.
#[test]
fn start_ends_a_left_over_helper_first() {
    use std::os::unix::process::CommandExt;
    let f = Push::new();
    let (dir, job) = (f.top.join("p/helper"), f.top.join("p/tmp/job-9"));
    let script = format!(
        "import os\nn = 0\nwhile n < 100000:\n  os.makedirs({job:?}, exist_ok=True)\n  \
         open(f'{job}/{{n}}', 'w').close()\n  n += 1\n",
        job = job.to_str().unwrap()
    );
    let script = f
        .bench
        .read()
        .unwrap()
        .put(dir.join("plugin_job.py"), &script);
    f.end_store();
    let f = f.new_start();
    let mut command = std::process::Command::new("python3");
    command.arg("-I").arg(script).env("PUSH_HACK_LIMIT", "60");
    let mut left = command.process_group(0).spawn().unwrap();
    until("it writes", || job.join("9").exists());
    f.all.start();
    assert_eq!(f.tmp(), [""; 0]);
    assert!(!left.wait().unwrap().success());
}

/// The program before is not gone yet, and holds the lock.
#[test]
fn start_waits_for_the_owner_before() {
    let f = Push::new();
    f.install();
    let old = f.all.clone();
    let f = f.new_start();
    thread::scope(|all| {
        let start = all.spawn(|| f.all.start());
        thread::sleep(Duration::from_millis(100));
        let a = f.get();
        assert_eq!((&a["error"], &a["rows"]), (&json!(STARTS), &json!([])));
        assert_eq!(f.post("/install", r#"{"id":"vital"}"#, 409), STARTS);
        assert!(!start.is_finished() && f.fake().did.is_empty());
        f.end_store();
        drop(old);
        start.join().unwrap();
    });
    f.phase("restart");
}

/// Live starts also when plugins can never work here, or when a part of the start panics.
#[test]
fn start_brings_live_back_anyway() {
    let f = Push::new();
    f.end_store();
    let mut f = f.new_start();
    Arc::get_mut(&mut f.all).unwrap().recipes = Err("recipe 0: no id".into());
    f.all.start();
    assert_eq!(f.fake().did, ["recover"]);
    let why = "Plugins cannot be installed on this system: recipe 0: no id";
    assert_eq!(f.get()["error"], why);
    assert_eq!(f.post("/install", r#"{"id":"vital"}"#, 503), why);
    let lock = std::fs::File::open(f.all.owner.paths.dir.join("owner.lock")).unwrap();
    let free = rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive);
    assert_eq!(free, Err(Errno::WOULDBLOCK));

    let f = Push::new();
    f.end_store();
    let f = f.new_start();
    f.fake().on_recover = Some(Box::new(|| panic!("boom")));
    f.all.start();
    assert_eq!(f.fake().did, ["recover", "racks"]);
    assert_eq!(f.all.owner.now(), Now::Nothing);
}

/// With a made-up Wine, not installed yet.
fn with_wine(says: impl FnOnce(&mut Value)) -> (Push, Arc<Wine>) {
    let f = Push::with(|_, _| {}, says);
    let wine = Wine::new(&f.top);
    wine.installed.store(false, Ordering::Relaxed);
    f.all.store().ok().unwrap().set_wine(wine.clone());
    (f, wine)
}

fn windows_of(f: &Push) -> Value {
    let mut all = f.get()["windows"].take();
    assert_eq!(all["download"].take(), crate::winplugins::DOWNLOAD);
    all
}

const ON: &str = r#"{"on":true,"delete":false}"#;
const OFF: &str = r#"{"on":false,"delete":false}"#;
const ALL_GOES: &str = r#"{"on":false,"delete":true}"#;

/// The page can tell a Wine of another build from a damaged one.
#[test]
fn an_old_wine_is_not_a_damaged_one() {
    let (f, wine) = with_wine(|_| {});
    f.post("/windows", ON, 200);
    assert_eq!(f.wait().error, "");
    wine.broken.store(true, Ordering::Relaxed);
    let damaged = windows_of(&f);
    assert_eq!(damaged["ready"], false);
    assert_eq!(damaged["old"], Value::Null);
    wine.old.store(true, Ordering::Relaxed);
    let old = windows_of(&f);
    assert_eq!(old["ready"], false);
    assert_eq!(old["old"], true);
    // Repair is the same request as Turn on, and renews it
    f.post("/windows", ON, 200);
    assert_eq!(f.wait().error, "");
    let whole = windows_of(&f);
    assert_eq!(whole["ready"], true);
    assert_eq!(whole["old"], Value::Null);
}

#[test]
fn turns_windows_plugins_on_and_off() {
    let (f, wine) = with_wine(|_| {});
    let shown = |on, there, bytes: u64, waits| {
        json!({"on": on, "ready": there, "installed": there, "bytes": bytes,
            "download": null, "waits": waits})
    };
    assert_eq!(windows_of(&f), shown(false, false, 0, false));
    f.post("/windows", ON, 200);
    assert_eq!(f.all.page().job.what, "windows");
    assert_eq!(f.wait().error, "");
    let on = shown(true, true, 2_600_000_000, false);
    assert_eq!(windows_of(&f), on);
    // one that is in: off waits for the restart
    put_in(&f.bench.read().unwrap().shop, "Win", "w");
    assert_eq!(f.get()["rows"][1]["windows"], true);
    assert_eq!(f.get()["rows"][0]["windows"], false);
    assert_eq!(f.get()["rows"][0]["sleep"], json!({}));
    assert_eq!(f.get()["rows"][1]["sleep"], json!({"Win.vst3": true}));
    f.post("/sleep", r#"{"plugin":"Win.vst3","on":""}"#, 200);
    assert_eq!(f.get()["rows"][1]["sleep"], json!({"Win.vst3": false}));
    f.post("/sleep", r#"{"plugin":"Win.vst3","on":"on"}"#, 200);
    assert_eq!(f.get()["rows"][1]["sleep"], json!({"Win.vst3": true}));
    f.post("/windows", OFF, 200);
    assert_eq!(windows_of(&f), shown(false, true, 2_600_000_000, true));
    assert_eq!(f.get()["restart_needed"], true);
    f.restart();
    assert_eq!(windows_of(&f), shown(false, true, 2_600_000_000, false));
    assert_eq!(f.get()["restart_needed"], false);
    // Wine is whole: only the switch, no job
    f.post("/windows", ON, 200);
    assert_eq!(windows_of(&f)["on"], true);
    f.post("/windows", OFF, 200);
    f.restart();
    // nothing in place: all of it goes at once
    assert_eq!(wine.asked(), ["on"]);
    f.post("/windows", ALL_GOES, 200);
    assert_eq!(f.wait().error, "");
    assert_eq!(wine.asked(), ["delete []"]);
    assert_eq!(windows_of(&f), shown(false, false, 0, false));
    assert_eq!(f.get()["rows"].as_array().unwrap().len(), 1);
}

/// Scanning is not turned on for plugins that Live must not get.
#[test]
fn off_needs_no_restart() {
    let (f, _) = with_wine(|_| {});
    f.post("/windows", ON, 200);
    f.wait();
    put_in(&f.bench.read().unwrap().shop, "Win", "w");
    f.fake().scan = Scan::Off;
    f.restart();
    f.post("/windows", OFF, 200);
    f.restart();
    assert_eq!(f.get()["restart_needed"], false);
    f.restart();
    assert_eq!(f.fake().restarts, [Some(true), None, None]);
    f.post("/windows", ON, 200);
    f.wait();
    f.restart();
    assert_eq!(f.fake().restarts[3], Some(true));
}

#[test]
fn turn_on_fails() {
    let (f, wine) = with_wine(|_| {});
    *wine.fails.lock().unwrap() = "no net".into();
    f.post("/windows", ON, 200);
    let e = "Windows plugins could not be turned on: no net";
    assert_eq!(f.wait().error, e);
    assert_eq!(windows_of(&f)["on"], false);
    assert!(!f.top.join("p/windows.json").exists());
}

#[test]
fn windows_route() {
    let (f, wine) = with_wine(|_| {});
    for bad in ["{}", r#"{"on":true}"#, r#"{"on":"on","delete":false}"#] {
        f.post("/windows", bad, 400);
    }
    let (go, began) = f.blocks();
    f.post("/install", r#"{"id":"vital"}"#, 200);
    began.recv().unwrap();
    for ask in [ON, OFF, ALL_GOES] {
        assert_eq!(f.post("/windows", ask, 409), "Another job is running.");
    }
    go.send(()).unwrap();
    f.wait();
    f.fake().busy = true;
    assert_eq!(f.post("/windows", OFF, 409), LIVE);
    f.fake().busy = false;
    assert_eq!(wine.asked(), [""; 0]);

    let (f, wine) = with_wine(|hello| hello["read_only"] = json!(true));
    assert_eq!(f.post("/windows", ON, 403), "read-only mode");
    assert_eq!(wine.asked(), [""; 0]);
    let f = Push::new(); // without Wine
    f.post("/windows", ON, 409);
    f.post("/windows", OFF, 200);
}
