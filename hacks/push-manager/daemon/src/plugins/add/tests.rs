use super::super::disk::cut::with_free;
use super::super::job::LIMITS;
use super::super::job::tests::{Bench, PRESET1, PRESET2, did, notes, tries, zipped};
use super::super::store::FREE;
use super::super::store::tests::shop::{SO, SURGE, want_err};
use super::*;
use crate::run::Stop;
use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

const UNKNOWN: &str = "No plugin or known preset in this file.";
const MAC: &str = "This is a Mac plugin. Push needs the Linux version.";

type Files<'a> = &'a [(&'a str, &'a [u8])];

fn so(bundle: &str) -> &str {
    format!("{bundle}/{SO}").leak()
}

impl Bench {
    fn upload(&self, files: Files) -> PathBuf {
        let (folder, _) = new_upload(self).unwrap();
        for (name, data) in files {
            let path = folder.join(FILES).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        folder
    }

    #[track_caller]
    fn adds(&self, files: Files) -> Did {
        let done = add(self.order(&Stop::default()), self.upload(files));
        self.clean();
        done.unwrap()
    }
}

pub fn adds(bench: &Bench, files: Files) -> Did {
    bench.adds(files)
}

/// A small .vstpreset of this class.
fn ready_preset(class: &str) -> Vec<u8> {
    let mut b = b"VST3\x01\0\0\0".to_vec();
    b.extend(class.as_bytes());
    b.extend(52u64.to_le_bytes());
    b.extend(b"statList");
    b.extend(1u32.to_le_bytes());
    b.extend(b"Comp");
    b.extend(48u64.to_le_bytes());
    b.extend(4u64.to_le_bytes());
    b
}

fn targz(files: Files) -> Vec<u8> {
    let mut all = GzEncoder::new(Vec::new(), Compression::fast());
    for (name, data) in files {
        let mut head = [0u8; 512];
        head[..name.len()].copy_from_slice(name.as_bytes());
        head[100..107].copy_from_slice(b"0000644");
        head[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
        head[136..147].copy_from_slice(b"00000000000");
        head[148..156].copy_from_slice(b"        ");
        head[156] = b'0';
        head[257..263].copy_from_slice(b"ustar\0");
        head[263..265].copy_from_slice(b"00");
        let sum: u32 = head.iter().map(|b| u32::from(*b)).sum();
        head[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        all.write_all(&head).unwrap();
        all.write_all(data).unwrap();
        let rest = data.len().next_multiple_of(512) - data.len();
        all.write_all(&vec![0; rest]).unwrap();
    }
    all.write_all(&[0; 1024]).unwrap();
    all.finish().unwrap()
}

#[test]
fn pack_for_missing_plugin() {
    let sh = Bench::new();
    let got = sh.adds(&[("One.vital", PRESET1.as_bytes())]);
    let want = "These presets need Vital, which is not installed.";
    assert_eq!(got, notes(&[want]));
    sh.nothing();
}

#[test]
fn unknown() {
    let sh = Bench::new();
    let want = notes(&[UNKNOWN]);
    assert_eq!(sh.adds(&[("a.txt", b"hello")]), want);
    let zip = zipped(&[("b.txt", b"x"), ("c.txt", b"y")]);
    assert_eq!(sh.adds(&[("a.zip", &zip)]), want);
    assert_eq!(sh.adds(&[]), want);
    let got = sh.adds(&[("a.zip", b"PK\x03\x04 broken")]).notes;
    assert_eq!(got.len(), 1);
    assert!(
        got[0].starts_with("a.zip could not be unpacked: "),
        "{got:?}"
    );
    sh.nothing();
}

#[test]
fn windows() {
    let sh = Bench::new();
    assert_eq!(sh.adds(&[("Foo.vst3", b"MZ")]), notes(&[TURN_ON]));
    let inside = "Foo.vst3/Contents/x86_64-win/Foo.vst3";
    assert_eq!(sh.adds(&[(inside, b"MZ")]), notes(&[TURN_ON]));
    let zip = zipped(&[("Foo.vst3/Contents/MacOS/Foo", b"x"), ("r.txt", b"x")]);
    let want = notes(&[MAC, "1 file was not recognised."]);
    assert_eq!(sh.adds(&[("f.zip", &zip)]), want);
    sh.nothing();
}

#[test]
fn plugin_with_presets() {
    let sh = Bench::new();
    let pack = targz(&[
        (so("My Synth.vst3"), b"so"),
        ("One.vital", PRESET1.as_bytes()),
        ("a.txt", b""),
        ("b.txt", b""),
        (".DS_Store", b"x"),
    ]);
    let want = ["My Synth: 1 preset added.", "2 files were not recognised."];
    assert_eq!(
        sh.adds(&[("Pack 1.5.tar.gz", &pack)]),
        did(&["My Synth"], &["Pack 1.5"], &want)
    );
    sh.want_file(sh.so("My Synth.vst3"), "so");
    sh.want_presets(&[
        "My Synth",
        "My Synth/Pack 1.5",
        "My Synth/Pack 1.5/Bass - One.vstpreset",
    ]);
    assert_eq!(sh.want_phase("user-my-synth", "restart").version, "");
    assert_eq!(sh.state().packs[0].source, "user");
    // again, with one more preset, as a folder
    let got = sh.adds(&[
        (so("Up/my synth.vst3"), b"new"),
        ("Up/One.vital", PRESET1.as_bytes()),
        ("Up/Two.vital", PRESET2.as_bytes()),
        ("Up/bad.vital", b"x"),
    ]);
    let want = [
        "my synth is already installed. Nothing changed.",
        "My Synth: 1 preset added.",
        "My Synth: 1 preset was in your library already.",
        "1 preset from Up could not be used.",
    ];
    assert_eq!(got, did(&[], &["Up"], &want));
    sh.want_file(sh.so("My Synth.vst3"), "so");
}

#[test]
fn check_fails() {
    let mut sh = Bench::new();
    let file = so("A.vst3");
    sh.looks = Arc::new(|_| Err("timeout after 20s".into()));
    let want = "A does not work on Push: timeout after 20s";
    assert_eq!(sh.adds(&[(file, b"so")]), notes(&[want]));
    sh.nothing();
    sh.looks = Arc::new(|_| Err("one\ntwo\n".into()));
    let want = "A does not work on Push: one; two";
    assert_eq!(sh.adds(&[(file, b"so")]), notes(&[want]));
}

/// Sets for a plugin that the user copied by hand, also in a folder.
#[test]
fn to_hand_copied() {
    let sh = Bench::new();
    sh.put(sh.vst3("Ours.vst3/livedevice.json"), "{}");
    sh.put(sh.so("Ours.vst3"), "x");
    let bundle = PathBuf::from(sh.vst3("yabridge/Vee.vst3"));
    sh.put(bundle.join(SO), "x");
    let bank = zipped(&[("One.vital", PRESET1.as_bytes())]);
    let deep = zipped(&[("x.txt", b"x")]);
    let inner = zipped(&[("in/deep.zip", &deep), ("Two.vital", PRESET2.as_bytes())]);
    let got = sh.adds(&[("Bank.vitalbank", &bank), ("Stuff/inner.zip", &inner)]);
    let want = ["Vee: 1 preset added.", "1 file was not recognised."];
    assert_eq!(got, did(&[], &["inner", "Bank"], &want));
    assert_eq!(*sh.checks.lock().unwrap(), std::slice::from_ref(&bundle));
    // it changed: asked again
    let later = SystemTime::now() + Duration::from_secs(3600);
    let folder = fs::File::open(&bundle).unwrap();
    folder.set_modified(later).unwrap();
    let got = sh.adds(&[("One.vital", PRESET1.as_bytes())]);
    let want = "Vee: 1 preset was in your library already.";
    assert_eq!(got, did(&[], &["One"], &[want]));
    assert_eq!(sh.checks.lock().unwrap().len(), 2);
    let (a, b) = (PRESET1.replace('1', "7"), PRESET1.replace('1', "8"));
    let got = sh.adds(&[("A.vital", a.as_bytes()), ("B.vital", b.as_bytes())]);
    let want = "Vee: 2 presets added.";
    assert_eq!(got, did(&[], &["My presets"], &[want]));
}

#[test]
fn cancel() {
    for at in [
        "Unpacking p.zip",
        "Looking at p",
        "Checking A",
        "Installing A",
        "Adding presets from p",
        "Looking at Bank",
    ] {
        let mut sh = Bench::new();
        let stop = sh.stops_at(at);
        let one = zipped(&[(so("A.vst3"), b"so"), ("One.vital", PRESET1.as_bytes())]);
        let bank = zipped(&[("Two.vital", PRESET2.as_bytes())]);
        let folder = sh.upload(&[("p.zip", &one), ("Bank.vitalbank", &bank)]);
        let done = add(sh.order(&stop), folder);
        assert_eq!(done, Err("The job was stopped.".into()), "{at}");
        sh.nothing();
    }
}

#[test]
fn outside() {
    let sh = Bench::new();
    let library = sh.top.join("library");
    for dir in [
        library.clone(),
        sh.dir("tmp"),
        sh.dir("tmp/../x"),
        PathBuf::new(),
        sh.dir("tmp/a/b"),
    ] {
        let done = add(sh.order(&Stop::default()), dir);
        want_err(done, "The uploaded files are not in the work folder: ");
        assert!(library.exists());
    }
    // a link in the upload is not followed
    let secret = sh.put(sh.top.join("secret/One.vital"), PRESET1);
    let folder = sh.upload(&[]);
    symlink(&secret, folder.join("files/One.vital")).unwrap();
    symlink(secret.parent().unwrap(), folder.join("files/folder")).unwrap();
    let done = add(sh.order(&Stop::default()), folder);
    assert_eq!(done, Ok(notes(&[UNKNOWN])));
    assert!(secret.exists());
}

#[test]
fn presets_before_plugin() {
    let sh = Bench::new();
    let one = zipped(&[("One.vital", PRESET1.as_bytes())]);
    let synth = zipped(&[(so("Syn.vst3"), b"so")]);
    let got = sh.adds(&[("A presets.zip", &one), ("B synth.zip", &synth)]);
    let want = "Syn: 1 preset added.";
    assert_eq!(got, did(&["Syn"], &["A presets"], &[want]));
}

#[test]
fn job_budget() {
    assert_eq!((LIMITS.bytes, LIMITS.files), (u64::MAX, 20_000));
    for (bytes, files, why) in [(u64::MAX, 3, "too many files"), (150, 20_000, "too big")] {
        let mut sh = Bench::new();
        (sh.limits.bytes, sh.limits.files) = (bytes, files);
        let a = zipped(&[("a.txt", &[b'a'; 50]), ("b.txt", &[b'b'; 50])]);
        assert_eq!(sh.adds(&[("1.zip", &a)]), notes(&[UNKNOWN]));
        let got = sh.adds(&[("1.zip", &a), ("2.zip", &a)]).notes;
        assert_eq!(got.len(), 2);
        assert!(got[0].starts_with("2.zip could not be unpacked: "));
        assert!(got[0].contains(why), "{got:?}");
    }
}

/// The free space of now is the limit, not a number of ours. A bomb never fills the disk.
#[test]
fn unpacks_what_the_disk_has_room_for() {
    let mut sh = Bench::new();
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (helps, told) = (sh.helps.clone(), asked.clone());
    sh.helps = Arc::new(move |args| {
        let most = args
            .iter()
            .filter_map(|a| a.to_str()?.strip_prefix("--max-bytes="));
        told.lock().unwrap().extend(most.map(String::from));
        helps(args)
    });
    let a = zipped(&[("a.txt", &[b'a'; 100])]);
    for (free, most) in [(FREE, 2_u64 << 30), (101 << 30, 100 << 30)] {
        let got = with_free(move || free, || sh.adds(&[("1.zip", &a)]).notes);
        assert_eq!(got, [UNKNOWN]);
        assert_eq!(
            asked.lock().unwrap().drain(..).collect::<Vec<_>>(),
            [most.to_string()]
        );
    }
}

#[test]
fn missing_plugin_has_name() {
    let sh = Bench::new();
    let bank = zipped(&[("One.vital", PRESET1.as_bytes())]);
    let other = "00000000000000000000000000000001";
    let mut got = sh.adds(&[
        ("a.vitalbank", &bank),
        ("b.vital", PRESET2.as_bytes()),
        ("c.h2p", b"#AM=Diva\n"),
        ("d.vstpreset", &ready_preset(SURGE)),
        ("e.vstpreset", &ready_preset(other)),
    ]);
    got.notes.sort();
    let want = [
        "These presets are for a plugin that is not installed.",
        "These presets need Diva, which is not installed.",
        "These presets need Surge XT, which is not installed.",
        "These presets need Vital, which is not installed.",
    ];
    assert_eq!(got, notes(&want));
}

#[test]
fn failed_check_once_per_job() {
    let mut sh = Bench::new();
    sh.put(sh.so("A.vst3"), "x");
    sh.put(sh.so("B.vst3"), "x");
    let stop = Stop::default();
    let (ends, asked) = (stop.clone(), Arc::new(AtomicU32::new(0)));
    let count = asked.clone();
    sh.looks = Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        ends.stop(); // the first job has another one
        Err("timeout".into())
    });
    sh.adds(&[
        ("a.vital", PRESET1.as_bytes()),
        ("b.vstpreset", &ready_preset(SURGE)),
    ]);
    assert_eq!(asked.swap(0, Ordering::Relaxed), 2);
    // a new job asks again
    sh.adds(&[("a.vital", PRESET1.as_bytes())]);
    assert_eq!(asked.swap(0, Ordering::Relaxed), 2);
    // stopped between bundles
    let count = asked.clone();
    let (stop, ends) = {
        let stop = Stop::default();
        (stop.clone(), stop)
    };
    sh.looks = Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        ends.stop();
        Err("timeout".into())
    });
    let folder = sh.upload(&[("a.vital", PRESET1.as_bytes())]);
    let done = add(sh.order(&stop), folder);
    assert_eq!(done, Err("The job was stopped.".into()));
    assert_eq!(asked.load(Ordering::Relaxed), 1);
}

#[test]
fn takes_back_removal() {
    let sh = Bench::new();
    let file = so("Syn.vst3");
    sh.adds(&[(file, b"s")]);
    for phase in ["restart", "ready"] {
        sh.want_phase("user-syn", phase);
        assert_eq!(sh.mark_remove("user-syn"), Ok(true));
        let got = sh.adds(&[(file, b"s")]);
        assert_eq!(got, notes(&["Syn stays installed."]));
        assert_eq!(sh.want_phase("user-syn", phase).was, "");
        sh.restarted();
        sh.want_file(sh.so("Syn.vst3"), "s");
    }
}

/// A stop after a removal was taken back: it is to be removed again.
#[test]
fn a_stopped_job_keeps_the_removal() {
    let mut sh = Bench::new();
    let zip = zipped(&[(so("A.vst3"), b"so"), ("One.vital", PRESET1.as_bytes())]);
    sh.adds(&[(so("A.vst3"), b"so")]);
    assert_eq!(sh.mark_remove("user-a"), Ok(true));
    let stop = sh.stops_at("Adding presets from p");
    let done = add(sh.order(&stop), sh.upload(&[("p.zip", &zip)]));
    assert_eq!(done, Err("The job was stopped.".into()));
    assert_eq!(sh.want_phase("user-a", "removing").was, "restart");
}

#[test]
fn library_read_once_per_job() {
    let mut sh = Bench::new();
    let file = so("Vital.vst3");
    sh.adds(&[(file, b"s")]);
    let reads = Arc::new(AtomicU32::new(0));
    let count = reads.clone();
    sh.helps = Arc::new(move |args| {
        if args[0] == "digests" {
            count.fetch_add(1, Ordering::Relaxed);
        }
        tries(args)
    });
    let one = zipped(&[("One.vital", PRESET1.as_bytes())]);
    let both = zipped(&[
        ("Two.vital", PRESET2.as_bytes()),
        ("One.vital", PRESET1.as_bytes()),
    ]);
    let banks: Files = &[
        ("A.vitalbank", &one),
        ("B.vitalbank", &one),
        ("C.vitalbank", &both),
    ];
    assert_eq!(sh.adds(banks).packs, ["A", "B", "C"]);
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    let set = |name: &str| {
        let state = sh.state();
        let p = &state.packs[state.pack("Vital", name).unwrap()];
        (p.same, p.files.len())
    };
    assert_eq!([set("B"), set("C")], [(1, 0), (1, 1)]);
    sh.remove_set("A");
    assert_eq!(set("B"), (0, 1)); // it has the file now
    // the next job looks again
    sh.adds(&[("D.vitalbank", &one)]);
    assert_eq!(reads.load(Ordering::Relaxed), 2);
}

/// What a helper says is not trusted.
#[test]
fn bad_helper_output() {
    let mut sh = Bench::new();
    let elsewhere = sh.put(sh.top.join("else/A.vst3/a"), "x");
    let bundle = elsewhere.parent().unwrap().to_str().unwrap().to_owned();
    for path in [bundle, "/etc".into(), "../A.vst3".into()] {
        sh.helps = Arc::new(move |args| {
            let said = format!(r#"{{"bundles": [{{"path": {path:?}, "system": "linux"}}]}}"#);
            (args[0] == "scan").then(|| Ok(said.into_bytes()))
        });
        let want = "a could not be read: bad helper output";
        assert_eq!(sh.adds(&[("a.txt", b"x")]), notes(&[want]));
    }
    for said in ["x", "[]", r#"{"presets": -1}"#, r#"{"bundles": 1}"#] {
        sh.helps = Arc::new(move |_| Some(Ok(said.into())));
        let got = sh.adds(&[("a.txt", b"x")]).notes;
        assert!(got[0].starts_with("a could not be read: bad helper output: "));
    }
    assert!(elsewhere.exists());
    sh.nothing();
}

#[test]
fn stems() {
    for (name, want) in [
        ("a.zip", "a"),
        ("a.tar.gz", "a"),
        ("a.TAR.xz", "a"),
        ("a 1.5", "a 1"),
        ("a", "a"),
        (".tar.gz", ""),
        ("Ä.vst3", "Ä"),
    ] {
        assert_eq!(stem(name), want, "{name}");
    }
}
