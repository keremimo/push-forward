//! Against what the Go code did (`tests/rec/devices.txt`), against the plugin's own header, and with a made-up plugin.

use super::*;
use crate::block::at;
use crate::sys::{self, Shared};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const WAIT: Duration = Duration::from_secs(5);

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        // short: a socket is in there, and its path has a limit
        let n = N.fetch_add(1, Relaxed);
        let f = Path::new("/tmp").join(format!("pd-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&f);
        fs::create_dir_all(f.join("mem")).unwrap();
        Self(f)
    }
    fn config(&self) -> Config {
        Config {
            socket: self.0.join("s"),
            plugins: self.0.join("vst3"),
            racks: self.0.join("p"),
            memory: self.0.join("mem"),
            ..Config::new("braids", "My Hack", "The Vendor")
        }
    }
    fn memory(&self) -> usize {
        fs::read_dir(self.0.join("mem")).unwrap().count()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ---- the same as Go

fn recorded() -> Vec<Vec<Value>> {
    let text = include_str!("../tests/rec/devices.txt");
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// Go also has `key` and `role`, which the plugin does not use.
fn class(v: &Value) -> Class {
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_owned();
    let params = v["params"].as_array().unwrap().iter().map(|p| {
        let (min, max) = (p["min"].as_f64().unwrap(), p["max"].as_f64().unwrap());
        Param {
            name: text(p, "name"),
            range: match p["type"].as_str().unwrap() {
                "float" => Range::Float(min, max),
                "int" => Range::Int(min as i32, max as i32),
                "enum" => {
                    let all = p["options"].as_array().unwrap().iter();
                    Range::List(all.map(|o| o.as_str().unwrap().into()).collect())
                }
                _ => Range::Blank,
            },
            unit: text(p, "unit"),
            format: text(p, "format"),
            start: p["default"].as_f64().unwrap(),
        }
    });
    let banks = v["banks"].as_array().into_iter().flatten();
    let bank = |b: &Value| {
        b.as_array()
            .unwrap()
            .iter()
            .map(|i| i.as_u64().map_or(usize::MAX, |i| i as usize)) // one is -1
            .collect()
    };
    Class {
        uid: text(v, "uid"),
        name: text(v, "name"),
        kind: kind(v["kind"].as_str().unwrap()),
        id: text(v, "ref"),
        folder: text(v, "folder"),
        params: params.collect(),
        banks: banks.map(bank).collect(),
    }
}

fn kind(name: &str) -> Kind {
    let all = [Kind::Instrument, Kind::Effect, Kind::Midi, Kind::MidiEffect];
    all.into_iter().find(|k| k.name() == name).unwrap()
}

fn fnv(data: &[u8]) -> String {
    let h = data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{h:016x}")
}

#[test]
fn numbers_pages_and_racks_are_the_same_as_from_go() {
    let mut last = None;
    let mut seen = BTreeMap::new();
    for line in recorded() {
        let what = line[0].as_str().unwrap().to_owned();
        *seen.entry(what.clone()).or_insert(0) += 1;
        match what.as_str() {
            "uid" => {
                // one has a kind that is none
                let [space, k, id, uid] = [1, 2, 3, 4].map(|i| line[i].as_str().unwrap());
                if !k.is_empty() {
                    assert_eq!(Class::new(space, kind(k), id, "N", vec![], &[]).uid(), uid);
                }
            }
            "class" => {
                let mut c = class(&line[1]);
                c.fill_pages();
                last = Some(c);
            }
            "padded" => assert_eq!(last, Some(class(&line[1]))),
            "rack" => assert_eq!(
                fnv(files::xml(last.as_ref().unwrap()).unwrap().as_bytes()),
                line[1]
            ),
            _ => {}
        }
    }
    assert_eq!(
        (seen["uid"], seen["class"], seen["padded"], seen["rack"]),
        (6, 8, 8, 8)
    );
}

fn packed(path: &Path) -> Vec<u8> {
    let (mut xml, data) = (vec![], fs::read(path).unwrap());
    push_rack::unpack(&data).read_to_end(&mut xml).unwrap();
    xml
}

/// All files below, by their path.
fn below(top: &Path, folder: &Path, out: &mut BTreeMap<String, PathBuf>) {
    for f in fs::read_dir(folder).into_iter().flatten().flatten() {
        if f.path().is_dir() {
            below(top, &f.path(), out);
        } else {
            out.insert(
                f.path().strip_prefix(top).unwrap().to_str().unwrap().into(),
                f.path(),
            );
        }
    }
}

struct Nothing;
impl Provider for Nothing {
    fn open(&self, _: &Class) -> io::Result<(Box<dyn Sound>, Box<dyn State>)> {
        Err(io::Error::other("no such thing"))
    }
}

#[test]
fn files_are_the_same_as_from_go() {
    let t = Folder::new();
    let all = recorded();
    let classes = all
        .iter()
        .filter(|l| l[0] == "padded")
        .map(|l| class(&l[1]));
    let _s = start(&t.config(), classes.collect(), Nothing).unwrap();
    let mut got = BTreeMap::new();
    below(&t.0, &t.0.join("p"), &mut got);
    below(&t.0, &t.0.join("vst3"), &mut got);
    let want: Vec<_> = all.iter().filter(|l| l[0] == "file").collect();
    let names: Vec<_> = want.iter().map(|l| l[1].as_str().unwrap()).collect();
    assert_eq!(got.keys().collect::<Vec<_>>(), names);
    let read = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    for line in &want {
        let (name, content) = (line[1].as_str().unwrap(), line[3].as_str().unwrap());
        let path = &got[name];
        let mode = fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!(u64::from(mode), line[2].as_u64().unwrap(), "{name}");
        if name.ends_with(".adg") {
            assert_eq!(fnv(&packed(path)), content, "{name}");
        } else if name.ends_with(".so") {
            assert_eq!(&fs::read(path).unwrap()[..4], b"\x7fELF");
        } else if name.ends_with("classes.json") {
            let (got, want) = (read(&fs::read_to_string(path).unwrap()), read(content));
            assert_eq!(got["version"], 1);
            let list = |v: &Value| {
                v["classes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(class)
                    .collect::<Vec<_>>()
            };
            assert_eq!(list(&got).len(), 8);
            assert_eq!(list(&got), list(&want));
        } else if name.ends_with("livedevice.json") {
            let got = read(&fs::read_to_string(path).unwrap());
            assert_eq!(
                got["classes"],
                json!(t.0.join("vst3/My Hack.vst3/Contents/Resources/classes.json"))
            );
            assert_eq!(
                (&got["vendor"], &got["socket"]),
                (&json!("The Vendor"), &json!(t.0.join("s")))
            );
            let folders = &all.iter().find(|l| l[0] == "folders").unwrap()[1];
            let folders = folders
                .to_string()
                .replace("/p/", &format!("{}/p/", t.0.display()));
            assert_eq!(got["presets"], read(&folders));
        } else {
            assert_eq!(
                read(&fs::read_to_string(path).unwrap()),
                read(content),
                "{name}"
            );
        }
    }
}

/// The plugin has the numbers in C.
#[test]
fn the_memory_is_as_the_plugin_has_it() {
    fn eval(e: &str, known: &BTreeMap<String, usize>) -> usize {
        let e = e.trim();
        let e = e
            .strip_prefix('(')
            .and_then(|e| e.strip_suffix(')'))
            .unwrap_or(e)
            .trim();
        if let Some((a, b)) = e.rsplit_once('+') {
            return eval(a, known) + eval(b, known);
        }
        if let Some((a, b)) = e.rsplit_once('*') {
            return eval(a, known) * eval(b, known);
        }
        let n = e.trim_end_matches('u');
        let hex = n
            .strip_prefix("0x")
            .map(|h| usize::from_str_radix(h, 16).unwrap());
        hex.or(n.parse().ok()).unwrap_or_else(|| known[e])
    }
    let mut c = BTreeMap::new();
    for line in include_str!("../plugin/source/livedevice_ipc.h").lines() {
        let Some((name, value)) = line
            .strip_prefix("#define LD_")
            .and_then(|l| l.split_once(' '))
        else {
            continue;
        };
        let value = value.split("/*").next().unwrap();
        let v = eval(value, &c);
        c.insert(format!("LD_{name}"), v);
    }
    let want = [
        ("IPC_MAGIC", block::MAGIC as usize),
        ("IPC_VERSION", block::VERSION as usize),
        ("IPC_MAXF", MAX_FRAMES),
        ("IPC_MAXEV", MAX_EVENTS),
        ("IPC_MAXPAR", MAX_PARAMS),
        ("OFF_MAGIC", at::MAGIC * 4),
        ("OFF_VERSION", at::VERSION * 4),
        ("OFF_REQ", at::REQ * 4),
        ("OFF_DONE", at::DONE * 4),
        ("OFF_FRAMES", at::FRAMES * 4),
        ("OFF_FLAGS", at::FLAGS * 4),
        ("OFF_BPM", at::BPM * 4),
        ("OFF_BEAT", at::BEAT * 4),
        ("OFF_NEV", at::EVENTS * 4),
        ("OFF_NPAR", at::PARAMS * 4),
        ("OFF_LATE", at::LATE * 4),
        ("OFF_ALIVE", at::ALIVE * 4),
        ("OFF_EVENTS", at::EVENT * 4),
        ("OFF_PARAMS", at::PARAM * 4),
        ("OFF_IN_L", at::IN[0] * 4),
        ("OFF_IN_R", at::IN[1] * 4),
        ("OFF_OUT_L", at::OUT[0] * 4),
        ("OFF_OUT_R", at::OUT[1] * 4),
        ("OFF_ONEV", at::EVENTS_OUT * 4),
        ("OFF_OEVENTS", at::EVENT_OUT * 4),
        ("OFF_ONPAR", at::PARAMS_OUT * 4),
        ("OFF_OPARAMS", at::PARAM_OUT * 4),
        ("IPC_SIZE", at::SIZE * 4),
    ];
    let want: BTreeMap<_, _> = want.map(|(k, v)| (format!("LD_{k}"), v)).into();
    assert_eq!(c, want);
}

// ---- names, parameters, files

#[test]
fn a_parameter_goes_from_0_to_1_and_back() {
    let cut = Param::float("Cut", 20., 220., 70.).unit("Hz");
    assert_eq!(
        (cut.start, cut.value(0.25), cut.value(1.)),
        (0.25, 70., 220.)
    );
    let oct = Param::int("Octave", -2, 2, 0);
    assert_eq!(
        (oct.start, oct.value(0.5), oct.value(0.7), oct.value(0.)),
        (0.5, 0., 1., -2.)
    );
    let wave = Param::list("Wave", &["A", "B", "C"], 1);
    assert_eq!(
        (wave.start, wave.value(0.5), wave.value(1.), wave.value(0.2)),
        (0.5, 1., 2., 0.)
    );
    assert_eq!(
        (
            Param::list("One", &["A"], 0).value(1.),
            Param::int("Odd", 3, 3, 3).start
        ),
        (0., 0.)
    );
    assert_eq!(Param::float("Out", 0., 1., 7.).start, 1.);
}

#[test]
fn what_the_plugin_would_refuse_is_refused_here() {
    let t = Folder::new();
    let device = |name: &str, n: usize, banks: &[&[usize]]| {
        let params = (0..n)
            .map(|i| Param::float(&format!("P {i}"), 0., 1., 0.))
            .collect();
        Class::new("s", Kind::Effect, "e", name, params, banks)
    };
    let start = |c: &Config, class| {
        start(c, vec![class], Nothing)
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    let c = t.config();
    assert_eq!(start(&c, device("A", 256, &[])), Ok(()));
    assert!(
        start(&c, device("A", 257, &[]))
            .unwrap_err()
            .contains("257 parameters")
    );
    assert!(
        start(&c, device("A", 256, &[&[0]]))
            .unwrap_err()
            .contains("263 parameters")
    );
    assert!(
        start(&c, device("", 1, &[]))
            .unwrap_err()
            .contains("has no name")
    );
    for bad in ["../evil", "", " a", "a/b", "\u{e4}"] {
        let c = Config {
            plugin: bad.into(),
            ..t.config()
        };
        assert!(
            start(&c, device("A", 1, &[]))
                .unwrap_err()
                .contains("bad name"),
            "{bad}"
        );
    }
}

fn one(kind: Kind, name: &str) -> Class {
    Class::new(
        "test",
        kind,
        name,
        name,
        vec![Param::float("A", 0., 1., 0.)],
        &[],
    )
}

#[test]
fn live_looks_again_only_after_a_change() {
    let t = Folder::new();
    let so =
        t.0.join("vst3/My Hack.vst3/Contents/x86_64-linux/My Hack.so");
    let old = SystemTime::now() - Duration::from_secs(3600);
    let changed = |classes: Vec<Class>| {
        drop(start(&t.config(), classes, Nothing).unwrap());
        let changed =
            fs::metadata(&so).unwrap().modified().unwrap() > old + Duration::from_secs(60);
        File::options()
            .write(true)
            .open(&so)
            .unwrap()
            .set_modified(old)
            .unwrap();
        changed
    };
    assert!(changed(vec![one(Kind::Effect, "A")]));
    assert!(!changed(vec![one(Kind::Effect, "A")]));
    assert!(changed(vec![
        one(Kind::Effect, "A"),
        one(Kind::Effect, "B")
    ]));
    let wrong = so
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("Resources/moduleinfo.json");
    fs::write(&wrong, "{}").unwrap();
    assert!(!changed(vec![
        one(Kind::Effect, "A"),
        one(Kind::Effect, "B")
    ]));
    assert!(!wrong.exists());
}

#[test]
fn a_rack_of_the_user_is_never_touched() {
    let t = Folder::new();
    let run = |classes: Vec<Class>| drop(start(&t.config(), classes, Nothing).unwrap());
    let inst = t.0.join("p/Instruments/The Vendor");
    let (a, b) = (one(Kind::Instrument, "A"), one(Kind::Instrument, "B"));
    run(vec![a.clone(), b.clone(), one(Kind::MidiEffect, "None")]);
    let user = [inst.join("Mine.adg"), inst.join("notes.txt")];
    for f in &user {
        fs::write(f, "mine").unwrap();
    }
    let time = fs::metadata(inst.join("A.adg"))
        .unwrap()
        .modified()
        .unwrap();
    run(vec![a.clone()]);
    assert!(inst.join("A.adg").exists() && !inst.join("B.adg").exists());
    assert_eq!(
        fs::metadata(inst.join("A.adg"))
            .unwrap()
            .modified()
            .unwrap(),
        time
    ); // not written again
    // saved over ours, under its name: with the state of the plugin it is the user's
    let saved = push_rack::pack("<Ableton><ProcessorState>0A</ProcessorState></Ableton>").unwrap();
    fs::write(inst.join("A.adg"), &saved).unwrap();
    run(vec![a.clone()]);
    assert_eq!(fs::read(inst.join("A.adg")).unwrap(), saved);
    let list = fs::read_to_string(inst.join(".livedevice-presets")).unwrap();
    assert_eq!(list, "[]"); // Push Catalog removes what is listed
    fs::write(inst.join(".livedevice-presets"), r#"["A.adg"]"#).unwrap();
    run(vec![b.clone()]);
    assert_eq!(fs::read(inst.join("A.adg")).unwrap(), saved);
    fs::remove_file(inst.join("A.adg")).unwrap();
    run(vec![a.clone()]);
    // another folder: ours go, what is not ours stays
    let mut moved = a.clone();
    moved.folder = "Deep".into();
    run(vec![moved]);
    assert!(!inst.join("A.adg").exists() && !inst.join(".livedevice-presets").exists());
    assert!(user.iter().all(|f| fs::read(f).unwrap() == b"mine"));
    assert!(t.0.join("p/Instruments/Deep/A.adg").exists());
    run(vec![a]);
    assert!(!t.0.join("p/Instruments/Deep").exists());
    // a list that names files elsewhere
    fs::write(
        inst.join(".livedevice-presets"),
        r#"["../../x.adg", "Mine.adg", 5]"#,
    )
    .unwrap();
    fs::write(t.0.join("p/x.adg"), "far").unwrap();
    run(vec![b]);
    assert!(t.0.join("p/x.adg").exists() && user[0].exists()); // no rack of ours, whatever the list says
}

/// Without a plugin in it a rack has no state either, and we cannot make it again.
#[test]
fn a_rack_with_only_lives_own_devices_is_the_users() {
    let t = Folder::new();
    let run = |classes: Vec<Class>| drop(start(&t.config(), classes, Nothing).unwrap());
    let inst = t.0.join("p/Instruments/The Vendor");
    let (rack, list) = (inst.join("A.adg"), inst.join(".livedevice-presets"));
    let a = one(Kind::Instrument, "A");
    let native = push_rack::pack("<Ableton><Drift /></Ableton>").unwrap();
    fs::create_dir_all(&inst).unwrap();
    for (what, listed) in [(&native[..], false), (&native, true), (b"torn", true)] {
        fs::write(&rack, what).unwrap();
        if listed {
            fs::write(&list, r#"["A.adg"]"#).unwrap();
        }
        run(vec![a.clone()]);
        assert_eq!(fs::read(&rack).unwrap(), what);
        assert_eq!(fs::read_to_string(&list).unwrap(), "[]");
        fs::write(&list, r#"["A.adg"]"#).unwrap();
        run(vec![one(Kind::Instrument, "B")]);
        assert_eq!(fs::read(&rack).unwrap(), what);
    }
    // cut by a power failure: nobody's
    fs::write(&rack, "").unwrap();
    run(vec![a.clone()]);
    assert!(!fs::read(&rack).unwrap().is_empty());
    assert_eq!(fs::read_to_string(&list).unwrap(), r#"["A.adg"]"#);
}

#[test]
fn a_plugin_of_the_user_with_our_name_stays() {
    let t = Folder::new();
    let so =
        t.0.join("vst3/My Hack.vst3/Contents/x86_64-linux/My Hack.so");
    fs::create_dir_all(so.parent().unwrap()).unwrap();
    fs::write(&so, "theirs").unwrap();
    let run = || drop(start(&t.config(), vec![one(Kind::Effect, "A")], Nothing).unwrap());
    run();
    assert_eq!(fs::read(&so).unwrap(), b"theirs");
    assert!(!t.0.join("vst3/My Hack.vst3/Contents/Resources").exists());
    // ours, cut by a power failure before the program was there
    fs::remove_dir_all(t.0.join("vst3")).unwrap();
    let resources = t.0.join("vst3/My Hack.vst3/Contents/Resources");
    fs::create_dir_all(&resources).unwrap();
    fs::write(resources.join("livedevice.json.tmp"), "{").unwrap();
    run();
    assert_eq!(&fs::read(&so).unwrap()[..4], b"\x7fELF");
}

#[test]
fn a_full_disk_does_not_stop_the_sound() {
    let t = Folder::new();
    fs::write(t.0.join("vst3"), "a file is in the way").unwrap();
    let s = start(&t.config(), vec![one(Kind::Effect, "Gain")], Rig::default()).unwrap();
    let (mut p, _) = Plug::open(&t, "Gain", Kind::Effect);
    p.block(8, 0.5, &[], &[]);
    assert_eq!(p.out(0, 8), [0.5; 8]);
    drop(s);
}

// ---- a made-up plugin

/// Gain, and each note once more an octave up. Its second parameter follows the first.
struct Gain(f32, Arc<AtomicBool>);
impl Sound for Gain {
    fn process(&mut self, b: &mut Block) {
        for &(i, v) in &b.params {
            assert_eq!(i, 0);
            self.0 = v;
            b.changed.send(1, v / 2.);
        }
        for m in &b.events {
            if let &[on, note, velocity] = m.bytes() {
                assert!(note != 13, "a bug");
                b.midi.send(m.at, &[on, note + 12, velocity]);
            }
        }
        for side in 0..2 {
            for (to, from) in b.output[side].iter_mut().zip(&b.input[side]) {
                *to = from * self.0;
            }
        }
        if let Some(t) = b.time.filter(|t| t.playing) {
            b.output[1].fill((t.bpm + t.beat) as f32);
        }
    }
}
impl Drop for Gain {
    fn drop(&mut self) {
        self.1.store(true, Relaxed);
    }
}

struct Text(Arc<Mutex<String>>);
impl State for Text {
    fn save(&mut self) -> String {
        let text = self.0.lock().unwrap().clone();
        assert!(text != "13", "a bug");
        text
    }
    fn load(&mut self, state: &str) -> Result<(), String> {
        if state == "bad" {
            return Err("cannot read it".into());
        }
        *self.0.lock().unwrap() = state.into();
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Rig {
    gone: Arc<AtomicBool>,
}
impl Provider for Rig {
    fn open(&self, c: &Class) -> io::Result<(Box<dyn Sound>, Box<dyn State>)> {
        if c.name == "Broken" {
            return Err(io::Error::other("no engine"));
        }
        Ok((
            Box::new(Gain(1., self.gone.clone())),
            Box::new(Text(Arc::default())),
        ))
    }
}

struct Line(BufReader<UnixStream>);
impl Line {
    fn to(t: &Folder) -> Self {
        Self(BufReader::new(UnixStream::connect(t.0.join("s")).unwrap()))
    }
    fn raw(&mut self, text: &str) -> Value {
        self.0.get_mut().write_all(text.as_bytes()).unwrap();
        let mut line = String::new();
        self.0.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn ask(&mut self, v: Value) -> Value {
        self.raw(&format!("{v}\n"))
    }
}

/// Does what `plugin/source/proxy.cpp` does.
struct Plug {
    line: Line,
    mem: Shared,
    id: Value,
}
impl Plug {
    fn open(t: &Folder, name: &str, kind: Kind) -> (Self, PathBuf) {
        let mut line = Line::to(t);
        let uid = one(kind, name).uid;
        let got = line.ask(json!({"op": "create", "uid": uid}));
        assert_eq!(got["ok"], true, "{got}");
        let path = PathBuf::from(got["shm"].as_str().unwrap());
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o666);
        let f = File::options().read(true).write(true).open(&path).unwrap();
        let mem = Shared::map(&f, at::SIZE * 4).unwrap();
        assert_eq!(mem.words()[at::MAGIC].load(Relaxed), block::MAGIC);
        let id = got["id"].clone();
        (Self { line, mem, id }, path)
    }
    fn put(&self, i: usize, v: u32) {
        self.mem.words()[i].store(v, Relaxed);
    }
    fn get(&self, i: usize) -> u32 {
        self.mem.words()[i].load(Relaxed)
    }
    fn send(&mut self, frames: usize, sound: f32, params: &[(u32, f32)], midi: &[&[u8]]) -> u32 {
        self.put(at::FRAMES, frames as u32);
        for side in at::IN {
            (0..frames.min(MAX_FRAMES)).for_each(|i| self.put(side + i, sound.to_bits()));
        }
        for (i, &(param, v)) in params.iter().enumerate() {
            self.put(at::PARAM + i * 2, param);
            self.put(at::PARAM + i * 2 + 1, v.to_bits());
        }
        self.put(at::PARAMS, params.len() as u32);
        for (i, m) in midi.iter().enumerate() {
            let mut all = [m.len() as u8, 0, 0, 0];
            all[1..=m.len()].copy_from_slice(m);
            self.put(at::EVENT + i * 2, i as u32);
            self.put(at::EVENT + i * 2 + 1, u32::from_le_bytes(all));
        }
        self.put(at::EVENTS, midi.len() as u32);
        let n = self.mem.words()[at::REQ].fetch_add(1, Release) + 1;
        sys::wake(&self.mem.words()[at::REQ]);
        n
    }
    fn block(&mut self, frames: usize, sound: f32, params: &[(u32, f32)], midi: &[&[u8]]) {
        let n = self.send(frames, sound, params, midi);
        let done = &self.mem.words()[at::DONE];
        let end = Instant::now() + WAIT;
        while done.load(Acquire) != n {
            assert!(Instant::now() < end, "no answer to block {n}");
            sys::wait(done, done.load(Acquire), Duration::from_millis(10));
        }
    }
    fn out(&self, side: usize, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| f32::from_bits(self.get(at::OUT[side] + i)))
            .collect()
    }
}

/// Two parameters, and the second bank makes the first one a page: 7 blanks.
fn gain() -> Class {
    let p = |name| Param::float(name, 0., 1., 1.);
    let mut c = Class::new(
        "test",
        Kind::Effect,
        "Gain",
        "Gain",
        vec![p("Gain"), p("Spare")],
        &[&[0], &[1]],
    );
    c.folder = "F".into();
    c
}

#[test]
fn a_block_goes_in_and_out() {
    let t = Folder::new();
    let s = start(&t.config(), vec![gain()], Rig::default()).unwrap();
    let (mut p, _) = Plug::open(&t, "Gain", Kind::Effect);
    assert_eq!(p.get(at::VERSION), 2);
    p.block(128, 0.5, &[(0, 0.5)], &[&[0x90, 60, 100], &[0x80, 60, 0]]);
    assert_eq!(
        (p.out(0, 128), p.out(1, 128)),
        (vec![0.25; 128], vec![0.25; 128])
    );
    assert_eq!(p.get(at::EVENTS_OUT), 2);
    assert_eq!(p.get(at::EVENT_OUT + 1).to_le_bytes(), [3, 0x90, 72, 100]);
    assert_eq!(
        (
            p.get(at::EVENT_OUT + 2),
            p.get(at::EVENT_OUT + 3).to_le_bytes()
        ),
        (1, [3, 0x80, 72, 0])
    );
    assert_eq!((p.get(at::PARAMS_OUT), p.get(at::PARAM_OUT)), (1, 1));
    assert_eq!(f32::from_bits(p.get(at::PARAM_OUT + 1)), 0.25);
    // A blank and one that is not there never reach the sound. Too far is cut, and no number is left out
    p.block(64, 1., &[(5, 0.), (99, 0.), (0, f32::NAN)], &[]);
    assert_eq!(
        (p.out(0, 64), p.get(at::EVENTS_OUT), p.get(at::PARAMS_OUT)),
        (vec![0.5; 64], 0, 0)
    );
    p.block(64, 1., &[(0, 7.)], &[]);
    assert_eq!(p.out(0, 64), [1.; 64]);
    // Live gets no sound that is no number
    p.block(4, f32::INFINITY, &[], &[]);
    assert_eq!(p.out(0, 4), [0.; 4]);
    // the most, and more than that
    p.block(MAX_FRAMES, 0.5, &[], &[]);
    assert_eq!(p.out(1, MAX_FRAMES), [0.5; MAX_FRAMES]);
    p.block(MAX_FRAMES + 1, 0.25, &[], &[]);
    assert_eq!(p.out(1, 1), [0.5]); // nothing written
    // when Live plays
    for (i, v) in [(at::BPM, 120.5_f64), (at::BEAT, 3.25)] {
        p.put(i, v.to_bits() as u32);
        p.put(i + 1, (v.to_bits() >> 32) as u32);
    }
    for (flags, want) in [(3, 123.75), (2, 0.5), (1, 0.5)] {
        p.put(at::FLAGS, flags);
        p.block(2, 0.5, &[], &[]);
        assert_eq!(p.out(1, 2), [want; 2], "{flags}");
    }
    p.put(at::LATE, 4);
    let d = &s.devices()[0];
    assert_eq!(
        (&d["name"], &d["kind"], &d["ref"], &d["late"]),
        (&json!("Gain"), &json!("effect"), &json!("Gain"), &json!(4))
    );
    assert_eq!(
        (&d["blocks"], &d["notes_in"], &d["notes_out"]),
        (&json!(9), &json!(1), &json!(1))
    );
    assert_eq!((&d["id"], &d["out_peak"]), (&p.id, &json!(123.75)));
}

#[test]
fn it_shows_that_it_lives_while_live_is_silent() {
    let t = Folder::new();
    let _s = start(&t.config(), vec![gain()], Rig::default()).unwrap();
    let (p, _) = Plug::open(&t, "Gain", Kind::Effect);
    let first = p.get(at::ALIVE);
    until("no sign", || p.get(at::ALIVE) > first + 1);
}

#[test]
fn a_state_is_saved_and_only_its_own_plugin_changes_it() {
    let t = Folder::new();
    let _s = start(&t.config(), vec![gain()], Rig::default()).unwrap();
    let (mut a, _) = Plug::open(&t, "Gain", Kind::Effect);
    let (mut b, _) = Plug::open(&t, "Gain", Kind::Effect);
    let ok = json!({"ok": true});
    let set = |id: &Value, s: &str| json!({"op": "set_state", "id": id, "state": s});
    let get = |id: &Value| json!({"op": "get_state", "id": id});
    let text = "Gr\u{fc}n \"<&>\"\n\\";
    assert_eq!(a.line.ask(set(&a.id, text)), ok);
    assert_eq!(b.line.ask(get(&a.id)), json!({"ok": true, "state": text}));
    assert_eq!(b.line.ask(get(&b.id)), json!({"ok": true, "state": ""}));
    let no = json!({"ok": false, "error": "no such device"});
    assert_eq!(b.line.ask(set(&a.id, "x")), no);
    assert_eq!(b.line.ask(json!({"op": "destroy", "id": a.id})), ok); // as if done, and it is still there
    assert_eq!(
        a.line.ask(set(&a.id, "bad")),
        json!({"ok": false, "error": "cannot read it"})
    );
    assert_eq!(a.line.ask(get(&a.id))["state"], text);
    assert_eq!(a.line.ask(json!({"op": "destroy", "id": a.id})), ok);
    assert_eq!(a.line.ask(get(&a.id)), no);
}

#[test]
fn a_wrong_question_gets_an_answer_and_the_line_stays() {
    let t = Folder::new();
    let _s = start(
        &t.config(),
        vec![gain(), one(Kind::Effect, "Broken")],
        Rig::default(),
    )
    .unwrap();
    let mut l = Line::to(&t);
    let error = |v: Value| v["error"].as_str().unwrap().to_owned();
    assert_eq!(error(l.raw("{no\n")), "bad request");
    assert_eq!(error(l.raw("[1]\n")), "unknown op ");
    assert_eq!(error(l.ask(json!({"op": "dance"}))), "unknown op dance");
    assert_eq!(
        error(l.ask(json!({"op": "create", "uid": "12"}))),
        "unknown class 12"
    );
    assert_eq!(
        error(l.ask(json!({"op": "create", "uid": one(Kind::Effect, "Broken").uid}))),
        "no engine"
    );
    assert_eq!(
        error(l.ask(json!({"op": "get_state", "id": -1}))),
        "no such device"
    );
    assert_eq!(t.memory(), 0);
}

#[test]
fn a_device_goes_with_its_plugin_and_all_go_with_us() {
    let t = Folder::new();
    // of an earlier life, and of somebody else
    for name in ["braids-dev-17", "braids-dev-x", "other-dev-17"] {
        fs::write(t.0.join("mem").join(name), "").unwrap();
    }
    let rig = Rig::default();
    let s = start(&t.config(), vec![gain()], rig.clone()).unwrap();
    assert_eq!(t.memory(), 2);
    let (p, path) = Plug::open(&t, "Gain", Kind::Effect);
    assert!(path.exists() && !rig.gone.load(Relaxed));
    drop(p); // Live crashed
    until("the device is still there", || !path.exists());
    assert!(rig.gone.swap(false, Relaxed));
    assert_eq!(s.devices(), json!([]));
    let (_p, path) = Plug::open(&t, "Gain", Kind::Effect);
    drop(s);
    assert!(rig.gone.load(Relaxed) && !path.exists() && !t.0.join("s").exists());
    // the same place again, with new numbers
    let _s = start(&t.config(), vec![gain()], rig).unwrap();
    let (q, _) = Plug::open(&t, "Gain", Kind::Effect);
    assert_ne!(q.id, _p.id);
    assert!(q.id.as_u64().unwrap() < 1 << 31);
}

/// Live hears silence, all other devices play on, and the plugin can have a new one.
#[test]
fn a_bug_in_one_sound_ends_only_that_one() {
    let t = Folder::new();
    let _s = start(&t.config(), vec![gain()], Rig::default()).unwrap();
    let (mut a, path) = Plug::open(&t, "Gain", Kind::Effect);
    let (mut b, _) = Plug::open(&t, "Gain", Kind::Effect);
    a.send(8, 1., &[], &[&[0x90, 13, 1]]);
    b.block(8, 1., &[], &[]);
    let ask = json!({"op": "destroy", "id": a.id});
    assert_eq!(a.line.ask(ask)["ok"], true);
    assert!(!path.exists());
    b.block(8, 1., &[], &[]);
    assert_eq!(b.out(0, 8), [1.; 8]);
}

/// Not a new device each time: Live asks for the state again and again.
#[test]
fn a_bug_in_a_state_is_an_error_and_the_device_stays() {
    let t = Folder::new();
    let _s = start(&t.config(), vec![gain()], Rig::default()).unwrap();
    let (mut a, path) = Plug::open(&t, "Gain", Kind::Effect);
    a.line
        .ask(json!({"op": "set_state", "id": a.id, "state": "13"}));
    for _ in 0..2 {
        let got = a.line.ask(json!({"op": "get_state", "id": a.id}));
        assert_eq!(got["ok"], false, "{got}");
    }
    a.block(8, 1., &[], &[]);
    assert_eq!(a.out(0, 8), [1.; 8]);
    drop(a);
    until("the device is still there", || !path.exists());
}

/// `output[side][m.at]` is what everyone writes.
#[test]
fn an_event_is_always_inside_the_block() {
    let t = Folder::new();
    let f = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(t.0.join("m"))
        .unwrap();
    f.set_len(at::SIZE as u64 * 4).unwrap();
    let mem = Shared::map(&f, at::SIZE * 4).unwrap();
    let put = |i: usize, v: u32| mem.words()[i].store(v, Relaxed);
    put(at::EVENTS, 2);
    put(at::EVENT, 8);
    put(at::EVENT + 1, u32::from_le_bytes([3, 0x90, 60, 1]));
    put(at::EVENT + 2, 7);
    put(at::EVENT + 3, u32::from_le_bytes([3, 0x90, 61, 1]));
    let mut b = Block::new(&gain(), 16);
    for (frames, want) in [(8, 7), (0, 0)] {
        put(at::FRAMES, frames);
        b.read(mem.words());
        assert_eq!(b.events.iter().map(|m| m.at).max(), Some(want));
    }
}

#[test]
fn midi_and_changes_out_have_a_limit() {
    let mut b = Block::new(&gain(), 16);
    assert!(
        !b.midi.send(0, &[])
            && !b.midi.send(0, &[60])
            && !b.midi.send(0, &[0xF8])
            && !b.midi.send(0, &[0x90, 1, 2, 3])
    );
    assert!((0..MAX_EVENTS).all(|i| b.midi.send(i, &[0xD0, 1])) && !b.midi.send(0, &[0xD0, 1]));
    assert_eq!(b.midi.sent()[3].bytes(), [0xD0, 1]);
    assert!(!b.changed.send(2, 0.) && !b.changed.send(99, 0.) && !b.changed.send(0, f32::NAN));
    assert!((0..MAX_PARAMS).all(|_| b.changed.send(0, 2.)) && !b.changed.send(0, 0.));
    assert_eq!(b.changed.sent()[0], (0, 1.));
}

#[test]
fn files_of_ours_are_open_for_live() {
    let t = Folder::new();
    let _s = start(&t.config(), vec![gain()], Rig::default()).unwrap();
    assert_eq!(
        fs::metadata(t.0.join("s")).unwrap().permissions().mode() & 0o777,
        0o666
    );
}
