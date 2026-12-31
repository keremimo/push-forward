use super::*;
use crate::tests::part::Part;
use std::os::unix::net::UnixListener;

const CLASS: &str = "56535456697461766974616C00000000";
const LIVE: Option<u32> = Some(77);

/// A plugin in Live: its sound, its parameters, and all that a window would hear.
struct Played {
    folder: PathBuf,
    state: Arc<Mutex<Vec<u8>>>,
}

impl Drop for Played {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn message(kind: u8, data: &[u8]) -> Vec<u8> {
    [&(data.len() as u32).to_le_bytes()[..], &[kind], data].concat()
}

/// As plugin-link does it: both states at once, then answers.
fn played(bundle: &str, device: u32, state: &[u8], names: &'static str) -> Played {
    let folder = sockets(bundle);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("link-77-{device}.sock"));
    let _ = fs::remove_file(&path);
    let live = UnixListener::bind(path).unwrap();
    let state = Arc::new(Mutex::new(state.to_vec()));
    let now = state.clone();
    thread::spawn(move || {
        for mut to in live.incoming().map_while(Result::ok) {
            let both = [message(b'S', &now.lock().unwrap()), message(b'K', b"view")].concat();
            // a cut in the middle of a message
            for piece in both.chunks(7) {
                let _ = to.write_all(piece);
            }
            let mut head = [0; 5];
            while to.read_exact(&mut head).is_ok() {
                let n = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
                let mut data = vec![0; n];
                to.read_exact(&mut data).unwrap();
                match head[4] {
                    b'S' => *now.lock().unwrap() = data,
                    b'L' => _ = to.write_all(&message(b'N', names.as_bytes())),
                    other => panic!("{other}"),
                }
            }
        }
    });
    Played { folder, state }
}

impl Played {
    fn state(&self) -> Vec<u8> {
        self.state.lock().unwrap().clone()
    }
}

struct Test {
    part: Part,
    all: Arc<Windows>,
    store: Arc<Store>,
    bundle: String,
}

fn test(name: &str) -> Test {
    let part = Part::new();
    let all = Windows::new(&part.owner, Live::new(part.owner.clone()));
    let store = super::super::tests::store(&part);
    let packs = part
        .owner
        .paths
        .library
        .join("Plugin Presets/My Synth/Bass");
    fs::create_dir_all(&packs).unwrap();
    for name in ["Deep", "Growl"] {
        let file = preset_file(CLASS, name.as_bytes(), b"");
        fs::write(packs.join(format!("{name}.vstpreset")), file).unwrap();
    }
    // sockets are in one folder for all: each test has its own bundle
    let bundle = format!("{name}-{}.vst3", std::process::id());
    Test {
        part,
        all,
        store,
        bundle,
    }
}

impl Test {
    fn listed(&self) -> Vec<Listed> {
        let one = |name: &str, uid: &str, path: String| Listed {
            uid: uid.into(),
            name: name.into(),
            path,
            ..Default::default()
        };
        vec![
            one("Synth", &"0".repeat(32), "/data/.vst/synth.so".into()),
            one("Synth", CLASS, format!("/data/.vst3/{}", self.bundle)),
        ]
    }

    fn find(&self) -> Result<Value, Refused> {
        self.all.find_in(&self.store, &self.listed(), "Synth", LIVE)
    }

    fn load(&self, device: u32, at: u32) -> Result<Value, Refused> {
        self.all.load_in(&self.store, device, at, LIVE)
    }

    fn undo(&self, device: u32) -> Result<Value, Refused> {
        self.all.undo_in(&self.store, device, LIVE)
    }

    fn save(&self, device: u32) -> Result<Value, Refused> {
        self.all.save_in(&self.store, device, LIVE)
    }
}

#[test]
fn undo_gives_the_sound_from_before_the_first_load() {
    let t = test("undo");
    let synth = played(&t.bundle, 1, b"mine, never saved", "1\t0.5\tCutoff\n");
    let found = t.find().unwrap();
    assert_eq!(found["devices"], json!([1]));
    assert_eq!(found["undo"], Value::Null);
    let shown = json!([{"name": "Deep", "folder": "Bass"}, {"name": "Growl", "folder": "Bass"}]);
    assert_eq!(found["presets"], shown);
    assert!(t.undo(1).is_err());

    assert_eq!(t.load(1, 0).unwrap()["undo"], true);
    assert_eq!(synth.state(), b"Deep");
    t.load(1, 1).unwrap();
    assert_eq!(synth.state(), b"Growl");
    // the list is read again: it is the same device
    assert_eq!(t.find().unwrap()["undo"], 1);
    assert_eq!(t.undo(1).unwrap()["undo"], false);
    assert_eq!(synth.state(), b"mine, never saved");
    assert!(t.undo(1).is_err(), "only one step");

    t.load(1, 0).unwrap();
    t.all.hand_forget(&t.store, []).unwrap();
    assert!(t.undo(1).is_err());
    assert_eq!(synth.state(), b"Deep");
    assert!(t.load(1, 0).is_err(), "no list, no number");
}

#[test]
fn another_device_or_another_live_has_no_undo() {
    let t = test("other");
    let one = played(&t.bundle, 1, b"one", "");
    let two = played(&t.bundle, 2, b"two", "");
    t.find().unwrap();
    t.load(1, 0).unwrap();
    assert!(t.undo(2).is_err());
    assert!(t.undo(1).is_err(), "the other one was chosen");
    t.load(1, 1).unwrap();
    t.load(2, 0).unwrap();
    t.undo(2).unwrap();
    assert_eq!((one.state(), two.state()), (b"Growl".into(), b"two".into()));
    t.load(2, 0).unwrap();
    assert!(t.all.undo_in(&t.store, 2, Some(78)).is_err());
    assert_eq!(two.state(), b"Deep");
    assert_eq!(t.load(3, 0).unwrap_err().text, AGAIN);
}

#[test]
fn a_preset_that_cannot_be_read_changes_nothing() {
    let t = test("bad");
    let synth = played(&t.bundle, 1, b"mine", "");
    t.find().unwrap();
    let packs = t
        .part
        .owner
        .paths
        .library
        .join("Plugin Presets/My Synth/Bass");
    fs::write(packs.join("Deep.vstpreset"), "broken").unwrap();
    assert!(t.load(1, 0).is_err());
    assert!(t.load(1, 9).is_err());
    assert_eq!(synth.state(), b"mine");
    assert!(t.undo(1).is_err());
}

#[test]
fn a_saved_sound_gets_the_next_free_number() {
    let t = test("save");
    let _synth = played(&t.bundle, 1, b"my sound", "");
    t.find().unwrap();
    // beside the packs of this plugin, whatever they call it
    let saved = t
        .part
        .owner
        .paths
        .library
        .join("Plugin Presets/My Synth/Saved");
    assert_eq!(t.save(1).unwrap()["name"], "Synth 1");
    let first = fs::read(saved.join("Synth 1.vstpreset")).unwrap();
    assert_eq!(first, preset_file(CLASS, b"my sound", b"view"));
    fs::write(saved.join("Synth 2.vstpreset"), "the user's").unwrap();
    assert_eq!(t.save(1).unwrap()["name"], "Synth 3");
    let user = fs::read_to_string(saved.join("Synth 2.vstpreset")).unwrap();
    assert_eq!(user, "the user's");
    // and it is in the list, and loads
    let found = t.find().unwrap();
    let names = found["presets"].as_array().unwrap();
    let at = names.iter().position(|p| p["name"] == "Synth 3").unwrap();
    assert_eq!(names[at]["folder"], "Saved");
    t.load(1, 0).unwrap();
    t.load(1, at as u32).unwrap();
}

#[test]
fn the_right_one_of_two_by_its_values() {
    let t = test("match");
    let _one = played(
        &t.bundle,
        1,
        b"1",
        "1\t0.500000\tCutoff\n2\t0.250000\tDrive\n",
    );
    let _two = played(
        &t.bundle,
        2,
        b"2",
        "1\t0.500000\tCutoff\n2\t0.750000\tDrive\n",
    );
    // another class of the same bundle
    let _fx = played(&t.bundle, 3, b"3", "1\t0.500000\tMix\n");
    t.find().unwrap();
    let shows = |cutoff: f64, drive: f64| {
        let shown = [("Cutoff".into(), cutoff), ("Drive".into(), drive)];
        t.all.match_in(&shown, LIVE).unwrap()
    };
    assert_eq!(
        shows(0.5, 0.75001),
        json!({"fits": [2], "sure": true, "busy": []})
    );
    // none has these now: a knob moves. Never a guess, but never the other plugin
    assert_eq!(
        shows(0.5, 0.5),
        json!({"fits": [1, 2], "sure": false, "busy": []})
    );
    let part = [("Cutoff".into(), 0.5)];
    let part = t.all.match_in(&part, LIVE).unwrap();
    assert_eq!(part, json!({"fits": [1, 2], "sure": false, "busy": []}));
    // the only one with such a parameter, whatever its value is now
    let fx = t.all.match_in(&[("Mix".into(), 0.9)], LIVE).unwrap();
    assert_eq!(fx, json!({"fits": [3], "sure": true, "busy": []}));
    let nothing = t.all.match_in(&[], LIVE).unwrap();
    assert_eq!(
        nothing,
        json!({"fits": [1, 2, 3], "sure": false, "busy": []})
    );
    // a window has one of them: it cannot be asked
    let mut program = window(&t, 2);
    assert_eq!(
        shows(0.5, 0.25),
        json!({"fits": [1, 2], "sure": false, "busy": [2]})
    );
    t.all.all().session = None;
    program.wait().unwrap();
}

#[test]
fn says_why_there_is_no_way_in() {
    let t = test("off");
    assert!(t.find().unwrap_err().text.contains("Edit live is off"));
    let other = t.all.find_in(&t.store, &t.listed(), "Operator", LIVE);
    assert!(other.unwrap_err().text.contains("Only VST3"));
}

/// Its window is open: what its program reads, line by line.
fn window(t: &Test, device: u32) -> std::process::Child {
    let mut child = std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut session = Session::new(t.bundle.clone(), Some(device));
    session.phase = Phase::Open;
    session.linked = Some(device);
    session.input = child.stdin.take();
    t.all.all().session = Some(session);
    child
}

#[test]
fn an_open_window_loads_and_keeps_for_us() {
    let t = test("window");
    let synth = played(&t.bundle, 1, b"direct", "");
    fs::create_dir_all(home(&t.store.paths)).unwrap();
    t.find().unwrap();
    let mut child = window(&t, 1);
    let out = child.stdout.take().unwrap();
    let all = t.all.clone();
    let program = thread::spawn(move || {
        let (mut sound, mut said) = (b"in the window".to_vec(), Vec::new());
        for line in std::io::BufRead::lines(std::io::BufReader::new(out)) {
            let line = line.unwrap();
            let (what, file) = line.split_once(' ').unwrap();
            said.push(what.to_owned());
            if what == "load" {
                sound = fs::read(file).unwrap();
            } else {
                fs::write(file, &sound).unwrap();
                all.with(0, |s| s.kept = Some(true));
            }
        }
        (sound, said)
    });
    t.load(1, 1).unwrap();
    assert_eq!(t.save(1).unwrap()["name"], "Synth 1");
    t.undo(1).unwrap();
    assert!(!home(&t.store.paths).join(KEPT).exists());
    t.all.all().session.as_mut().unwrap().phase = Phase::Starts;
    assert!(t.load(1, 1).unwrap_err().text.contains("opens now"));
    t.all.all().session = None;
    let (sound, said) = program.join().unwrap();
    child.wait().unwrap();
    assert_eq!(sound, b"in the window");
    assert_eq!(said, ["keep", "load", "keep", "load"]);
    assert_eq!(synth.state(), b"direct", "the link is the window's");
}
