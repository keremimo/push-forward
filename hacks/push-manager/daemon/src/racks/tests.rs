//! Runs with plugins that are not there: Live's list and the helper are played.

use super::list::{List, NAME};
use super::params::Picker;
use super::render::Knob;
use super::*;
use crate::helpers::{Class, Info, Listed, Param};
use crate::plugins::bundles::changed;
use crate::tests::go::until;
use crate::tests::part::Part;
use axum::body::Body;
use flate2::read::GzDecoder;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc;

const A: &str = "00000000000000000000000000000001";
const B: &str = "00000000000000000000000000000002";
const C: &str = "00000000000000000000000000000003";
const INSTRUMENTS: &str = "Presets/Instruments/Plugins";
const EFFECTS: &str = "Presets/Audio Effects/Plugins";
const APPC: &str = "Defaults/Plug-In Configurations/VST3s";

#[derive(Default)]
struct Live {
    plugins: Vec<Listed>,
    /// Why the list cannot be read.
    broken: Option<String>,
    infos: HashMap<PathBuf, Info>,
    bad: HashSet<PathBuf>,
    lists: usize,
    infos_asked: usize,
    /// Name of the thread of the last run.
    thread: String,
    /// `list` waits for it.
    wait: Option<mpsc::Receiver<()>>,
    panics: bool,
}

type Shared = Arc<Mutex<Live>>;

fn lock<T>(all: &Mutex<T>) -> MutexGuard<'_, T> {
    all.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Look for Shared {
    fn list(&self) -> Result<Vec<Listed>, String> {
        let wait = {
            let mut live = lock(self);
            live.lists += 1;
            live.thread = thread::current().name().unwrap_or_default().into();
            live.wait.take()
        };
        if let Some(wait) = wait {
            let _ = wait.recv();
        }
        let live = lock(self);
        assert!(!live.panics, "boom");
        live.broken.clone().map_or(Ok(live.plugins.clone()), Err)
    }

    fn info(&self, bundle: &Path) -> Result<Info, String> {
        let mut live = lock(self);
        live.infos_asked += 1;
        let good = !live.bad.contains(bundle);
        good.then(|| live.infos[bundle].clone())
            .ok_or("boom".into())
    }
}

struct Env {
    part: Part,
    live: Shared,
}

fn param(id: u32, title: &str) -> Param {
    Param {
        id,
        title: title.into(),
        flags: 1,
        list: false,
    }
}

fn named(titles: &[&str]) -> Vec<Param> {
    (0..)
        .zip(titles)
        .map(|(n, title)| param(n, title))
        .collect()
}

fn titles(all: &[&Param]) -> Vec<String> {
    all.iter().map(|p| p.title.clone()).collect()
}

fn encoders(uid: &str, params: &[Param]) -> Vec<String> {
    let class = Class {
        uid: uid.into(),
        params: params.to_vec(),
        ..Class::default()
    };
    titles(&Picker::new().encoders(&class))
}

/// How many steps are left before the cut.
fn cut(left: isize) -> May {
    let left = AtomicIsize::new(left);
    Arc::new(move || left.fetch_sub(1, Ordering::Relaxed) > 0)
}

fn never() -> May {
    Arc::new(|| true)
}

impl Env {
    fn new() -> Env {
        Env {
            part: Part::new(),
            live: Shared::default(),
        }
    }

    fn library(&self, path: &str) -> PathBuf {
        self.part.owner.paths.library.join(path)
    }

    fn ours(&self, name: &str) -> PathBuf {
        self.part.owner.paths.racks.join(name)
    }

    /// A bundle with one class. `kind`: instrument, effect or something else.
    fn add(&self, uid: &str, name: &str, vendor: &str, kind: &str, params: Vec<Param>) -> PathBuf {
        let bundle = self.part.owner.paths.vst3.join(format!("{name}{uid}.vst3"));
        fs::create_dir_all(&bundle).unwrap();
        let live = match kind {
            "instrument" => "instr",
            "effect" => "audiofx",
            _ => "",
        };
        let mut all = lock(&self.live);
        all.plugins.push(Listed {
            uid: uid.into(),
            name: name.into(),
            vendor: vendor.into(),
            path: bundle.to_str().unwrap().into(),
            kind: live.into(),
        });
        let class = Class {
            uid: uid.into(),
            name: name.into(),
            kind: kind.into(),
            params,
        };
        let info = Info {
            vendor: vendor.into(),
            classes: vec![class],
        };
        all.infos.insert(bundle.clone(), info);
        bundle
    }

    fn syn(&self) -> PathBuf {
        self.add(A, "Syn", "Acme", "instrument", vec![]);
        self.library(&format!("{INSTRUMENTS}/Acme/Syn.adg"))
    }

    fn folders(&self, text: &str) {
        fs::write(&self.part.owner.paths.folders, text).unwrap();
    }

    fn sync_cut(&self, may: &May) -> Outcome {
        sync(&At::new(&self.part.owner, may).unwrap(), &self.live)
    }

    fn sync(&self) -> Outcome {
        self.sync_cut(&never())
    }

    fn clear_cut(&self, may: &May) -> Outcome {
        clear(&At::new(&self.part.owner, may).unwrap())
    }

    fn clear(&self) -> Outcome {
        self.clear_cut(&never())
    }

    /// A sync without a problem.
    #[track_caller]
    fn good(&self) -> Outcome {
        let out = self.sync();
        assert!(out.error.is_empty() && out.errors.is_empty(), "{out:?}");
        out
    }

    fn list(&self, root: &str) -> List {
        let text = fs::read(self.library(root).join(NAME)).unwrap_or(b"[]".into());
        List::read(&text).unwrap()
    }

    fn racks(&self, router: &Arc<Racks>, method: Method, path: &str, body: &str) -> (u16, Value) {
        let request = Request::builder().method(method).uri(path);
        let request = request.body(Body::from(body.to_string())).unwrap();
        let answer = Part::ask(routes(router.clone()), request);
        let text = serde_json::from_slice(answer.body()).unwrap_or(Value::Null);
        (answer.status().as_u16(), text)
    }

    fn timer(&self) -> Arc<Racks> {
        Racks::with(
            self.part.owner.clone(),
            Box::new(self.live.clone()),
            Run::helper(LIMIT).stop,
        )
    }
}

/// All files and links below a folder, folders with "/".
fn all(top: &Path) -> BTreeSet<String> {
    fn walk(top: &Path, at: &Path, out: &mut BTreeSet<String>) {
        for entry in fs::read_dir(at).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.strip_prefix(top).unwrap().to_str().unwrap();
            if entry.file_type().unwrap().is_dir() {
                out.insert(format!("{name}/"));
                walk(top, &path, out);
            } else {
                out.insert(name.into());
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(top, top, &mut out);
    out
}

fn files(top: &Path) -> Vec<String> {
    let all = all(top).into_iter();
    all.filter(|f| !f.ends_with('/') && !f.ends_with(NAME))
        .collect()
}

fn unzip(path: &Path) -> String {
    let mut xml = String::new();
    let file = fs::File::open(path).unwrap();
    GzDecoder::new(file).read_to_string(&mut xml).unwrap();
    xml
}

/// Written long ago.
fn old(path: &Path) {
    let file = fs::File::options().write(true).open(path).unwrap();
    let time = SystemTime::now() - Duration::from_secs(60);
    file.set_modified(time).unwrap();
}

/// As the user saves: whole, in one step.
fn save(path: &Path, data: &[u8]) {
    let new = path.with_extension("user");
    fs::write(&new, data).unwrap();
    fs::rename(new, path).unwrap();
}

/// What Live writes when the user saves this rack.
fn saved_by_live(path: &Path) -> Vec<u8> {
    let state = "<ProcessorState>\n\t0011AABB\n</ProcessorState>";
    let xml = unzip(path).replacen("<ProcessorState />", state, 1);
    render::pack(&xml).unwrap()
}

fn recorded() -> Value {
    serde_json::from_str(include_str!("testdata/recorded.json")).unwrap()
}

fn text<'a>(from: &'a Value, key: &str) -> &'a str {
    from[key].as_str().unwrap()
}

fn array<'a>(from: &'a Value, key: &str) -> &'a Vec<Value> {
    from[key].as_array().unwrap()
}

fn hex(data: &[u8]) -> String {
    top::hash(data).iter().map(|b| format!("{b:02x}")).collect()
}

// the same as Go

#[test]
fn racks_have_the_same_bytes_as_from_go() {
    let all = recorded();
    assert_eq!(array(&all, "Racks").len(), 10);
    for one in array(&all, "Racks") {
        let knobs = one["Knobs"].as_array().into_iter().flatten().map(|k| Knob {
            id: k["ID"].as_u64().unwrap() as u32,
            list: k["List"].as_bool().unwrap(),
        });
        let effect = one["Effect"].as_bool().unwrap();
        let knobs: Vec<_> = knobs.collect();
        let xml = render::rack(text(one, "UID"), text(one, "Name"), effect, &knobs).unwrap();
        assert_eq!(xml.len() as u64, one["Size"].as_u64().unwrap(), "{one}");
        assert_eq!(hex(xml.as_bytes()), one["SHA256"], "{one}");
    }
    for bad in ["", "0", &"g".repeat(32), &"+".repeat(32), &"é".repeat(16)] {
        assert!(render::rack(bad, "N", false, &[]).is_err());
    }
}

#[test]
fn parameter_files_have_the_same_bytes_as_from_go() {
    let all = recorded();
    assert_eq!(array(&all, "Configs").len(), 5);
    for one in array(&all, "Configs") {
        let params = array(one, "Params").iter().map(|p| Param {
            id: p["id"].as_u64().unwrap() as u32,
            title: text(p, "title").into(),
            ..Param::default()
        });
        let params: Vec<_> = params.collect();
        let params: Vec<_> = params.iter().collect();
        let effect = one["Effect"].as_bool().unwrap();
        let got = configs::render(text(one, "UID"), effect, text(one, "Name"), &params);
        assert_eq!(got.unwrap(), text(one, "Text"));
    }
    assert!(configs::render("12", true, "N", &[]).is_err());
}

#[test]
fn encoders_are_the_same_as_from_go() {
    let all = recorded();
    assert_eq!(array(&all, "Encoders").len(), 14);
    // two were recorded with an order by hand for one plugin. that is gone: one way for all
    let general = |one: &&Value| text(one, "UID").is_empty();
    assert_eq!(array(&all, "Encoders").iter().filter(general).count(), 12);
    for one in array(&all, "Encoders").iter().filter(general) {
        let params = (0..).zip(array(one, "Params")).map(|(id, p)| {
            let (flags, title) = p.as_str().unwrap().split_once('\t').unwrap();
            Param {
                flags: flags.parse().unwrap(),
                ..param(id, title)
            }
        });
        let params: Vec<_> = params.collect();
        let got = json!(encoders(text(one, "UID"), &params));
        assert_eq!(got, one["Want"]);
    }
}

#[test]
fn names_and_our_own_files_are_the_same_as_from_go() {
    let all = recorded();
    for one in array(&all, "Names") {
        let name = text(one, "In");
        assert_eq!(sync::safe(name), one["Safe"], "{name:?}");
        assert_eq!(sync::ascii(name), one["ASCII"], "{name:?}");
        assert_eq!(configs::live_vendor(name), one["Vendor"], "{name:?}");
        let path = configs::path(name, &format!("P {name}")).unwrap_or_default();
        assert_eq!(path, one["Path"], "{name:?}");
    }
    let list = &all["List"];
    let paths = |key| {
        array(list, key)
            .iter()
            .map(|p| p.as_str().unwrap().to_string())
    };
    let ours = List {
        files: paths("Files").collect(),
        folders: paths("Folders").collect(),
    };
    assert_eq!(ours.text(), text(list, "Text"));
    assert_eq!(List::read(ours.text().as_bytes()).unwrap(), ours);
    let state = text(&all, "State");
    assert_eq!(configs::again(state.as_bytes()).unwrap(), state);
    assert!(sync::cache_again(text(&all, "Cache")));
}

// which encoders

#[test]
fn what_cannot_be_an_encoder_is_left_out() {
    let mut all: Vec<_> = (0..20).map(|n| param(100 + n, &format!("K{n}"))).collect();
    all[0].flags |= 16;
    all[1].flags |= 1 << 16;
    all[2].flags |= 1 << 15;
    all[3].flags = 0;
    let got = encoders("", &all);
    assert_eq!(got.len(), 17);
    assert_eq!(got[..2], ["K2", "K4"]); // changes the program: first
    all.truncate(1);
    all[0].flags = 3;
    assert!(encoders("", &all).is_empty());
}

#[test]
fn a_short_list_keeps_its_order() {
    let all = [
        "Mix",
        "Delay_Ms",
        "Feedback",
        "M1: -",
        "FX A1 -",
        "Reserved1",
        "Unused",
        "MIDI CC 1",
        "Cutoff",
    ];
    let got = encoders("", &named(&all));
    assert_eq!(got, ["Mix", "Delay_Ms", "Feedback", "Cutoff"]);
    assert_eq!(encoders("", &named(&["Slot -", "Slot -"])).len(), 2);
    let many: Vec<_> = (0..60).map(|n| format!("Knob {n}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    assert_eq!(encoders("", &named(&many)), many[..32]);
    let got = encoders("", &named(&["Mix", "Preset", "Size"]));
    assert_eq!(got, ["Preset", "Mix", "Size"]);
    let got = encoders("", &named(&["Mix", "Patch Volume"]));
    assert_eq!(got, ["Mix", "Patch Volume"]);
}

/// The knob that our link adds is first, before a plugin's own program parameter. In a big plugin too.
#[test]
fn our_preset_knob_is_first() {
    let mut own = param(2, "Program");
    own.flags |= 1 << 15;
    let mut ours = param(0x5046_5052, "Preset");
    ours.flags |= 1 << 15;
    let got = encoders("", &[param(1, "Mix"), own, ours.clone()]);
    assert_eq!(got, ["Preset", "Mix"]);
    let mut many: Vec<Param> = (0..40)
        .map(|n| param(n, &format!("Osc 1 Thing {n}")))
        .collect();
    many.push(ours);
    assert_eq!(encoders("any plugin", &many)[0], "Preset");
}

// one run

#[test]
fn racks_go_where_their_kind_and_folder_say() {
    let env = Env::new();
    env.add(A, "Syn", "Acme", "instrument", vec![param(7, "Mix")]);
    env.add(B, "Verb", "Acme", "effect", vec![param(8, "Mix")]);
    env.add(C, "Größe", "", "effect", vec![]);
    env.folders(
        r#"{"folders":[{"name":"Reverb","folders":[{"name":"Hall","plugins":["Verb"]}]}]}"#,
    );
    let out = env.good();
    assert_eq!((out.written, out.removed), (5, 0));
    let syn = env.library(&format!("{INSTRUMENTS}/Acme/Syn.adg"));
    assert!(unzip(&syn).contains("<ParameterId Value=\"7\" />"));
    assert_eq!(
        fs::metadata(&syn).unwrap().permissions().mode() & 0o777,
        0o644
    );
    let effects = files(&env.library(EFFECTS));
    assert_eq!(effects, ["Other/Gr__e.adg", "Reverb/Hall/Verb.adg"]);
    let verb = unzip(&env.library(&format!("{EFFECTS}/Reverb/Hall/Verb.adg")));
    assert!(verb.contains("AudioEffectGroupDevice"));

    // moved
    env.folders(r#"{"folders":[{"name":"Top","plugins":["Verb"]}]}"#);
    let out = env.good();
    assert_eq!((out.written, out.removed), (1, 1));
    let effects = all(&env.library(EFFECTS));
    let effects: Vec<_> = effects.iter().map(String::as_str).collect();
    assert_eq!(
        effects,
        [NAME, "Other/", "Other/Gr__e.adg", "Top/", "Top/Verb.adg"]
    );
}

#[test]
fn a_second_run_does_nothing() {
    let env = Env::new();
    let syn = env.syn();
    env.add(B, "Verb", "Acme", "effect", vec![param(8, "Mix")]);
    env.good();
    let watched = [
        syn,
        env.library(&format!("{INSTRUMENTS}/{NAME}")),
        env.library(&format!("{APPC}/Acme/Verb/Default.appc")),
        env.ours("cache.json"),
        env.ours("configs.json"),
    ];
    let inodes = || watched.clone().map(|p| fs::metadata(p).unwrap().ino());
    let before = inodes();
    lock(&env.live).infos_asked = 0;
    assert_eq!(env.good(), Outcome::default());
    assert_eq!(inodes(), before);
    assert_eq!(lock(&env.live).infos_asked, 0);
}

#[test]
fn a_hacks_own_device_gets_none() {
    let env = Env::new();
    let bundle = env.add(A, "Mine", "Acme", "instrument", vec![]);
    let program = bundle.join("Contents/x86_64-linux/Mine.so");
    lock(&env.live).plugins[0].path = program.to_str().unwrap().into();
    fs::create_dir_all(bundle.join("Contents/Resources")).unwrap();
    fs::write(bundle.join("Contents/Resources/livedevice.json"), "{}").unwrap();
    assert_eq!(env.good().written, 0);
    fs::remove_dir_all(bundle.join("Contents")).unwrap();
    assert_eq!(env.good().written, 1); // the helper gets the bundle, not the program
}

#[test]
fn a_bad_plugin_does_not_stop_the_others() {
    let env = Env::new();
    env.add(A, "Good", "Acme", "instrument", vec![]);
    let bad = env.add(B, "Bad", "Acme", "instrument", vec![]);
    lock(&env.live).bad.insert(bad);
    let out = env.good();
    assert_eq!((out.written, out.failed), (2, vec!["Bad".to_string()]));
    let racks = files(&env.library(INSTRUMENTS));
    assert_eq!(racks, ["Acme/Good.adg", "Other/Bad.adg"]);
    lock(&env.live).infos_asked = 0;
    env.good();
    assert_eq!(lock(&env.live).infos_asked, 1); // only the bad one again
}

#[test]
fn the_kind_comes_from_live_then_from_the_plugin() {
    let env = Env::new();
    let verb = env.add(A, "Verb", "Acme", "other", vec![]);
    env.add(B, "Odd", "Acme", "other", vec![]);
    env.add(C, "Syn", "Acme", "instrument", vec![]);
    {
        let mut live = lock(&env.live);
        live.plugins[0].kind = "audiofx".into();
        live.plugins[1].kind = "midifx".into();
        live.plugins[2].kind = String::new();
        live.bad.insert(verb);
    }
    let out = env.sync();
    assert_eq!(out.written, 2);
    assert_eq!(out.errors, ["Odd: unknown kind, no rack"]);
    assert_eq!(files(&env.library(EFFECTS)), ["Other/Verb.adg"]);
    assert_eq!(files(&env.library(INSTRUMENTS)), ["Acme/Syn.adg"]);
}

#[test]
fn one_bundle_can_have_many_plugins() {
    let env = Env::new();
    let bundle = env.add(A, "One", "Acme", "instrument", vec![]);
    {
        let mut live = lock(&env.live);
        let two = Listed {
            uid: B.into(),
            name: "Two DB".into(),
            kind: String::new(),
            ..live.plugins[0].clone()
        };
        live.plugins.push(two);
        let info = live.infos.get_mut(&bundle).unwrap();
        for (uid, name, kind) in [(B, "Two", "effect"), (C, "Three", "instrument")] {
            info.classes.push(Class {
                uid: uid.into(),
                name: name.into(),
                kind: kind.into(),
                params: vec![],
            });
        }
    }
    env.folders(r#"{"folders":[{"name":"F","plugins":["Two DB"]}]}"#);
    assert_eq!(env.good().written, 2);
    assert_eq!(lock(&env.live).infos_asked, 1);
    assert_eq!(files(&env.library(INSTRUMENTS)), ["Acme/One.adg"]);
    assert_eq!(files(&env.library(EFFECTS)), ["F/Two.adg"]); // folder by Live's name
}

#[test]
fn equal_names_get_a_number() {
    let env = Env::new();
    env.add(A, "A/B", "Acme", "instrument", vec![]);
    env.add(B, "a_b", "Acme", "instrument", vec![]);
    env.good();
    let racks = files(&env.library(INSTRUMENTS));
    assert_eq!(racks, ["Acme/A_B.adg", "Acme/a_b (2).adg"]);
    assert_eq!(env.good().written, 0);
}

/// Another program under the old time, as a copy that keeps it: the helper is asked again.
#[test]
fn a_new_program_with_the_old_time_is_seen() {
    let env = Env::new();
    let bundle = env.add(A, "Syn", "Acme", "instrument", vec![]);
    let folder = bundle.join("Contents/x86_64-linux");
    fs::create_dir_all(&folder).unwrap();
    let (program, time) = (folder.join("a.so"), SystemTime::UNIX_EPOCH);
    fs::write(&program, "one").unwrap();
    let set = |path: &Path| fs::File::open(path).unwrap().set_modified(time).unwrap();
    set(&program);
    set(&bundle);
    let first = changed(&bundle);
    std::thread::sleep(Duration::from_millis(20));
    fs::write(&program, "two").unwrap();
    set(&program);
    set(&bundle);
    assert!(changed(&bundle) > first);
}

#[test]
fn no_list_changes_nothing() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    lock(&env.live).broken = Some("locked".into());
    let out = env.sync();
    assert_eq!((out.error.as_str(), out.again), ("locked", true));
    assert!(syn.exists());
}

// F43
#[test]
fn an_empty_list_changes_nothing_while_plugins_are_there() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    let bundle = PathBuf::from(&lock(&env.live).plugins[0].path);
    lock(&env.live).plugins.clear();
    assert_eq!(env.sync(), Outcome::default()); // no trouble to show
    assert!(syn.exists());
    fs::remove_dir_all(bundle).unwrap();
    assert_eq!(env.good().removed, 1);
    assert!(!syn.exists());
}

#[test]
fn bad_folders_change_nothing() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    env.folders("{broken");
    assert!(env.sync().error.starts_with("plugin-folders.json: "));
    assert!(syn.exists());
}

/// The real helper on a database like Live's. The plugin itself cannot be loaded: a rack without
/// encoders.
#[test]
fn with_the_real_helper() {
    let env = Env::new();
    let paths = &env.part.owner.paths;
    let bundle = paths.vst3.join("Verb.vst3");
    fs::create_dir(&bundle).unwrap();
    let make = r#"
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
con.execute("create table plugins (dev_identifier, name, vendor, enabled, module_id)")
con.execute("create table plugin_modules (module_id, path)")
con.execute("insert into plugin_modules values (1, ?)", (sys.argv[2],))
id = "device:vst3:audiofx:56535473-4d61-7376-616c-68616c6c617%d?n=x"
con.execute("insert into plugins values (?, 'Verb', 'Acme', 1, 1)", (id % 1,))
con.execute("insert into plugins values (?, 'Off', 'Acme', 0, 1)", (id % 2,))
con.commit()"#;
    let made = std::process::Command::new("python3")
        .args(["-c", make])
        .args([&paths.database, &bundle])
        .status();
    assert!(made.unwrap().success());
    let mut run = Run::helper(Duration::from_secs(60));
    run.user = Some(crate::run::User {
        name: "ableton".into(),
        uid: 1000,
        gid: 100,
        home: "/tmp".into(),
    });
    let look = Helpers {
        paths: paths.clone(),
        run,
    };
    let may = never();
    let at = At::new(&env.part.owner, &may).unwrap();
    let out = sync(&at, &look);
    assert_eq!(out.failed, ["Verb"], "{out:?}");
    assert_eq!((out.written, out.errors.len()), (1, 0), "{out:?}");
    assert_eq!(
        files(&env.library("Presets")),
        ["Audio Effects/Plugins/Other/Verb.adg"]
    );
    fs::write(&paths.database, "no database").unwrap();
    let out = sync(&at, &look);
    assert!(out.again && out.error.contains("db: "), "{out:?}");
}

// whose rack is it

#[test]
fn a_rack_of_the_user_stays() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    let user = syn.with_file_name("My Patch.adg");
    fs::write(&user, "mine").unwrap();
    fs::remove_dir_all(PathBuf::from(&lock(&env.live).plugins[0].path)).unwrap();
    lock(&env.live).plugins.clear();
    env.good();
    assert!(user.exists() && !syn.exists());
    env.clear();
    assert_eq!(files(&env.library(INSTRUMENTS)), ["Acme/My Patch.adg"]);
}

#[test]
fn saved_over_ours_is_the_users() {
    type Make = fn(&Path) -> Vec<u8>;
    let kinds: [(&str, Make); 6] = [
        ("saved by Live", saved_by_live),
        ("saved by Live, the plugin gave no state", |path| {
            let xml = unzip(path).replacen("Ableton Live 12.4.6", "Ableton Live 12.4.25b1", 1);
            render::pack(&xml).unwrap()
        }),
        ("with one more plugin", |path| {
            let more = "<ProcessorState>00</ProcessorState>\n</Ableton>";
            render::pack(&unzip(path).replace("</Ableton>", more)).unwrap()
        }),
        ("not a rack", |_| b"mine".into()),
        ("cut", |path| saved_by_live(path)[..100].into()),
        ("very big", |_| vec![b'x'; 2 << 20]),
    ];
    for (what, make) in kinds {
        let env = Env::new();
        let syn = env.syn();
        env.add(B, "Verb", "Acme", "effect", vec![]);
        env.good();
        let second = syn.with_file_name("Syn (2).adg");
        let saved = make(&syn);
        fs::write(&syn, &saved).unwrap();
        fs::set_permissions(&syn, fs::Permissions::from_mode(0o600)).unwrap();
        let same = |when: &str| {
            assert!(fs::read(&syn).unwrap() == saved, "{what}: {when}");
            assert_eq!(fs::metadata(&syn).unwrap().mode() & 0o777, 0o600);
        };
        let out = env.good();
        same("sync");
        assert_eq!((out.written, out.removed, second.exists()), (1, 0, true));
        let list = env.list(INSTRUMENTS).files;
        assert_eq!(list, BTreeSet::from(["Acme/Syn (2).adg".to_string()]));
        assert_eq!(env.good(), Outcome::default());

        let plugin = lock(&env.live).plugins.remove(0);
        env.good();
        same("plugin gone");
        assert!(!second.exists());
        lock(&env.live).plugins.insert(0, plugin);
        env.good();
        env.clear();
        same("switched off");
        assert_eq!(files(&env.library("Presets")).len(), 1);
        env.good();
        same("switched on");
        assert!(second.exists());
    }
}

#[test]
fn saved_over_ours_right_before_it_goes() {
    for off in [true, false] {
        let env = Env::new();
        let syn = env.syn();
        env.add(B, "Other", "Acme", "instrument", vec![]);
        env.good();
        let saved = saved_by_live(&syn);
        fs::write(&syn, &saved).unwrap();
        if off {
            env.clear();
        } else {
            lock(&env.live).plugins.remove(0);
            env.good();
        }
        assert!(fs::read(&syn).unwrap() == saved);
        assert!(!env.list(INSTRUMENTS).files.contains("Acme/Syn.adg"));
    }
}

/// The user saves while a run goes, at each of its steps. Each time the user's rack stays.
#[test]
fn saved_while_a_run_goes() {
    for change in [true, false] {
        for n in 1.. {
            let env = Env::new();
            let bundle = env.add(A, "Syn", "Acme", "instrument", vec![param(1, "Old")]);
            let syn = env.library(&format!("{INSTRUMENTS}/Acme/Syn.adg"));
            env.good();
            let saved = saved_by_live(&syn);
            if change {
                fs::remove_file(env.ours("cache.json")).unwrap();
                let mut live = lock(&env.live);
                live.infos.get_mut(&bundle).unwrap().classes[0].params[0].id = 2;
            }
            let count = AtomicIsize::new(0);
            let done = Arc::new(AtomicBool::new(false));
            let (path, data, did) = (syn.clone(), saved.clone(), done.clone());
            let may: May = Arc::new(move || {
                if count.fetch_add(1, Ordering::Relaxed) + 1 == n {
                    let new = path.with_file_name("user");
                    if path.exists() {
                        fs::write(&new, &data).unwrap();
                        fs::rename(&new, &path).unwrap();
                        did.store(true, Ordering::Relaxed);
                    }
                }
                true
            });
            if change {
                env.sync_cut(&may);
            } else {
                env.clear_cut(&may);
            }
            if !done.load(Ordering::Relaxed) {
                assert!(n > if change { 8 } else { 1 }, "{n}");
                break;
            }
            assert!(fs::read(&syn).unwrap_or_default() == saved, "{change} {n}");
        }
    }
}

fn top_of(env: &Env) -> Top {
    let app = &env.part.app;
    Top::at(app, &never(), &env.library(""), None).unwrap()
}

/// `ours` is the look at the file, so the user saves right after the first look, and once more after
/// the second.
#[test]
fn saved_right_after_the_look() {
    for replace in [true, false] {
        for saves in 1..=2 {
            let env = Env::new();
            let (top, file) = (top_of(&env), env.library("a"));
            fs::write(&file, "ours").unwrap();
            let looks = AtomicIsize::new(0);
            let look = |now: &[u8], _: Duration| {
                let n = looks.fetch_add(1, Ordering::Relaxed) + 1;
                if n <= saves {
                    save(&file, format!("user {n}").as_bytes());
                }
                now == b"ours"
            };
            if replace {
                assert!(top.hide("a", b"new").unwrap().place(look).is_err());
            } else {
                assert_eq!(top.remove("a", look), Ok(false));
            }
            let now = fs::read_to_string(&file).unwrap();
            assert_eq!(now, format!("user {saves}"), "replace: {replace}");
            let tmp = env.part.owner.paths.library.with_file_name("files-tmp");
            assert_eq!(files(&tmp), [""; 0]);
        }
    }
}

/// The same with somebody who really saves at any moment.
#[test]
fn a_second_writer_loses_nothing() {
    let env = Env::new();
    let (top, file) = (top_of(&env), env.library("a"));
    let ours = render::pack(&"ours ".repeat(20_000)).unwrap();
    let look = |now: &[u8], _: Duration| {
        let mut text = String::new();
        let _ = GzDecoder::new(now).read_to_string(&mut text);
        text.starts_with("ours")
    };
    for n in 0..400 {
        fs::write(&file, &ours).unwrap();
        thread::scope(|all| {
            all.spawn(|| {
                thread::sleep(Duration::from_micros(n % 100 * 5));
                save(&file, b"user");
            });
            if n % 200 < 100 {
                let _ = top.hide("a", &ours).unwrap().place(look);
            } else {
                let _ = top.remove("a", look);
            }
        });
        assert!(fs::read(&file).unwrap() == b"user", "{n}");
    }
}

/// Who truncates first and then writes.
#[test]
fn a_rack_that_is_empty_just_now_is_left_alone() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    let listed = || env.list(INSTRUMENTS).files.contains("Acme/Syn.adg");
    fs::write(&syn, "").unwrap();
    for out in [env.sync(), env.clear(), env.sync()] {
        assert!(out.again);
        assert_eq!((out.written, out.removed, out.errors.len()), (0, 0, 1));
        assert!(fs::read(&syn).unwrap().is_empty() && listed());
        assert!(!syn.with_file_name("Syn (2).adg").exists());
    }
    fs::write(env.library(INSTRUMENTS).join(NAME), "broken").unwrap();
    assert_eq!(env.sync().written, 0);
    assert!(fs::read(&syn).unwrap().is_empty() && listed());
    old(&syn);
    assert_eq!(env.good().written, 1);
    assert!(syn.metadata().unwrap().len() > 0);
}

#[test]
fn a_bare_or_empty_rack_stays_ours() {
    for data in [
        render::pack("<Ableton><ProcessorState /></Ableton>").unwrap(),
        Vec::new(),
    ] {
        let env = Env::new();
        let syn = env.syn();
        env.good();
        let ours = fs::read(&syn).unwrap();
        fs::write(&syn, &data).unwrap();
        old(&syn);
        assert_eq!(env.good().written, 1);
        assert!(fs::read(&syn).unwrap() == ours);
        assert!(!syn.with_file_name("Syn (2).adg").exists());
        fs::write(&syn, &data).unwrap();
        old(&syn);
        assert_eq!(env.clear().removed, 1);
        assert!(!syn.exists());
    }
}

// F48: only what is in it counts
#[test]
fn another_way_to_pack_is_no_change() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    let mut fast = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut fast, unzip(&syn).as_bytes()).unwrap();
    let fast = fast.finish().unwrap();
    assert!(fast != fs::read(&syn).unwrap());
    fs::write(&syn, &fast).unwrap();
    assert_eq!(env.good().written, 0);
    assert!(fs::read(&syn).unwrap() == fast);
}

#[test]
fn a_link_a_pipe_or_a_folder_is_not_ours() {
    let link = |to: &Path, at: &Path| symlink(to, at).unwrap();
    let pipe = |_: &Path, at: &Path| {
        let mode = rustix::fs::Mode::from_raw_mode(0o644);
        rustix::fs::mknodat(rustix::fs::CWD, at, rustix::fs::FileType::Fifo, mode, 0).unwrap();
    };
    let folder = |_: &Path, at: &Path| fs::create_dir(at).unwrap();
    for put in [&link as &dyn Fn(&Path, &Path), &pipe, &folder] {
        let env = Env::new();
        let syn = env.syn();
        env.good();
        let to = env.library("mine.adg");
        fs::rename(&syn, &to).unwrap();
        put(&to, &syn);
        let kind = fs::symlink_metadata(&syn).unwrap().file_type();
        env.good();
        assert!(syn.with_file_name("Syn (2).adg").exists());
        env.clear();
        assert_eq!(fs::symlink_metadata(&syn).unwrap().file_type(), kind);
        assert!(to.exists());
    }
}

#[test]
fn no_link_on_the_way_is_followed() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    let outside = env.library("outside");
    fs::rename(syn.parent().unwrap(), &outside).unwrap();
    symlink(&outside, syn.parent().unwrap()).unwrap();
    let before = fs::read(outside.join("Syn.adg")).unwrap();
    // nobody knows whose it is, so it stays listed, and no second one is made
    let out = env.sync();
    assert_eq!((out.errors.len(), out.written), (2, 0), "{out:?}"); // the rack, its folder
    assert!(env.list(INSTRUMENTS).files.contains("Acme/Syn.adg"));
    lock(&env.live).plugins[0].uid = B.into(); // another plugin
    env.sync();
    env.clear();
    assert!(fs::read(outside.join("Syn.adg")).unwrap() == before);

    // the whole folder is a link
    let env = Env::new();
    let real = env.library("real");
    fs::create_dir_all(&real).unwrap();
    fs::create_dir_all(env.library("Presets/Instruments")).unwrap();
    symlink(&real, env.library(INSTRUMENTS)).unwrap();
    env.syn();
    assert_eq!(env.sync().errors.len(), 1);
    env.clear();
    assert!(all(&real).is_empty());
    assert!(
        fs::symlink_metadata(env.library(INSTRUMENTS))
            .unwrap()
            .is_symlink()
    );
}

// the list

#[test]
fn the_list_cannot_lead_out() {
    let env = Env::new();
    let victim = env.library("victim.adg");
    fs::write(&victim, "").unwrap();
    old(&victim); // empty would be ours
    fs::create_dir_all(env.library(INSTRUMENTS)).unwrap();
    let list = r#"["../../../victim.adg","/etc/passwd","a/../../../../victim.adg","..\\x"]"#;
    fs::write(env.library(INSTRUMENTS).join(NAME), list).unwrap();
    assert_eq!(List::read(list.as_bytes()).unwrap(), List::default());
    env.clear();
    assert!(victim.exists());
}

// F42
#[test]
fn a_broken_list_is_made_again() {
    for bad in ["not json", "", "{}", "[1]", "[\"Acme/Sy"] {
        let env = Env::new();
        let syn = env.syn();
        env.add(B, "Pad", "Acme", "instrument", vec![]);
        env.good();
        let pad = syn.with_file_name("Pad.adg");
        let saved = saved_by_live(&pad);
        fs::write(&pad, &saved).unwrap();
        let list = env.library(INSTRUMENTS).join(NAME);
        fs::write(&list, bad).unwrap();
        // off: nothing can be known, so all stays
        assert_eq!(env.clear().errors.len(), 1, "{bad}");
        assert!(syn.exists());
        assert_eq!(fs::read_to_string(&list).unwrap(), bad);

        env.good();
        assert!(fs::read(&pad).unwrap() == saved);
        let racks = ["Acme/Pad (2).adg", "Acme/Pad.adg", "Acme/Syn.adg"];
        assert_eq!(files(&env.library(INSTRUMENTS)), racks, "{bad}");
        let list = env.list(INSTRUMENTS).files;
        assert_eq!(list.len(), 2);
        assert!(!list.contains("Acme/Pad.adg"));
    }
}

/// F41: without a list that names them no rack is written.
#[test]
fn no_list_no_racks() {
    let env = Env::new();
    env.syn();
    let list = env.library(INSTRUMENTS).join(NAME);
    fs::create_dir_all(&list).unwrap(); // cannot be read or replaced
    let out = env.sync();
    assert_eq!((out.written, out.errors.len()), (0, 1), "{out:?}");
    assert!(files(&env.library(INSTRUMENTS)).is_empty());
}

#[test]
fn off_removes_all_that_is_ours() {
    let env = Env::new();
    env.syn();
    env.add(B, "Verb", "Acme", "effect", vec![param(1, "Mix")]);
    env.good();
    let out = env.clear();
    assert_eq!((out.removed, out.errors.len()), (3, 0));
    assert!(!env.library(INSTRUMENTS).exists() && !env.library(EFFECTS).exists());
    assert!(!env.library("Defaults/Plug-In Configurations").exists());
    assert!(!env.ours("configs.json").exists());

    env.good();
    fs::write(env.library(INSTRUMENTS).join("mine.adg"), "x").unwrap();
    env.clear();
    assert_eq!(
        files(&env.library("Presets")),
        ["Instruments/Plugins/mine.adg"]
    );
}

// a cut

/// Each rack and parameter file of ours on the disk is on a list.
#[track_caller]
fn all_known(env: &Env, when: &str) {
    for root in [INSTRUMENTS, EFFECTS] {
        let list = env.list(root).files;
        for file in files(&env.library(root)) {
            assert!(list.contains(&file), "{when}: {file} is on no list");
        }
    }
    let state = fs::read(env.ours("configs.json")).unwrap_or(b"{}".into());
    let state: Value = serde_json::from_slice(&state).unwrap();
    for file in files(&env.library("Defaults")) {
        let hash = hex(&fs::read(env.library("Defaults").join(&file)).unwrap());
        let known = ["files", "next"]
            .iter()
            .any(|key| state[key][&file] == hash);
        assert!(known, "{when}: {file}");
    }
}

fn whole(env: &Env) -> BTreeMap<String, Vec<u8>> {
    let top = env.library("");
    let read = |f: String| {
        let data = fs::read(top.join(&f)).unwrap_or_default();
        (f, data)
    };
    all(&top).into_iter().map(read).collect()
}

/// Before the cut: four plugins. Then one moves, one is new, one is gone, one has other parameters.
fn before_the_cut() -> Env {
    let env = Env::new();
    env.add(A, "Moves", "Acme", "effect", vec![param(1, "Mix")]);
    let gone = env.add(B, "Gone", "Zed", "instrument", vec![param(1, "Mix")]);
    let changed = env.add(C, "Changed", "Acme", "instrument", vec![param(1, "Mix")]);
    env.good();
    fs::remove_dir_all(gone).unwrap();
    lock(&env.live).plugins.remove(1);
    let uid = "00000000000000000000000000000004";
    env.add(uid, "New", "Fresh", "instrument", vec![param(1, "Mix")]);
    lock(&env.live).infos.get_mut(&changed).unwrap().classes[0].params[0] = param(2, "Size");
    fs::remove_file(env.ours("cache.json")).unwrap();
    env.folders(r#"{"folders":[{"name":"Deep","folders":[{"name":"er","plugins":["Moves"]}]}]}"#);
    env
}

/// Tries all cuts until one is after the end, eight side by side: they only wait for the disk.
/// `one` says if steps were left.
fn each_cut(least: isize, one: impl Fn(isize) -> bool + Sync) {
    for first in (0..).step_by(8) {
        let left = thread::scope(|all| {
            let one = &one;
            let runs: Vec<_> = (first..first + 8)
                .map(|n| all.spawn(move || one(n)))
                .collect();
            let left = runs.into_iter().map(|run| run.join().unwrap());
            left.filter(|left| *left).count()
        });
        if left < 8 {
            assert!(first + left as isize > least, "{first} + {left}");
            return;
        }
    }
}

#[test]
fn a_cut_at_each_step_loses_nothing() {
    let env = before_the_cut();
    env.good();
    let want = whole(&env);
    assert_eq!(files(&env.library("Presets")).len(), 3);
    each_cut(20, |n| {
        let env = before_the_cut();
        let may = cut(n);
        env.sync_cut(&may);
        let left = !may();
        let when = format!("cut at {n}");
        all_known(&env, &when);
        env.good();
        assert!(whole(&env) == want, "{when}: {:?}", whole(&env).keys());
        // off right after the cut
        let env = before_the_cut();
        env.sync_cut(&cut(n));
        env.clear();
        assert_eq!(files(&env.library("")), [""; 0], "{when}, then off");
        left
    });
}

#[test]
fn off_with_a_cut_at_each_step_loses_nothing() {
    let env = before_the_cut();
    env.good();
    let racks = files(&env.library("Presets"));
    each_cut(8, |n| {
        let env = before_the_cut();
        let may = cut(n);
        env.clear_cut(&may);
        let left = !may();
        let when = format!("cut at {n}");
        all_known(&env, &when);
        env.good();
        assert!(files(&env.library("Presets")) == racks, "{when}");
        env.clear_cut(&cut(n));
        env.clear();
        assert_eq!(files(&env.library("")), [""; 0], "{when}, then off");
        left
    });
}

// parameter files

fn appc(env: &Env, vendor: &str, name: &str) -> PathBuf {
    env.library(&format!("{APPC}/{vendor}/{name}/Default.appc"))
}

#[test]
fn a_parameter_file_for_each_plugin() {
    let env = Env::new();
    let mut bypass = param(1, "Bypass");
    bypass.flags |= 1 << 16;
    let params = vec![bypass, param(7, "Mix"), param(u32::MAX, "Size")];
    let uid = "565354734D617376616C68616C6C6173";
    let bundle = env.add(uid, "My Verb", "Acme, LLC", "effect", params);
    assert_eq!(env.good().written, 2);
    let path = appc(&env, "Acme", "My Verb");
    let got: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let id = "device:vst3:audiofx:56535473-4d61-7376-616c-68616c6c6173?n=My%20Verb";
    assert_eq!(got["device-id"], id);
    let want = json!([
        { "name": "Mix", "id": 7, "x-slot": 0, "y-slot": 0 },
        { "name": "Size", "id": u32::MAX, "x-slot": 0, "y-slot": 1 },
    ]);
    assert_eq!(got["groups"][0]["parameters"], want);

    // the plugin is new
    fs::remove_file(env.ours("cache.json")).unwrap();
    lock(&env.live).infos.get_mut(&bundle).unwrap().classes[0].params[1].title = "Blend".into();
    env.good();
    assert!(fs::read_to_string(&path).unwrap().contains("Blend"));
    // it cannot be read now
    fs::remove_file(env.ours("cache.json")).unwrap();
    lock(&env.live).bad.insert(bundle.clone());
    env.good();
    assert!(path.exists());
    // gone
    fs::remove_dir_all(bundle).unwrap();
    lock(&env.live).plugins.clear();
    env.good();
    assert!(!path.exists() && !path.parent().unwrap().exists());
}

#[test]
fn a_parameter_file_of_the_user_wins() {
    let env = Env::new();
    for (uid, name) in [(A, "Before"), (B, "After")] {
        env.add(uid, name, "Acme", "effect", vec![param(7, "Mix")]);
    }
    let (before, after) = (appc(&env, "Acme", "Before"), appc(&env, "Acme", "After"));
    fs::create_dir_all(before.parent().unwrap()).unwrap();
    fs::write(&before, "mine").unwrap();
    env.good();
    fs::write(&after, "mine").unwrap();
    env.good();
    env.clear();
    for path in [before, after] {
        assert_eq!(fs::read(path).unwrap(), b"mine");
    }
}

#[test]
fn bad_names_and_links_get_no_parameter_file() {
    let env = Env::new();
    for (uid, name, vendor) in [(A, "P0", "../.."), (B, "P1", ""), (C, "P2", "Linked")] {
        env.add(uid, name, vendor, "effect", vec![param(7, "Mix")]);
    }
    let outside = env.library("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(env.library(APPC)).unwrap();
    symlink(&outside, env.library(APPC).join("Linked")).unwrap();
    assert_eq!(env.sync().errors.len(), 1);
    assert!(all(&outside).is_empty());
    assert_eq!(all(&env.library(APPC)).len(), 1);
}

#[test]
fn a_broken_state_is_made_again() {
    let env = Env::new();
    env.add(A, "Verb", "Acme", "effect", vec![param(7, "Mix")]);
    env.add(B, "Mine", "Acme", "effect", vec![param(7, "Mix")]);
    env.good();
    let (verb, mine) = (appc(&env, "Acme", "Verb"), appc(&env, "Acme", "Mine"));
    fs::write(&mine, "mine").unwrap();
    fs::write(env.ours("configs.json"), "{").unwrap();
    assert_eq!(env.clear().errors.len(), 1);
    assert!(verb.exists());
    env.good();
    env.clear();
    assert!(!verb.exists());
    assert_eq!(fs::read(mine).unwrap(), b"mine");
}

// switch and timer

const STATE: &str = "/api/pluginracks";
const REBUILD: &str = "/api/pluginracks/rebuild";
const ON: &str = r#"{"enabled":true}"#;
const OFF: &str = r#"{"enabled":false}"#;

fn lists(env: &Env) -> usize {
    lock(&env.live).lists
}

fn done(racks: &Arc<Racks>) {
    until("the run is over", || !racks.state().running);
}

/// Many ticks.
fn a_while() {
    thread::sleep(TICK * 6);
}

#[test]
fn off_by_default_and_then_on() {
    let env = Env::new();
    let syn = env.syn();
    let _ = fs::remove_dir(env.ours(""));
    let racks = env.timer();
    racks.begin();
    let get = || env.racks(&racks, Method::GET, STATE, "");
    let last = json!({ "written": 0, "removed": 0, "failed": null, "err": "", "errors": null });
    let want = json!({ "enabled": false, "last": last, "last_run": "", "running": false });
    assert_eq!(get(), (200, want));
    let post = |path, body| env.racks(&racks, Method::POST, path, body);
    assert_eq!(post(REBUILD, "").0, 409);
    assert!(!env.ours("").exists()); // only looked
    assert_eq!(
        post(STATE, ON),
        (200, json!({ "enabled": true, "ok": true }))
    );
    done(&racks);
    assert!(syn.exists() && racks.is_on());
    assert_eq!(fs::read(env.ours("settings.json")).unwrap(), ON.as_bytes());
    let state = get().1;
    assert_eq!(
        (&state["enabled"], &state["last"]["written"]),
        (&json!(true), &json!(1))
    );
    let time = state["last_run"].as_str().unwrap();
    assert!(
        time.len() == 20 && &time[10..11] == "T" && time.ends_with('Z'),
        "{time}"
    );
    let lists = lists(&env);
    assert_eq!(post(REBUILD, ""), (200, json!({ "ok": true })));
    done(&racks);
    assert_eq!(lock(&env.live).lists, lists + 1);
    assert_eq!(lock(&env.live).thread, "racks"); // no place of `work`

    assert_eq!(post(STATE, OFF).0, 200);
    done(&racks);
    assert!(!syn.exists() && !racks.is_on());
    assert_eq!(lock(&env.live).lists, lists + 1);
}

#[test]
fn one_run_at_a_time() {
    let env = Env::new();
    env.syn();
    let racks = env.timer();
    racks.begin();
    let (go, wait) = mpsc::channel();
    lock(&env.live).wait = Some(wait);
    let post = |path, body| env.racks(&racks, Method::POST, path, body);
    assert_eq!(post(STATE, ON).0, 200);
    until("it runs", || lists(&env) == 1);
    let busy = (409, json!({ "error": "a run is going", "ok": false }));
    assert_eq!(post(REBUILD, ""), busy);
    assert_eq!(post(STATE, OFF), busy);
    let state = env.racks(&racks, Method::GET, STATE, "").1;
    assert_eq!(
        (&state["enabled"], &state["running"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(fs::read(env.ours("settings.json")).unwrap(), ON.as_bytes());
    go.send(()).unwrap();
    done(&racks);
    a_while();
    assert_eq!(lists(&env), 1);
}

#[test]
fn a_bad_request_switches_nothing() {
    let env = Env::new();
    let racks = env.timer();
    racks.begin();
    let ask = |method, path, body: &str| env.racks(&racks, method, path, body).0;
    let long = format!("{{\"enabled\":true{}}}", " ".repeat(BODY));
    for body in [
        "",
        "{}",
        "true",
        r#"{"Enabled":true}"#,
        r#"{"enabled":1}"#,
        "{\"enabled\":true}x",
        &long,
    ] {
        assert_eq!(ask(Method::POST, STATE, body), 400, "{body}");
    }
    assert_eq!(ask(Method::PUT, STATE, ON), 405);
    assert_eq!(ask(Method::GET, REBUILD, ""), 405);
    assert!(!env.ours("settings.json").exists());

    let part = Part::with(|hello| hello["read_only"] = json!(true));
    let env = Env {
        part,
        live: Shared::default(),
    };
    let racks = env.timer();
    for path in [STATE, REBUILD] {
        assert_eq!(env.racks(&racks, Method::POST, path, ON).0, 403);
    }
    assert_eq!(env.racks(&racks, Method::GET, STATE, "").0, 200);
}

#[test]
fn a_switch_that_cannot_be_saved_runs_nothing() {
    let env = Env::new();
    let racks = env.timer();
    racks.begin();
    assert!(!racks.is_on());
    fs::remove_dir(env.ours("")).unwrap();
    fs::write(&env.part.owner.paths.racks, "x").unwrap();
    assert_eq!(env.racks(&racks, Method::POST, STATE, ON).0, 500);
    a_while();
    assert_eq!(lists(&env), 0);
    assert!(!racks.is_on() && !racks.state().running);
}

#[test]
fn a_switch_that_cannot_be_read_leaves_all_as_it_is() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    fs::write(env.ours("settings.json"), "{").unwrap();
    let racks = env.timer();
    racks.begin();
    a_while();
    let state = env.racks(&racks, Method::GET, STATE, "").1;
    assert_eq!(state["enabled"], false);
    assert!(text(&state["last"], "err").starts_with("settings.json: "));
    assert!(syn.exists());
    racks.switch(true).unwrap();
    done(&racks);
    assert!(racks.is_on() && racks.state().last.error.is_empty());
}

#[test]
fn a_panic_is_only_an_error_of_the_run() {
    let env = Env::new();
    let syn = env.syn();
    let racks = env.timer();
    racks.begin();
    lock(&env.live).panics = true;
    racks.switch(true).unwrap();
    done(&racks);
    assert_eq!(racks.state().last.error, "panic: boom");
    lock(&env.live).panics = false;
    racks.rebuild().unwrap();
    done(&racks);
    assert!(syn.exists());
}

/// Not one tick later: the page and Push wait for it. One of some starts is enough, a slow computer
/// can hold us up.
#[test]
fn the_first_run_comes_at_once() {
    let soon = || {
        let env = Env::new();
        fs::write(env.ours("settings.json"), ON).unwrap();
        let racks = env.timer();
        let begin = Instant::now();
        racks.begin();
        until("the first run", || lists(&env) == 1);
        begin.elapsed() < TICK * 2 / 3
    };
    assert!((0..10).any(|_| soon()));
}

#[test]
fn a_change_gives_one_run() {
    let env = Env::new();
    let paths = env.part.owner.paths.clone();
    fs::write(env.ours("settings.json"), ON).unwrap();
    fs::write(&paths.database, "x").unwrap();
    let racks = env.timer();
    racks.begin();
    until("the first run", || lists(&env) == 1);
    let wal = PathBuf::from(format!("{}-wal", paths.database.display()));
    let old = SystemTime::now() - Duration::from_secs(3600);
    let mut runs = 1;
    // an older time is a change too: a restored file
    for (path, time) in [
        (&paths.database, None),
        (&wal, None),
        (&paths.folders, None),
        (&paths.database, Some(old)),
    ] {
        a_while();
        assert_eq!(lists(&env), runs, "{path:?}");
        fs::write(path, r#"{"folders":[]}"#).unwrap();
        if let Some(time) = time {
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_modified(time).unwrap();
        }
        runs += 1;
        until("a run", || lists(&env) >= runs);
        done(&racks);
    }
    a_while();
    // the write and its other time can be seen as two
    assert!((runs..=runs + 1).contains(&lists(&env)));
}

// G28
#[test]
fn a_list_that_cannot_be_read_is_tried_again() {
    let env = Env::new();
    let syn = env.syn();
    fs::write(env.ours("settings.json"), ON).unwrap();
    lock(&env.live).broken = Some("locked".into());
    let racks = env.timer();
    racks.begin();
    until("twice", || lists(&env) == 2);
    let waits = racks.state().again.unwrap().1;
    assert!(waits >= AGAIN);
    lock(&env.live).broken = None;
    until("written", || syn.exists());
    done(&racks);
    let runs = lists(&env);
    a_while();
    assert_eq!(lists(&env), runs);
}

#[test]
fn a_quiet_start_has_no_run() {
    let env = Env {
        part: Part::with(|hello| hello["quiet"] = json!(true)),
        live: Shared::default(),
    };
    fs::write(env.ours("settings.json"), ON).unwrap();
    let racks = env.timer();
    racks.begin();
    a_while();
    assert_eq!(lists(&env), 0);
    env.part.app.set_quiet(false);
    until("a run", || lists(&env) == 1);
}

/// Off was saved, then a cut: the racks are still there.
#[test]
fn what_off_has_left_goes_at_the_next_start() {
    let env = Env {
        part: Part::with(|hello| hello["quiet"] = json!(true)),
        live: Shared::default(),
    };
    let syn = env.syn();
    env.good();
    fs::write(env.ours("settings.json"), OFF).unwrap();
    let racks = env.timer();
    racks.begin();
    a_while();
    assert!(syn.exists());
    env.part.app.set_quiet(false);
    until("gone", || racks.state().last.removed == 1);
    assert!(!syn.exists() && !racks.is_on());
    // only once
    let time = racks.state().last_run;
    env.good();
    a_while();
    assert!(syn.exists() && racks.state().last_run == time);
}

/// Only parameter files are left: the cut was late.
#[test]
fn a_state_alone_is_enough_to_clean_up() {
    let env = Env::new();
    env.add(A, "Verb", "Acme", "effect", vec![param(1, "Mix")]);
    env.good();
    fs::remove_dir_all(env.library("Presets")).unwrap();
    let racks = env.timer();
    racks.begin();
    until("gone", || !env.ours("configs.json").exists());
    done(&racks);
    assert_eq!(files(&env.library("")), [""; 0]);
}

#[test]
fn the_end_stops_a_run() {
    let env = Env::new();
    let syn = env.syn();
    let racks = env.timer();
    racks.begin();
    let (go, wait) = mpsc::channel();
    lock(&env.live).wait = Some(wait);
    racks.switch(true).unwrap();
    until("it runs", || lists(&env) == 1);
    env.part.end();
    assert!(racks.stop.stopped());
    go.send(()).unwrap();
    done(&racks);
    assert!(!syn.exists());
}

fn alone(name: &str) {
    let out = std::process::Command::new("/proc/self/exe")
        .args(["--exact", &format!("racks::tests::{name}"), "--ignored"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

#[test]
fn off_costs_nothing() {
    alone("off_in_a_process_of_its_own");
}

#[test]
#[ignore = "another one starts it: it looks for the only thread with this name"]
fn off_in_a_process_of_its_own() {
    let env = Env::new();
    let syn = env.syn();
    env.good();
    let racks = env.timer();
    racks.begin();
    until("cleaned up", || !syn.exists());
    done(&racks);
    let runs = lists(&env);
    let switches = || {
        let mut all = fs::read_dir("/proc/self/task").unwrap().flatten();
        let path = all.find(|t| fs::read_to_string(t.path().join("comm")).unwrap() == "racks\n");
        let status = fs::read_to_string(path?.path().join("status")).unwrap();
        let lines = status.lines().filter(|l| l.contains("ctxt_switches"));
        Some(lines.map(String::from).collect::<Vec<_>>())
    };
    until("it sleeps", || {
        let before = switches();
        thread::sleep(TICK * 2);
        before.is_some() && before == switches()
    });
    let before = switches();
    thread::sleep(TICK * 25); // more than 60 s on a Push
    assert_eq!(switches(), before);
    assert_eq!(lists(&env), runs);
}
