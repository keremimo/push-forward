//! A made-up GitHub, a Push to update, and the cut of the power at every point.

use super::check::Release;
use super::swap::*;
use super::*;
use crate::tests::go::Folder;
use crate::tests::part::Part;
use axum::body::Body;
use flate2::Compression;
use flate2::write::GzEncoder;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicI64;
use std::time::UNIX_EPOCH;

pub const OLD: &str = "0.1.10-alpha";
pub const NEW: &str = "0.1.11-alpha";

thread_local! {
    static CUT: RefCell<Cut> = const { RefCell::new(None) };
}

/// Called at each point of this thread where the power can go.
type Cut = Option<Box<dyn FnMut(&str)>>;

pub fn on_cut(f: Cut) {
    CUT.set(f);
}

pub fn cut(what: &str) {
    CUT.with_borrow_mut(|f| {
        if let Some(f) = f {
            f(what);
        }
    });
}

/// Answers GETs. What it is asked for: `gets`, without /list.
pub struct Server {
    pub url: String,
    pub all: Arc<Mutex<Pages>>,
}

#[derive(Default)]
pub struct Pages {
    pub list: String,
    /// Of the list.
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub etag: String,
    pub files: HashMap<String, Vec<u8>>,
    /// Paths with this end get a 500.
    pub fail: String,
    pub slow: Duration,
    pub gets: Vec<String>,
    /// Requests for the list: their header lines, in small letters.
    pub lists: Vec<Vec<String>>,
}

impl Server {
    pub fn new() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let all = Arc::new(Mutex::new(Pages {
            status: 200,
            ..Pages::default()
        }));
        let pages = all.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let pages = pages.clone();
                thread::spawn(move || {
                    let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                    let Some(first) = lines.next() else { return };
                    let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                    let head = lines.take_while(|l| !l.is_empty());
                    let head: Vec<_> = head.map(|l| l.to_ascii_lowercase()).collect();
                    let (status, more, body, slow) = pages.lock().unwrap().answer(&path, head);
                    thread::sleep(slow);
                    let size = body.len();
                    let mut to = &stream;
                    let _ = write!(
                        to,
                        "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {size}\r\n"
                    );
                    for (name, value) in more {
                        let _ = write!(to, "{name}: {value}\r\n");
                    }
                    let _ = to.write_all(b"\r\n");
                    let _ = to.write_all(&body);
                });
            }
        });
        Server { url, all }
    }

    pub fn pages(&self) -> std::sync::MutexGuard<'_, Pages> {
        self.all.lock().unwrap()
    }
}

type Reply = (u16, Vec<(String, String)>, Vec<u8>, Duration);

impl Pages {
    fn answer(&mut self, path: &str, head: Vec<String>) -> Reply {
        if path == "/list" {
            let known = format!("if-none-match: {}", self.etag);
            let same = !self.etag.is_empty() && head.contains(&known);
            self.lists.push(head);
            let mut more = self.headers.clone();
            let (status, body) = match self.status {
                200 if same => (304, Vec::new()),
                200 => {
                    more.push(("ETag".into(), self.etag.clone()));
                    (200, self.list.clone().into_bytes())
                }
                status => (status, Vec::new()),
            };
            return (status, more, body, self.slow);
        }
        self.gets.push(path.into());
        if !self.fail.is_empty() && path.ends_with(&self.fail) {
            return (500, Vec::new(), Vec::new(), Duration::ZERO);
        }
        match self.files.get(path) {
            Some(body) => (200, Vec::new(), body.clone(), Duration::ZERO),
            None => (404, Vec::new(), Vec::new(), Duration::ZERO),
        }
    }
}

/// The Push itself, as a test wants it.
pub struct Fake {
    pub now: Mutex<SystemTime>,
    pub layout: AtomicI64,
    pub says: Mutex<Result<String, String>>,
    pub hook: Mutex<Option<u32>>,
    pub free: Mutex<Option<u64>>,
    /// Why the helper cannot start.
    pub no_helper: Mutex<Option<String>>,
    pub started: Mutex<Vec<PathBuf>>,
    pub helper: Mutex<Option<mpsc::Sender<Result<(), String>>>>,
}

impl Machine for Arc<Fake> {
    fn now(&self) -> SystemTime {
        *self.now.lock().unwrap()
    }
    fn layout(&self) -> i64 {
        self.layout.load(Ordering::Relaxed)
    }
    fn version_of(&self, program: &Path) -> Result<String, String> {
        assert!(program.exists());
        self.says.lock().unwrap().clone()
    }
    fn loaded_hook(&self) -> Option<u32> {
        *self.hook.lock().unwrap()
    }
    fn free(&self, _: &Path) -> Option<u64> {
        *self.free.lock().unwrap()
    }
    fn start_helper(&self, program: &Path) -> Result<apply::End, String> {
        self.started.lock().unwrap().push(program.into());
        if let Some(why) = &*self.no_helper.lock().unwrap() {
            return Err(why.clone());
        }
        let (send, end) = mpsc::channel();
        *self.helper.lock().unwrap() = Some(send);
        Ok(end)
    }
}

/// A Push with all hacks, and a GitHub.
pub struct World {
    pub top: Folder,
    pub server: Server,
    pub fake: Arc<Fake>,
    pub installed: String,
    pub keys: Vec<&'static str>,
    /// Of the next release: contents by path.
    pub files: BTreeMap<String, Vec<u8>>,
    pub list: Vec<Value>,
    pub no_address: bool,
}

pub const GUARDS: [&str; 3] = [KNOWN_OS, WATCH, GUARD];

fn new_text(path: &str) -> String {
    match path {
        KNOWN_OS => "3.23\n3.24\n".into(),
        WATCH | GUARD => "#!/bin/sh\n# new\nexit 0\n".into(),
        _ => format!("new {path}"),
    }
}

impl World {
    pub fn new(installed: &str) -> World {
        let top = Folder::new();
        let world = World {
            server: Server::new(),
            fake: Arc::new(Fake {
                now: Mutex::new(UNIX_EPOCH + Duration::from_secs(1_798_000_000)),
                layout: AtomicI64::new(1),
                says: Mutex::new(Ok(String::new())),
                hook: Mutex::default(),
                free: Mutex::new(Some(1 << 30)),
                no_helper: Mutex::default(),
                started: Mutex::default(),
                helper: Mutex::default(),
            }),
            installed: installed.into(),
            keys: vec!["release", "spare"],
            files: ORDER.map(|p| (p.into(), new_text(p).into())).into(),
            list: Vec::new(),
            no_address: false,
            top,
        };
        for path in ORDER {
            let dest = world.dest(path);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::write(&dest, format!("old {path}")).unwrap();
            let mode = if path == KNOWN_OS { 0o644 } else { 0o755 };
            fs::set_permissions(&dest, fs::Permissions::from_mode(mode)).unwrap();
        }
        fs::create_dir(world.dir()).unwrap();
        fs::create_dir_all(world.script().parent().unwrap()).unwrap();
        world
    }

    pub fn dir(&self) -> PathBuf {
        self.top.0.join("update")
    }
    pub fn dest(&self, path: &str) -> PathBuf {
        self.top.0.join("hacks").join(path)
    }
    pub fn script(&self) -> PathBuf {
        self.top.0.join("User Library/Remote Scripts/PushHack")
    }

    pub fn setup(&self) -> Setup {
        Setup {
            installed: self.installed.clone(),
            slug: "push-hack".into(),
            url: match self.no_address {
                true => String::new(),
                false => self.server.url.clone() + "/list",
            },
            dir: self.dir(),
            state: self.dir().join("release-state.json"),
            keys: self.keys.iter().map(|k| sign::tests::key(k)).collect(),
            allowed: vec![self.server.url.clone() + "/"],
            targets: ORDER.map(|p| (p, self.dest(p))).into(),
            script: Some(self.script()),
            settings: Settings::open(self.dir().join("settings.json")),
            machine: Box::new(self.fake.clone()),
        }
    }

    pub fn checker(&self) -> Checker {
        Checker::new(Arc::new(self.setup()))
    }

    pub fn later(&self, time: Duration) {
        *self.fake.now.lock().unwrap() += time;
    }

    /// The archive of `files`, and its manifest.
    pub fn build(&self, version: &str) -> (Value, Vec<u8>) {
        self.build_with(version, |path| path.into())
    }

    pub fn build_with(&self, version: &str, name: impl Fn(&str) -> String) -> (Value, Vec<u8>) {
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (path, body) in &self.files {
            let mut head = tar::Header::new_gnu();
            let name = format!("push-hack-{version}/{}", name(path));
            head.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            head.set_size(body.len() as u64);
            head.set_mode(0o755);
            head.set_cksum();
            tar.append(&head, &body[..]).unwrap();
        }
        let packed = tar.into_inner().unwrap().finish().unwrap();
        let hash = |b: &[u8]| hex(<sha2::Sha256 as sha2::Digest>::new_with_prefix(b));
        let files = self.files.iter();
        let files = files.map(|(p, b)| json!({ "path": p, "sha256": hash(b), "size": b.len() }));
        let manifest = json!({
            "version": version,
            "shm_protocol": 1,
            "layout": 1,
            "files": files.collect::<Value>(),
            "tarball": {
                "name": format!("push-hack-{version}.tar.gz"),
                "sha256": hash(&packed),
                "size": packed.len(),
            },
        });
        (manifest, packed)
    }

    /// Puts a release on the server, with these signatures.
    pub fn put(&mut self, listed: &str, manifest: &Value, packed: &[u8], keys: &[&str]) -> Release {
        let text = manifest.to_string().into_bytes();
        let name = manifest["tarball"]["name"].as_str().unwrap().to_owned();
        let mut files = vec![
            (sign::MANIFEST.to_owned(), text.clone()),
            (name, packed.into()),
        ];
        for key in keys {
            files.push((sign::tests::key(key).asset(), sign::tests::sign(key, &text)));
        }
        let mut assets = Vec::new();
        for (name, body) in files {
            let path = format!("/{listed}/{name}");
            let url = format!("{}{path}", self.server.url);
            assets.push(json!({ "name": name, "browser_download_url": url, "size": body.len() }));
            self.server.pages().files.insert(path, body);
        }
        let one = json!({ "tag_name": format!("v{listed}"), "html_url": "https://github.com/x", "assets": assets });
        self.list.push(one);
        self.publish();
        *self.fake.says.lock().unwrap() = Ok(manifest["version"].as_str().unwrap().into());
        check::tests::releases_of(&json!([self.list.last()])).remove(0)
    }

    pub fn publish(&self) {
        self.server.pages().list = json!(self.list).to_string();
    }

    pub fn add(&mut self, listed: &str, signed: &str, keys: &[&str]) -> Release {
        let (manifest, packed) = self.build(signed);
        self.put(listed, &manifest, &packed, keys)
    }

    /// One update with a checker of its own. Ok: the helper runs.
    pub fn run(&self, release: &Release) -> Result<(apply::End, Pending), String> {
        let checker = self.checker();
        apply::run(&self.setup(), Some(&checker), release, &|_| {})
    }

    pub fn state(&self, path: &str) -> String {
        match fs::read(self.dest(path)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => "missing".into(),
            Err(e) => e.to_string(),
            Ok(text) if text == format!("old {path}").into_bytes() => "old".into(),
            Ok(text) if text == new_text(path).into_bytes() => "new".into(),
            Ok(text) => format!("bad: {}", String::from_utf8_lossy(&text)),
        }
    }

    /// Every file is in this state, or missing where it was missing before.
    #[track_caller]
    pub fn all(&self, want: &str, missing: &[&str]) {
        for path in ORDER {
            let want = match want == "old" && missing.contains(&path) {
                true => "missing",
                false => want,
            };
            assert_eq!(self.state(path), want, "{path}");
            assert!(!beside(&self.dest(path), ".new").exists(), "{path}.new");
        }
    }

    pub fn asked_for_archive(&self) -> bool {
        self.server
            .pages()
            .gets
            .iter()
            .any(|p| p.ends_with(".tar.gz"))
    }

    pub fn has_record(&self) -> bool {
        self.dir().join(PENDING).exists()
    }
}

fn ask(updates: &Arc<Updates>, method: &str, path: &str, body: &str) -> (u16, String) {
    let request = axum::http::Request::builder().method(method);
    let request = request
        .uri(format!("/api/update/{path}"))
        .body(Body::from(body.to_owned()));
    let answer = Part::ask(routes(updates.clone()), request.unwrap());
    let text = String::from_utf8(answer.body().to_vec()).unwrap();
    (answer.status().as_u16(), text)
}

fn updates(world: &World, part: &Part) -> Arc<Updates> {
    part.agree();
    Updates::with(world.setup(), part.app.link.clone())
}

#[test]
fn the_page_checks_installs_and_acknowledges() {
    let (mut w, part) = (World::new(OLD), Part::new());
    w.add(NEW, NEW, &["release"]);
    let u = updates(&w, &part);
    let empty = concat!(
        r#"{"disabled":"","installed":"0.1.10-alpha","latest":null,"available":false,"refused":"","#,
        r#""needs_installer":false,"visible":false,"dismissed":"","last_check":null,"next_check":null,"#,
        r#""last_error":"","auto_check":true,"include_prerelease":true,"apply":null,"result":null}"#,
        "\n"
    );
    assert_eq!(ask(&u, "GET", "status", ""), (200, empty.into()));
    let (status, text) = ask(&u, "POST", "check", "");
    assert_eq!(status, 200);
    let latest = r#""latest":{"version":"0.1.11-alpha","tag":"v0.1.11-alpha","url":"https://github.com/x","prerelease":true},"available":true"#;
    assert!(
        text.contains(latest) && text.contains(r#""visible":true"#),
        "{text}"
    );
    assert!(
        text.contains(r#""last_check":"2026-12-23T04:26:40Z","next_check":"2026-12-24T04:26:40Z""#),
        "{text}"
    );
    let soon = (429, "checked less than a minute ago\n".into());
    assert_eq!(ask(&u, "POST", "check", ""), soon);
    part.said(r#"{"update":{"off":false,"offer":"0.1.11-alpha","installer":"","refused":"","phase":"","version":"","error":""}}"#);

    let (_, text) = ask(&u, "POST", "dismiss", r#"{"version":"0.1.11-alpha"}"#);
    assert!(
        text.contains(r#""visible":false"#) && text.contains(r#""available":true"#),
        "{text}"
    );
    let (_, text) = ask(&u, "POST", "settings", r#"{"include_prerelease":false}"#);
    assert!(
        text.contains(r#""latest":null"#)
            && text.contains(r#""auto_check":true,"include_prerelease":false"#)
    );
    let (_, text) = ask(
        &u,
        "POST",
        "settings",
        r#"{"auto_check":false,"include_prerelease":true}"#,
    );
    assert!(text.contains(r#""next_check":null"#), "{text}");
    assert_eq!(
        Settings::open(w.dir().join("settings.json")).get(),
        u.setup.settings.get()
    );

    for (method, path, body, status, says) in [
        ("POST", "status", "", 405, "GET only\n"),
        ("GET", "check", "", 405, "POST only\n"),
        ("GET", "dismiss", "", 405, "POST only\n"),
        ("GET", "apply", "", 405, "POST only\n"),
        ("GET", "ack", "", 405, "POST only\n"),
        ("DELETE", "settings", "", 405, "GET or POST only\n"),
        ("POST", "settings", "not json", 400, "invalid body\n"),
        (
            "POST",
            "settings",
            r#"{"auto_check":"x"}"#,
            400,
            "invalid body\n",
        ),
        (
            "POST",
            "dismiss",
            "{}",
            400,
            "body: {\"version\":\"...\"}\n",
        ),
        ("POST", "apply", "{}", 400, "body: {\"version\":\"...\"}\n"),
        (
            "POST",
            "apply",
            r#"{"version":"0.1.9"}"#,
            409,
            "that is not the newest release\n",
        ),
    ] {
        assert_eq!(
            ask(&u, method, path, body),
            (status, says.into()),
            "{method} {path} {body}"
        );
    }

    let (status, text) = ask(&u, "POST", "apply", r#"{"version":"0.1.11-alpha"}"#);
    assert!(
        status == 202 && text.contains(r#""apply":{"phase""#),
        "{status} {text}"
    );
    part.said(r#"{"turn":{"n":1,"do":"update"}}"#);
    crate::tests::go::until("restarting", || u.state().phase == "restarting");
    let busy = (429, "an update is already running\n".into());
    assert_eq!(
        ask(&u, "POST", "apply", r#"{"version":"0.1.11-alpha"}"#),
        busy
    );
    assert!(!part.heard().iter().any(|t| t.contains("turn_over")));
    // the helper went back and says why
    let result = r#"{"ok":false,"version":"0.1.11-alpha","error":"boom <1>","at":"2026-12-23T05:00:00+01:00"}"#;
    fs::write(w.dir().join("last_result.json"), result).unwrap();
    w.fake
        .helper
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Err("exit status 1".into()))
        .unwrap();
    part.said(r#"{"turn_over":{"n":1}}"#);
    assert_eq!(u.state(), ApplyState::failed(NEW, "boom <1>".into()));
    let (_, text) = ask(&u, "GET", "status", "");
    let result = r#""result":{"ok":false,"version":"0.1.11-alpha","from":"","error":"boom \u003c1\u003e","at":"2026-12-23T04:00:00Z","script_changed":false}"#;
    assert!(text.contains(result), "{text}");
    assert!(ask(&u, "POST", "ack", "").1.contains(r#""result":null"#));
}

/// Another job runs: 409 with Go's sentence, and nothing starts.
#[test]
fn go_can_say_no_to_an_install() {
    let (mut w, part) = (World::new(OLD), Part::new());
    w.add(NEW, NEW, &["release"]);
    let u = Updates::with(w.setup(), part.app.link.clone());
    u.checker.check(true).unwrap();
    let all = u.clone();
    let asks = thread::spawn(move || all.install(NEW).unwrap_err());
    part.want(r#"{"turn":{"n":1,"do":"update"}}"#);
    part.send(r#"{"turn":{"n":1,"refused":"A plugin job is running."}}"#);
    let no = asks.join().unwrap();
    assert_eq!(
        (no.status, &*no.text),
        (StatusCode::CONFLICT, "A plugin job is running.")
    );
    assert!(!u.state().runs());
    u.helper.store(true, Ordering::Relaxed); // of an update before this start
    assert_eq!(u.install(NEW).unwrap_err().text, BUSY);
    w.all("old", &[]);
}

#[test]
fn without_an_address_nothing_is_asked_and_nothing_offered() {
    let (mut w, part) = (World::new("0.2.1-alpha"), Part::new());
    let release = w.add("9.9.9", "9.9.9", &["release"]);
    w.no_address = true;
    // as the original project's build leaves it
    let cache = r#"{"last_check":"2026-12-22T10:00:00Z","format":1,"releases":[{"tag":"v9.9.9","version":"9.9.9","assets":[]}]}"#;
    let file = w.dir().join("release-state.json");
    fs::write(&file, cache).unwrap();
    let u = updates(&w, &part);
    u.begin();
    part.said(
        r#"{"update":{"off":true,"offer":"","installer":"","refused":"","phase":"","version":"","error":""}}"#,
    );
    assert_eq!(w.run(&release).unwrap_err(), NO_ADDRESS);
    // the same for our own screen
    let request = Request::get("/inside/update").body(Body::empty());
    let answer = Part::ask(routes(u.clone()), request.unwrap());
    let state = json!({"phase": "", "version": "", "error": ""});
    let want = json!({"no_address": true, "pending": "", "needs_installer": "", "refused": "", "state": state, "result": null});
    assert_eq!(
        serde_json::from_slice::<Value>(answer.body()).unwrap(),
        want
    );
    let (_, text) = ask(&u, "GET", "status", "");
    for want in [
        r#""disabled":"This build has no update address""#,
        r#""latest":null"#,
        r#""visible":false"#,
    ] {
        assert!(text.contains(want), "{text}");
    }
    let no = (409, format!("{NO_ADDRESS}\n"));
    assert_eq!(ask(&u, "POST", "check", ""), no);
    assert_eq!(ask(&u, "POST", "apply", r#"{"version":"9.9.9"}"#), no);
    ask(&u, "POST", "dismiss", r#"{"version":"9.9.9"}"#);
    assert_eq!(fs::read_to_string(file).unwrap(), cache);
    let pages = w.server.pages();
    assert!(pages.gets.is_empty() && pages.lists.is_empty());
}

/// The real helper: gets our environment and its words, and its end comes back.
#[test]
fn the_helper_starts_with_its_words() {
    let t = Folder::new();
    let program = t.0.join("push-manager.prev");
    fs::write(&program, "#!/bin/sh\necho \"$* $A\"; pwd; exit 4\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let path = |name: &str| t.0.join(name);
    let real = Real {
        paths: Paths {
            url: String::new(),
            slug: String::new(),
            release_keys: String::new(),
            bench_keys: String::new(),
            dir: path("update"),
            hacks: path("hacks"),
            logs: path("logs"),
            script: path("script"),
            init: path("init"),
        },
        environment: vec!["A=b=c".into(), "PATH=/usr/bin:/bin".into()],
    };
    let end = real.start_helper(&program).unwrap();
    let ended = end.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(ended, Err("exit status 4".into()));
    let said = fs::read_to_string(path("logs/update.log")).unwrap();
    let dir = path("update");
    assert_eq!(
        said,
        format!(
            "-finish-update -finish-in-rust -update-dir {} b=c\n/\n",
            dir.display()
        )
    );
    assert_eq!(real.layout(), 0);
    assert_eq!(real.loaded_hook(), None);
    fs::create_dir_all(path("hacks/push-display")).unwrap();
    let framebuf = path("hacks/push-display/framebuf");
    fs::write(&framebuf, b"HSUP\x07\0\0\0more").unwrap();
    assert_eq!(real.loaded_hook(), Some(7));
    fs::write(&framebuf, b"XSUP\x07\0\0\0").unwrap();
    assert_eq!(real.loaded_hook(), None);
}
