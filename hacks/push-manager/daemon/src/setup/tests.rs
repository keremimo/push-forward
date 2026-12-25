//! Installs on a made-up Push: a folder with /data and /etc, and services that only write down what they
//! are told.

use super::place::{HACKS, config, service};
use super::*;
use crate::safestart::Hook;
use crate::tests::go::Folder;
use crate::update::finish::Services;
use crate::update::sign::tests::{key, sign};
use crate::update::swap::{HOOK, MANAGER, ORDER, SCRIPT};
use crate::update::tests::on_cut;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

const NEW: &str = "1.0.0-beta.1";
const HACKS_AT: &str = "data/push-hack/hacks";

/// How it ended and what it said, see `Push::sh`.
type Said = Result<String, (String, String)>;

struct Fake {
    did: Vec<String>,
    /// The program that does not come up.
    sick: bool,
    hook: Hook,
    /// Of the screen, once Live was restarted.
    next: Hook,
    restart: Result<(), String>,
    can_restart: bool,
    busy: bool,
    free: u64,
    time: Duration,
    /// What a piece of shell says, by a word in it or in its variables.
    says: Vec<(&'static str, Said)>,
}

#[derive(Clone)]
struct Shared(Rc<RefCell<Fake>>);

impl Services for Shared {
    fn health(&mut self, _: &str) -> Result<String, String> {
        match self.0.borrow().sick {
            true => Err("no answer".into()),
            false => Ok(NEW.into()),
        }
    }
    fn act(&mut self, name: &str, action: &str) -> Result<(), String> {
        self.0.borrow_mut().did.push(format!("{action} {name}"));
        Ok(())
    }
    fn await_exit(&mut self, _: &str) {}
    fn is_alive(&self, _: &str) -> bool {
        true
    }
    fn clock(&self) -> Duration {
        self.0.borrow().time
    }
    fn sleep(&mut self, time: Duration) {
        self.0.borrow_mut().time += time;
    }
}

impl Push for Shared {
    fn sh(&mut self, text: &str, with: &[(&str, &str)]) -> Result<String, (String, String)> {
        let mut fake = self.0.borrow_mut();
        let with: Vec<_> = with
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let with = with.join(" ");
        let add = if text.contains("defaults") {
            "add "
        } else {
            ""
        };
        fake.did.push(format!("sh {add}{with}"));
        let said = fake
            .says
            .iter()
            .find(|(word, _)| with.contains(word) || text.contains(word));
        said.map_or(Ok(String::new()), |(_, said)| said.clone())
    }
    fn hook(&mut self) -> Hook {
        self.0.borrow().hook
    }
    fn is_busy(&mut self) -> bool {
        self.0.borrow().busy
    }
    fn can_restart(&mut self) -> bool {
        self.0.borrow().can_restart
    }
    fn restart(&mut self, asks: &mut dyn FnMut(bool)) -> Result<(), String> {
        asks(true);
        asks(false);
        let mut fake = self.0.borrow_mut();
        fake.did.push("restart Live".into());
        fake.restart.clone()?;
        fake.hook = fake.next;
        Ok(())
    }
    fn free(&self, _: &Path) -> Option<u64> {
        Some(self.0.borrow().free)
    }
}

struct World {
    top: Folder,
    fake: Shared,
}

fn program(version: &str) -> Vec<u8> {
    format!("#!/bin/sh\necho {version}\n").into()
}

impl World {
    fn new() -> World {
        let world = World {
            top: Folder::new(),
            fake: Shared(Rc::new(RefCell::new(Fake {
                did: Vec::new(),
                sick: false,
                hook: Hook::No,
                next: Hook::Yes,
                restart: Ok(()),
                can_restart: true,
                busy: false,
                free: 1 << 30,
                time: Duration::ZERO,
                says: Vec::new(),
            }))),
        };
        world.write(
            "etc/passwd",
            "root:x:0:0::/:/bin/sh\nableton:x:1000:100::/data:/bin/sh\n",
        );
        world.write("etc/group", "root:x:0:\nusers:x:100:\n");
        world.write("etc/os-release", "ID=x\nVERSION_ID=\"push-v3.23\"\n");
        world.write("etc/init.d/push3", "start-stop-daemon push3-launcher\n");
        fs::create_dir_all(world.at("data/Music/Ableton/User Library")).unwrap();
        world.release("release", |_| {});
        world
    }

    fn at(&self, path: &str) -> PathBuf {
        self.top.0.join("root").join(path)
    }
    fn dir(&self) -> PathBuf {
        self.top.0.join(FOLDER)
    }
    fn write(&self, path: &str, text: &str) {
        fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
        fs::write(self.at(path), text).unwrap();
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.at(path)).unwrap()
    }
    fn fake(&self) -> std::cell::RefMut<'_, Fake> {
        self.fake.0.borrow_mut()
    }
    fn did(&self, what: &str) -> bool {
        self.fake().did.iter().any(|did| did == what)
    }

    /// Sent by the app, signed with this key.
    fn release(&self, by: &str, change: impl Fn(&mut BTreeMap<String, Vec<u8>>)) {
        let mut files: BTreeMap<String, Vec<u8>> =
            ORDER.map(|path| (path.into(), program(NEW))).into();
        files.insert(HOOK.into(), b"new hook".into());
        files.insert(format!("{SCRIPT}/__init__.py"), b"new = 1".into());
        files.insert(format!("{SCRIPT}/sub/a.py"), b"a".into());
        change(&mut files);
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (path, body) in &files {
            let mut head = tar::Header::new_gnu();
            head.set_size(body.len() as u64);
            head.set_mode(0o600);
            tar.append_data(&mut head, format!("x-{NEW}/{path}"), &body[..])
                .unwrap();
        }
        let packed = tar.into_inner().unwrap().finish().unwrap();
        let hash =
            |b: &[u8]| crate::update::swap::hex(<sha2::Sha256 as sha2::Digest>::new_with_prefix(b));
        let one = |(path, b): (&String, &Vec<u8>)| json!({ "path": path, "sha256": hash(b), "size": b.len() });
        let manifest = json!({
            "version": NEW, "shm_protocol": 1, "layout": 1,
            "files": files.iter().map(one).collect::<Value>(),
            "tarball": { "name": "x.tar.gz", "sha256": hash(&packed), "size": packed.len() },
        });
        let manifest = manifest.to_string();
        let _ = fs::remove_dir_all(self.dir());
        fs::create_dir(self.dir()).unwrap();
        fs::write(self.dir().join("x.tar.gz"), packed).unwrap();
        fs::write(self.dir().join("manifest.json"), &manifest).unwrap();
        let signature = sign(by, manifest.as_bytes());
        fs::write(self.dir().join(key("release").asset()), signature).unwrap();
    }

    fn original(&self) {
        for path in [MANAGER, "push-catalog/push-catalog", HOOK] {
            self.write(&format!("{HACKS_AT}/{path}"), &format!("old {path}"));
        }
        for id in HACKS {
            self.write(&format!("{HACKS_AT}/{id}/hack.json"), "{ old }");
            self.write(&format!("etc/init.d/push-hack-{id}"), "old script");
            fs::set_permissions(
                self.at(&format!("etc/init.d/push-hack-{id}")),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        self.write("data/push-hack/update/pending.json", "{}");
        self.write(&format!("{HACKS_AT}/demo/hack.json"), "{ demo }");
        self.write("etc/init.d/push-hack-demo", "demo script");
        self.write("data/push-hack/data/demo/state", "mine");
        let script = "data/Music/Ableton/User Library/Remote Scripts/PushHack";
        self.write(&format!("{script}/gone.py"), "old");
        chown(self.at("data/push-hack"), Some(1000), Some(100)).unwrap();
    }

    fn run(&self, verb: &str, options: Options) -> Value {
        State::new(verb).save(&self.dir()); // as `begin`
        let place = Place(self.at(""));
        let push = Box::new(self.fake.clone());
        let mut work = Work::new(&self.dir(), place, push, vec![key("release")], verb);
        work.version = NEW.into();
        let ok = work.run(options);
        let state = state(&self.dir()).unwrap();
        assert_eq!(
            (state["done"].clone(), state["ok"].clone()),
            (true.into(), ok.into())
        );
        state
    }
    fn install(&self) -> Value {
        self.run("install", Options::default())
    }

    /// Name, owner, mode and contents of all.
    fn all(&self) -> BTreeMap<PathBuf, (u32, u32, u32, Vec<u8>)> {
        let mut all = BTreeMap::new();
        let mut folders = vec![self.at("")];
        while let Some(folder) = folders.pop() {
            for one in fs::read_dir(folder).unwrap() {
                let path = one.unwrap().path();
                let is = fs::symlink_metadata(&path).unwrap();
                let body = if is.is_dir() {
                    Vec::new()
                } else {
                    fs::read(&path).unwrap()
                };
                if is.is_dir() {
                    folders.push(path.clone());
                }
                all.insert(path, (is.uid(), is.gid(), is.mode() & 0o7777, body));
            }
        }
        all
    }
}

fn error(state: &Value) -> &str {
    state["error"].as_str().unwrap()
}

#[test]
fn first_install() {
    let w = World::new();
    let state = w.install();
    assert_eq!(error(&state), "");
    assert_eq!(state["notes"], json!([]));
    let is = |path: &str| {
        let is = fs::metadata(w.at(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        (is.uid(), is.gid(), is.mode() & 0o777)
    };
    for id in HACKS {
        assert_eq!(is(&format!("{HACKS_AT}/{id}")), (1000, 100, 0o755));
        assert_eq!(
            is(&format!("{HACKS_AT}/{id}/hack.json")),
            (1000, 100, 0o644)
        );
        assert_eq!(is(&format!("etc/init.d/push-hack-{id}")), (0, 0, 0o755));
        assert!(w.did(&format!("sh add S=push-hack-{id}")));
    }
    assert_eq!(is(&format!("{HACKS_AT}/{MANAGER}")), (1000, 100, 0o755));
    assert_eq!(
        is(&format!("{HACKS_AT}/push-display/known-os")),
        (0, 0, 0o644)
    );
    assert_eq!(
        is(&format!("{HACKS_AT}/push-display/start-guard")),
        (0, 0, 0o755)
    );
    assert_eq!(is("data/push-hack/logs"), (1000, 100, 0o755));
    let script = "data/Music/Ableton/User Library/Remote Scripts/PushHack";
    assert_eq!(is(&format!("{script}/sub/a.py")), (1000, 100, 0o644));
    assert_eq!(is(&format!("{script}/sub")), (1000, 100, 0o755));
    // the line in push3 comes last, and one restart
    let did = w.fake().did.clone();
    let at = |what: &str| {
        did.iter()
            .position(|did| did.contains(what))
            .unwrap_or_else(|| panic!("{what}: {did:?}"))
    };
    assert!(at("start push-hack-push-manager") < at("ACTION=patch"));
    assert!(at("ACTION=patch") < at("restart Live"));
    assert!(!w.dir().join("before").exists() && !w.dir().join("files").exists());
}

#[test]
fn over_the_original_the_hacks_and_data_of_the_user_stay() {
    let w = World::new();
    w.original();
    w.fake().hook = Hook::Yes;
    assert_eq!(error(&w.install()), "");
    assert_eq!(
        w.read(&format!("{HACKS_AT}/{MANAGER}")).into_bytes(),
        program(NEW)
    );
    assert_eq!(w.read(&format!("{HACKS_AT}/demo/hack.json")), "{ demo }");
    assert_eq!(w.read("etc/init.d/push-hack-demo"), "demo script");
    assert_eq!(w.read("data/push-hack/data/demo/state"), "mine");
    assert!(!w.at("data/push-hack/update/pending.json").exists());
    let script = "data/Music/Ableton/User Library/Remote Scripts/PushHack";
    assert!(!w.at(&format!("{script}/gone.py")).exists());
    assert!(w.did("restart Live"), "the hook is another one");
    // the same again: nothing to restart Live for
    w.fake().did.clear();
    assert_eq!(error(&w.install()), "");
    assert!(!w.did("restart Live"));
}

#[test]
fn what_cannot_go_in_changes_nothing() {
    type Do = fn(&World);
    let cases: [(&str, Do, &str); 7] = [
        (
            "key of somebody else",
            |w| w.release("spare", |_| {}),
            "not signed by us",
        ),
        (
            "archive changed",
            |w| fs::write(w.dir().join("x.tar.gz"), "no").unwrap(),
            "arrived damaged",
        ),
        (
            "manifest changed",
            |w| {
                let path = w.dir().join("manifest.json");
                let text = fs::read_to_string(&path).unwrap();
                fs::write(path, text.replace("\"layout\":1", "\"layout\":2")).unwrap();
            },
            "not signed by us",
        ),
        ("disk full", |w| w.fake().free = 1 << 20, "not enough space"),
        ("a job runs", |w| w.fake().busy = true, "working on plugins"),
        (
            "another version",
            |w| w.release("release", |f| _ = f.insert(MANAGER.into(), program("9"))),
            "another version",
        ),
        (
            "guard broken",
            |w| {
                w.release("release", |f| {
                    _ = f.insert("push-display/start-guard".into(), b"if".into())
                })
            },
            "broken",
        ),
    ];
    for (name, make, want) in cases {
        let w = World::new();
        w.original();
        make(&w);
        let before = w.all();
        let state = w.install();
        assert!(error(&state).contains(want), "{name}: {state}");
        assert!(w.all() == before, "{name}");
        assert!(w.fake().did.is_empty(), "{name}: {:?}", w.fake().did);
    }
}

#[test]
fn a_program_that_does_not_come_up_brings_all_back() {
    for original in [true, false] {
        let w = World::new();
        if original {
            w.original();
            // it goes in any case: its files are no way back any more
            fs::remove_file(w.at("data/push-hack/update/pending.json")).unwrap();
        }
        let before = w.all();
        w.fake().sick = true;
        let state = w.install();
        assert!(
            error(&state).contains("does not run on this Push"),
            "{state}"
        );
        let now = w.all();
        for path in before.keys().chain(now.keys()) {
            assert!(
                before.get(path) == now.get(path),
                "{original}: {}",
                path.display()
            );
        }
        assert!(!w.did("restart Live"));
        let last = w.fake().did.last().cloned().unwrap();
        match original {
            true => assert_eq!(last, "start push-hack-push-manager"),
            false => assert_eq!(last, "sh S=push-hack-push-display"),
        }
    }
}

#[test]
fn a_cut_at_any_point_and_then_again() {
    let mut points = 0;
    for stop in 0.. {
        let w = World::new();
        w.original();
        fs::remove_file(w.at("data/push-hack/update/pending.json")).unwrap();
        let before = w.all();
        let mut n = 0;
        on_cut(Some(Box::new(move |_| {
            n += 1;
            assert!(n <= stop, "cut");
        })));
        let ended = catch_unwind(AssertUnwindSafe(|| w.install())).is_ok();
        on_cut(None);
        if ended {
            points = stop;
            break;
        }
        assert_eq!(
            state(&w.dir()).unwrap()["error"].as_str().unwrap_or(CUT),
            CUT,
            "{stop}"
        );
        // a release that is damaged now: only the way back
        let kept = w.dir().join("before/list.json").exists();
        let archive = fs::read(w.dir().join("x.tar.gz")).unwrap();
        fs::write(w.dir().join("x.tar.gz"), "no").unwrap();
        assert!(!w.install()["ok"].as_bool().unwrap());
        assert!(!kept || w.all() == before, "{stop}: not as before");
        fs::write(w.dir().join("x.tar.gz"), archive).unwrap();
        let state = w.install();
        assert_eq!(error(&state), "", "{stop}");
    }

    assert!(points > 25, "{points}");
}

#[test]
fn a_new_abletonos_needs_a_yes() {
    let version = |w: &World| w.write("etc/os-release", "VERSION_ID=\"push-v9.9\"\n");
    let w = World::new();
    version(&w);
    let state = w.install();
    assert!(
        state["ok"] == true
            && state["notes"][0]
                .as_str()
                .unwrap()
                .contains("AbletonOS 9.9 is new"),
        "{state}"
    );
    assert!(!w.did("restart Live"));
    let allow = Options {
        allow_os: true,
        ..Options::default()
    };
    let state = w.run("install", allow);
    assert_eq!(state["notes"], json!([]), "{state}");
    assert_eq!(
        w.read(&format!("{HACKS_AT}/push-display/guard/allowed-os")),
        "9.9\n"
    );
    assert!(w.did("restart Live"));
}

#[test]
fn repair_ends_prepare_for_update_and_turns_hacks_on() {
    for (says, notes) in [
        (Ok(String::new()), 0),
        (Err(("exit status 1".into(), "x".into())), 1),
    ] {
        let w = World::new();
        assert_eq!(error(&w.install()), "");
        for id in HACKS {
            fs::remove_file(w.at(&format!("etc/init.d/push-hack-{id}"))).unwrap();
        }
        let guard = format!("{HACKS_AT}/push-display/guard");
        w.write(&format!("{guard}/off"), "update\n");
        w.write(&format!("{guard}/suspended"), "");
        w.fake().hook = Hook::No;
        w.fake().says.push(("-repair", says));
        let state = w.run("repair", Options::default());
        assert!(state["ok"] == true, "{state}");
        assert_eq!(state["notes"].as_array().unwrap().len(), notes, "{state}");
        assert!(!w.at(&format!("{guard}/off")).exists());
        assert_eq!(w.at(&format!("{guard}/suspended")).exists(), notes == 1);
        assert_eq!(w.fake().hook, Hook::Yes);
    }
}

#[test]
fn the_user_presses_cancel() {
    // install: all is in, the screen comes later
    let w = World::new();
    w.fake().restart = Err("Cancel was pressed".into());
    let state = w.install();
    assert!(
        state["ok"] == true
            && state["notes"][0]
                .as_str()
                .unwrap()
                .contains("not restarted"),
        "{state}"
    );
    // uninstall: nothing goes
    let w = World::new();
    assert_eq!(error(&w.install()), "");
    let before = w.all();
    w.fake().restart = Err("Cancel was pressed".into());
    let state = w.run("uninstall", Options::default());
    assert!(error(&state).ends_with("Nothing was removed."), "{state}");
    assert!(w.all() == before);
    assert!(w.fake().did.last().unwrap().contains("ACTION=patch"));
}

/// Push shows its Plugins category only with this file, and an uninstall takes it.
#[test]
fn plugins_show_again_after_a_new_install() {
    let w = World::new();
    let flag = w.at(&format!("{HACKS_AT}/push-display/show-plugins"));
    assert_eq!(error(&w.install()), "");
    assert!(!flag.exists(), "no plugins: an empty category");
    w.write("data/.vst3/Mine.vst3/Contents/x", "mine");
    assert_eq!(error(&w.install()), "");
    assert!(flag.exists());
    w.fake().next = Hook::No;
    assert_eq!(error(&w.run("uninstall", Options::default())), "");
    assert!(!flag.exists());
    w.fake().did.clear();
    assert_eq!(error(&w.install()), "");
    let is = fs::metadata(&flag).unwrap();
    assert_eq!((is.uid(), is.gid(), is.mode() & 0o777), (1000, 100, 0o644));
    assert!(w.did("restart Live"));
}

#[test]
fn uninstall() {
    for purge in [false, true] {
        let w = World::new();
        w.original();
        assert_eq!(error(&w.install()), "");
        w.write("data/push-hack/plugins/replaced/Mine.vst3/x", "mine");
        w.write("data/push-hack-replaced-plugins/x", "older");
        w.write("etc/init.d/push3.push-hack.12", "copy");
        w.write("data/push-hack/plugin-window/wifi-power-save", "wlan0\n");
        w.fake().next = Hook::No;
        w.fake().did.clear();
        w.fake()
            .says
            .push(("LINKED=", Ok("kept A b.vst3\n".into())));
        let state = w.run(
            "uninstall",
            Options {
                purge,
                ..Options::default()
            },
        );
        assert_eq!(error(&state), "");
        assert!(
            state["notes"][0]
                .as_str()
                .unwrap()
                .starts_with("A b.vst3: "),
            "{state}"
        );
        let scripts: Vec<_> = fs::read_dir(w.at("etc/init.d"))
            .unwrap()
            .map(|one| one.unwrap().file_name())
            .collect();
        assert_eq!(scripts, ["push3"]);
        assert!(
            !w.at("data/Music/Ableton/User Library/Remote Scripts/PushHack")
                .exists()
        );
        assert!(
            w.did("stop push-hack-demo") && w.did("sh W=wlan0") && w.did("sh S=push-hack-demo")
        );
        assert_eq!(w.at("data/push-hack/data/demo/state").exists(), !purge);
        assert_eq!(w.at("data/push-hack").exists(), !purge);
        let moved = "data/push-hack-replaced-plugins-2/Mine.vst3/x";
        assert_eq!(w.at(moved).exists(), purge);
        assert_eq!(
            w.fake()
                .did
                .iter()
                .filter(|did| *did == "restart Live")
                .count(),
            1
        );
    }
}

#[test]
fn uninstall_when_push_manager_is_broken_or_plugins_do_not_come_back() {
    let w = World::new();
    assert_eq!(error(&w.install()), "");
    w.fake().can_restart = false;
    w.fake()
        .says
        .push(("LINKED=", Err(("exit status 1".into(), String::new()))));
    let state = w.run(
        "uninstall",
        Options {
            purge: true,
            ..Options::default()
        },
    );
    assert!(error(&state).contains("Not all of your plugins"), "{state}");
    assert!(w.fake().did.iter().any(|did| did.contains("ACTION=stop")));
    assert!(
        w.at(&format!("{HACKS_AT}/{MANAGER}")).exists()
            && w.at("etc/init.d/push-hack-push-manager").exists()
    );
}

#[test]
fn only_one_works_at_a_time() {
    let w = World::new();
    assert!(state(&w.dir()).is_none() && !w.dir().join("lock").exists());
    State::new("install").save(&w.dir());
    let held = lock(&w.dir()).unwrap();
    assert_eq!(lock(&w.dir()).unwrap_err(), RUNS);
    assert_eq!(state(&w.dir()).unwrap()["done"], false);
    drop(held);
    let ended = state(&w.dir()).unwrap();
    assert_eq!((ended["done"] == true, error(&ended)), (true, CUT));
}

#[test]
fn only_from_its_own_folder() {
    for words in [
        &["clean"][..],
        &["install"],
        &["work", "uninstall", "-purge"],
        &["state"],
    ] {
        assert!(asked(words).unwrap_err().contains(FOLDER), "{words:?}");
    }
    assert!(asked(&["install", "-x"]).is_err() && asked(&[]).is_err());
}

#[test]
fn texts_have_no_place_left_to_fill() {
    for id in HACKS {
        let text = service(id);
        assert!(
            !text.contains("{{") && text.contains("# push-hack-layout: 1"),
            "{id}: {text}"
        );
        let config: Value = serde_json::from_str(&config(id)).unwrap();
        assert_eq!(config["_hack_dir"], format!("/data/push-hack/hacks/{id}"));
        assert!(!config.to_string().contains("${"), "{id}");
    }
}

#[test]
fn the_report_names_nothing_of_the_user() {
    let w = World::new();
    w.original();
    let lines = [
        "loaded /data/Music/Sets/My Secret Song.als now",
        "copied /run/media/STICK/loop.wav",
        "Set \"My Secret Song\" was saved",
        "ssid HomeNet joined",
        "serial 1234567",
        "hook /data/push-hack/hacks/push-display/push_hook.so is fine",
    ];
    w.write("data/push-hack/logs/push-manager.log", &lines.join("\n"));
    let mut state = State::new("install");
    (state.done, state.error) = (true, "it broke".into());
    state.save(&w.dir());
    let text = report::text(&Place(w.at("")), &w.dir(), &mut w.fake.clone());
    for bad in ["Secret", "STICK", "HomeNet", "1234567"] {
        assert!(!text.contains(bad), "{bad}: {text}");
    }
    for good in [
        "AbletonOS: 3.23",
        "push_hook.so is fine",
        "it broke",
        "line in push3: no",
    ] {
        assert!(text.contains(good), "{good}: {text}");
    }
}
