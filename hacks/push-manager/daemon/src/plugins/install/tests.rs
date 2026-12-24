use super::super::bundles::exists;
use super::super::disk::cut;
use super::super::job::tests::{
    Bench, Looks, PRESET1, PRESET2, classes, did, notes, quick, sum, zipped,
};
use super::super::packs::clean_name;
use super::super::state::{REMOVING, RESTART, STAGED};
use super::super::store::tests::shop::{SO, SURGE, VITAL, hash_at, want_err};
use super::*;
use crate::run::Stop;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const FREE: u64 = 3 << 30;
const ALREADY: &str = "Vital is already installed.";

impl Bench {
    fn try_install(&self, r: &Recipe) -> Result<Did, String> {
        install(self.order(&Stop::default()), r)
    }

    #[track_caller]
    fn installs(&self, r: &Recipe) -> Did {
        self.try_install(r).unwrap()
    }

    /// Installs, and at the last download calls `f`, then stops.
    #[track_caller]
    fn cancel_at(&mut self, f: impl Fn() + Send + Sync + 'static) {
        let stop = Stop::default();
        let ends = stop.clone();
        self.on = Arc::new(move |step| {
            if step == "Downloading presets from muted.io" {
                f();
                ends.stop();
            }
        });
        let done = install(self.order(&stop), &self.recipe());
        assert_eq!(done, Err("The job was stopped.".into()));
    }
}

#[test]
fn install_new() {
    let mut sh = Bench::new();
    let steps = Arc::new(Mutex::new(Vec::new()));
    let say = steps.clone();
    sh.on = Arc::new(move |step| say.lock().unwrap().push(step.to_owned()));
    let r = sh.recipe();
    assert_eq!(
        sh.installs(&r),
        did(&["Vital"], &["Factory", "muted.io"], &[])
    );
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_file(sh.so("Vital FX.vst3"), "fx");
    sh.want_presets(&[
        "Vital",
        "Vital/Factory",
        "Vital/Factory/Bass - One.vstpreset",
        "Vital/muted.io",
        "Vital/muted.io/Pad - Two.vstpreset",
    ]);
    sh.clean();
    let p = sh.want_phase("vital", RESTART);
    assert_eq!((sh.state().plugins.len(), &p.version[..]), (1, "1"));
    sh.want_bundles(&p, &["Vital.vst3", "Vital FX.vst3"]);
    for p in sh.state().packs {
        assert_eq!((&p.source[..], &p.class_id[..]), ("recipe", VITAL));
    }
    for bundle in sh.checks.lock().unwrap().iter() {
        let jobs = sh.dir("tmp/job-");
        assert!(bundle.to_str().unwrap().starts_with(jobs.to_str().unwrap()));
    }
    let steps = steps.lock().unwrap().clone();
    assert_eq!(steps[0], "Downloading Vital");
    assert!(steps.iter().any(|step| step == "Checking Vital"));

    // again: no download
    let hits = sh.hits.load(Ordering::Relaxed);
    assert_eq!(sh.installs(&r), notes(&[ALREADY]));
    assert_eq!(sh.hits.load(Ordering::Relaxed), hits);
    // one set is gone: only that one
    sh.remove_set("Factory");
    let checks = sh.checks.lock().unwrap().len();
    assert_eq!(sh.installs(&r), did(&[], &["Factory"], &[]));
    assert_eq!(sh.checks.lock().unwrap().len(), checks);
    assert_eq!(sh.want_phase("vital", RESTART).removed_packs, [""; 0]);
    // marked for removal: taken back
    assert_eq!(sh.mark_remove("vital"), Ok(true));
    sh.want_phase("vital", REMOVING);
    sh.installs(&r);
    assert_eq!(sh.want_phase("vital", RESTART).was, "");
}

#[test]
fn wrong_hash() {
    let sh = Bench::new();
    let mut r = sh.recipe();
    r.package.sha256 = sum(b"");
    assert_eq!(
        sh.try_install(&r).unwrap_err(),
        "Vital could not be downloaded: the file is not the one we tested (wrong SHA-256)"
    );
    sh.nothing();

    let mut r = sh.recipe();
    r.presets[1].sha256 = sum(b"");
    let note = "The presets from muted.io could not be downloaded: the file is not the one we tested (wrong SHA-256)";
    assert_eq!(sh.installs(&r), did(&["Vital"], &["Factory"], &[note]));
    sh.clean();
    sh.want_file(sh.so("Vital.vst3"), "one");
}

/// Go refuses or fails: its words are on the page.
#[test]
fn fetch_refuses() {
    let mut sh = Bench::new();
    for why in [
        "the file changed: it has 2 bytes, not 3",
        "the server answered 404 Not Found",
        "the address is not https",
        "too many redirects",
        "no data came for too long",
    ] {
        sh.opens = Some(Arc::new(move |_, _| Err(io::Error::other(why))));
        let e = sh.try_install(&sh.recipe()).unwrap_err();
        assert_eq!(e, format!("Vital could not be downloaded: {why}"));
        sh.nothing();
    }
}

#[test]
fn check_fails() {
    let mut sh = Bench::new();
    let r = sh.recipe();
    let glibc = |bundle: &Path| match bundle.ends_with("Vital FX.vst3") {
        // the second one: the first is not placed either
        true => Err("needs GLIBC_2.38".into()),
        false => Ok(classes(&[VITAL])),
    };
    sh.looks = Arc::new(glibc);
    let e = sh.try_install(&r).unwrap_err();
    assert_eq!(e, "Vital does not work on Push: needs GLIBC_2.38");
    sh.nothing();
    sh.looks = Arc::new(|_| Ok(classes(&[SURGE])));
    let e = sh.try_install(&r).unwrap_err();
    assert_eq!(e, "The package of Vital holds another plugin.");
    sh.nothing();
    sh.looks = Arc::new(|_| Ok(classes(&[])));
    let e = sh.try_install(&r).unwrap_err();
    assert_eq!(e, "Vital does not work on Push: no plugin inside");
    sh.nothing();
    sh.looks = Arc::new(|_| Ok(classes(&[VITAL])));
    let mut r = r;
    r.package.bundles.push("lib/No.vst3".into());
    let e = sh.try_install(&r).unwrap_err();
    assert_eq!(e, "The package of Vital does not hold No.vst3.");
    sh.nothing();
}

/// Alone it loads, through our link not: it goes in without.
#[test]
fn check_fails_with_the_link() {
    let mut sh = Bench::new();
    let r = sh.recipe();
    sh.put(sh.dir("plugin-link.so"), "link");
    let looks = |good: bool| -> Looks {
        Arc::new(move |bundle: &Path| {
            let own = std::fs::read_to_string(bundle.join(SO)).unwrap();
            match own == "link" && !good {
                true => Err("needs more".into()),
                false => Ok(classes(&[VITAL])),
            }
        })
    };
    sh.looks = looks(false);
    let got = sh.installs(&r);
    let note =
        "Vital does not work with Edit live, so that is off. Its window does not change your Set.";
    assert_eq!(got.notes, [note]);
    assert_eq!(sh.checks.lock().unwrap().len(), 4); // two bundles, each alone and with it
    sh.restarted();
    sh.want_file(sh.so("Vital.vst3"), "one");
    let on = |sh: &Bench| sh.links().unwrap().iter().filter(|l| l.on).count();
    assert_eq!(on(&sh), 0);

    let mut sh = Bench::new();
    let mut r = sh.recipe();
    sh.put(sh.dir("plugin-link.so"), "link");
    sh.looks = looks(false);
    // the install fails after the check: off is taken back
    r.package.class_ids = vec![SURGE.into()];
    sh.try_install(&r).unwrap_err();
    let list = std::fs::read_to_string(sh.dir("links.json")).unwrap();
    assert_eq!(list, r#"{"off":[],"on":[],"asked":[]}"#);
    r.package.class_ids = vec![VITAL.into()];
    sh.looks = looks(true);
    assert_eq!(sh.installs(&r).notes, [""; 0]);
    sh.restarted();
    sh.want_file(sh.so("Vital.vst3"), "link");
}

#[test]
fn take_over() {
    let sh = Bench::new();
    let mut r = sh.recipe();
    sh.put(sh.so("Vital.vst3"), "by hand");
    let got = sh.installs(&r);
    assert_eq!((got.packs.len(), got.notes.len()), (2, 0));
    sh.want_file(sh.so("Vital.vst3"), "by hand");
    sh.want_file(sh.staged_so("Vital.vst3"), "one");
    sh.want_file(sh.staged_so("Vital FX.vst3"), "fx");
    let p = sh.want_phase("vital", STAGED);
    assert!(p.bundles.len() == 2 && p.bundles.contains_key(&sh.in_staged("Vital.vst3")));
    assert_eq!(sh.installs(&r), notes(&[ALREADY]));
    // a new version while the first one waits
    r.package.version = "2".into();
    sh.installs(&r);
    assert_eq!(sh.want_phase("vital", STAGED).version, "2");
    assert_eq!(sh.state().plugins.len(), 1);
    sh.want_file(sh.staged_so("Vital.vst3"), "one");
    sh.clean();
    sh.cleaned();
    assert_eq!(sh.state().plugins.len(), 1);
}

#[test]
fn update_and_repair() {
    let sh = Bench::new();
    let r = sh.recipe();
    sh.installs(&r);
    sh.put(sh.so("Vital.vst3"), "changed");
    sh.installs(&r);
    // the old ones stay ours until the swap
    assert_eq!(sh.want_phase("vital", STAGED).bundles.len(), 4);
    sh.want_file(sh.so("Vital.vst3"), "changed");
    sh.want_file(sh.staged_so("Vital.vst3"), "one");
}

/// A plugin added by hand gets a recipe: one entry, not two.
#[test]
fn recipe_after_add() {
    let sh = Bench::new();
    sh.put(sh.so("Vital.vst3"), "mine");
    let (path, hash) = (
        sh.vst3("Vital.vst3"),
        hash_at(sh.vst3("Vital.vst3")).unwrap(),
    );
    sh.write(&State {
        plugins: vec![Plugin {
            id: "user-vital".into(),
            name: "Vital".into(),
            phase: "ready".into(),
            bundles: [(path.clone(), hash.clone())].into(),
            classes: [(VITAL.into(), "Vital.vst3".into())].into(),
            ..Plugin::default()
        }],
        ..State::default()
    });
    sh.installs(&sh.recipe());
    let p = sh.want_phase("vital", STAGED);
    assert_eq!(sh.state().plugins.len(), 1);
    assert_eq!((p.bundles.len(), &p.bundles[&path]), (3, &hash));
}

#[test]
fn place_fails() {
    let sh = Bench::new();
    let block = sh.dir("state.json.tmp"); // the state cannot be saved
    fs::create_dir_all(&block).unwrap();
    let e = sh.try_install(&sh.recipe());
    want_err(e, "Vital could not be installed: ");
    fs::remove_dir(block).unwrap();
    sh.nothing();
}

#[test]
fn no_room() {
    let sh = Bench::new();
    let e = cut::with_free(|| FREE - 1, || sh.try_install(&sh.recipe()));
    want_err(
        e,
        "Push cannot do this now: there is not enough free space, 3 GB are needed",
    );
    sh.nothing();
}

#[test]
fn cancel() {
    for at in [
        "Downloading Vital",
        "Unpacking Vital",
        "Checking Vital",
        "Installing Vital",
        "Adding presets from Factory",
        "Downloading presets from muted.io",
        "Adding presets from muted.io",
    ] {
        let mut sh = Bench::new();
        let stop = sh.stops_at(at);
        let done = install(sh.order(&stop), &sh.recipe());
        assert_eq!(done, Err("The job was stopped.".into()), "{at}");
        sh.nothing();
    }
}

/// Stops `job` at each thing that it does: steps on the disk, helpers, looks, downloads. It is either
/// done, or all is taken back. Gives how many of both.
fn stop_everywhere(job: impl Fn(&Bench, &Stop) -> Result<Did, String>) -> (usize, usize) {
    let (mut done, mut stopped) = (0, 0);
    for at in 1.. {
        let mut sh = Bench::new();
        let stop = Stop::default();
        let count = Arc::new(AtomicUsize::new(0));
        let tick = {
            let (stop, count) = (stop.clone(), count.clone());
            move || {
                if count.fetch_add(1, Ordering::Relaxed) + 1 == at {
                    stop.stop();
                }
            }
        };
        let (t1, t2, t3) = (tick.clone(), tick.clone(), tick.clone());
        sh.helps = Arc::new(move |args| {
            t1();
            let said = quick(args);
            t1(); // and at its end
            said
        });
        sh.looks = Arc::new(move |_| {
            t2();
            Ok(classes(&[VITAL]))
        });
        sh.on = Arc::new(move |_| t3());
        match cut::with(move |_| tick(), || job(&sh, &stop)) {
            Ok(did) => {
                assert_eq!((did.plugins.len(), did.packs.is_empty()), (1, false));
                assert_eq!(
                    did.notes.iter().filter(|n| n.contains("stopped")).count(),
                    0
                );
                assert_eq!(sh.state().packs.len(), did.packs.len());
                assert!(exists(sh.so("Vital.vst3")), "{at}");
                sh.clean();
                done += 1;
            }
            Err(e) => {
                assert_eq!(e, "The job was stopped.", "at {at}");
                sh.nothing();
                stopped += 1;
            }
        }
        if count.load(Ordering::Relaxed) < at {
            break;
        }
    }
    (done, stopped)
}

#[test]
fn cancel_at_each_step_of_an_install() {
    let (done, stopped) = stop_everywhere(|sh, stop| install(sh.order(stop), &sh.recipe()));
    assert!(stopped > 50 && (1..10).contains(&done), "{done} {stopped}");
}

#[test]
fn cancel_at_each_step_of_an_add() {
    let (done, stopped) = stop_everywhere(|sh, stop| {
        let (folder, _) = super::super::add::new_upload(sh)?;
        sh.put(folder.join("files/a.zip"), "PK\x03\x04");
        super::super::add::add(sh.order(stop), folder)
    });
    assert!(stopped > 30 && (1..10).contains(&done), "{done} {stopped}");
}

/// In the middle of a download that hangs.
#[test]
fn cancel_a_download() {
    struct Hangs(bool, Stop);
    impl Read for Hangs {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            if !std::mem::replace(&mut self.0, true) {
                into[..2].copy_from_slice(b"PK");
                return Ok(2);
            }
            while !self.1.stopped() {
                thread::sleep(Duration::from_millis(5));
            }
            Err(io::Error::other("stopped"))
        }
    }
    let mut sh = Bench::new();
    sh.opens = Some(Arc::new(|_, stop| Ok(Box::new(Hangs(false, stop.clone())))));
    let stop = Stop::default();
    let ends = stop.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        ends.stop();
    });
    let start = Instant::now();
    let done = install(sh.order(&stop), &sh.recipe());
    assert_eq!(done, Err("The job was stopped.".into()));
    assert!(start.elapsed() < Duration::from_secs(1));
    sh.nothing();
}

#[test]
fn undo_keeps_users_bundle() {
    let mut sh = Bench::new();
    let mine = sh.so("Vital.vst3");
    let put = mine.clone();
    sh.cancel_at(move || fs::write(&put, "user's own").unwrap());
    sh.clean();
    sh.want_file(&mine, "user's own");
    assert!(!exists(sh.vst3("Vital FX.vst3")));
    assert_eq!(sh.state(), State::default());
    // an old entry for that path does not come back: the bundle is not ours
    let mut sh = Bench::new();
    let mine = sh.so("Vital.vst3");
    sh.write(&State {
        plugins: vec![Plugin {
            id: "vital".into(),
            name: "Vital".into(),
            phase: "ready".into(),
            version: "0".into(),
            bundles: [(sh.vst3("Vital.vst3"), "gone".into())].into(),
            classes: [(VITAL.into(), "Vital.vst3".into())].into(),
            ..Plugin::default()
        }],
        ..State::default()
    });
    let put = mine.clone();
    sh.cancel_at(move || fs::write(&put, "user's own").unwrap());
    sh.want_file(&mine, "user's own");
    assert_eq!(sh.state().plugins, []);
}

#[test]
fn undo_bundle_gone() {
    let mut sh = Bench::new();
    let bundle = sh.vst3("Vital.vst3");
    sh.cancel_at(move || fs::remove_dir_all(&bundle).unwrap());
    sh.nothing();
}

#[test]
fn room_shrinks() {
    for (at, want) in [
        "Push cannot do this now: ",
        "Vital could not be unpacked: ",
        "Vital could not be installed: ",
        "The presets from Factory could not be added: ",
        "The presets from Factory could not be added: ",
        "Vital has the new presets in Live, but not in the browser of its own window: ",
        "The presets from muted.io could not be unpacked: ",
        "The presets from muted.io could not be added: ",
        "The presets from muted.io could not be added: ",
    ]
    .into_iter()
    .enumerate()
    {
        let sh = Bench::new();
        let mut calls = 0;
        let free = move || {
            calls += 1;
            if calls > at { FREE - 1 } else { FREE }
        };
        let done = cut::with_free(free, || sh.try_install(&sh.recipe()));
        let full = |text: &str| {
            assert!(text.starts_with(want), "{at}: {text}");
            assert!(text.contains("3 GB are needed"), "{at}: {text}");
        };
        if at < 3 {
            full(&done.unwrap_err());
            sh.nothing();
            continue;
        }
        let done = done.unwrap();
        assert_eq!((done.plugins.len(), done.packs.len()), (1, at / 5), "{at}");
        full(&done.notes[0]);
    }
}

#[test]
fn unpack_failure_says_so() {
    let sh = Bench::new();
    let mut r = sh.recipe();
    let (url, sha256, size) = sh.serve("https://b.example/bad.zip", b"not a zip".to_vec());
    let set = &mut r.presets[1];
    (set.url, set.sha256, set.size) = (url.clone(), sha256.clone(), size);
    let got = sh.installs(&r);
    assert_eq!(got.notes.len(), 1);
    assert!(got.notes[0].starts_with("The presets from muted.io could not be unpacked: "));
    let sh = Bench::new();
    let mut r = sh.recipe();
    sh.serve("https://b.example/bad.zip", b"not a zip".to_vec());
    (r.package.url, r.package.sha256, r.package.size) = (url, sha256, size);
    want_err(sh.try_install(&r), "Vital could not be unpacked: ");
    sh.nothing();
}

#[test]
fn messages_are_one_line() {
    let sh = Bench::new();
    // saving fails, and again when it is taken back
    fs::create_dir_all(sh.dir("state.json.tmp")).unwrap();
    let e = sh.try_install(&sh.recipe()).unwrap_err();
    assert!(e.contains("; ") && !e.contains('\n'), "{e}");
}

#[test]
fn user_id() {
    let state = State {
        plugins: vec![Plugin {
            id: "user-a-b".into(),
            ..Plugin::default()
        }],
        ..State::default()
    };
    assert_eq!(state.user_id("A+B"), "user-a-b-2");
    assert_eq!(state.user_id("Örnek 2"), "user--rnek-2");
}

/// The list that Go sends.
#[test]
fn recipes_valid() {
    let all: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../../../src/plugins/recipes.json")).unwrap();
    let all = Recipe::all(&all).unwrap();
    assert_eq!(all.len(), 3);
    let https = |url: &str| url.starts_with("https://");
    let hash = |text: &str| text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    for r in &all {
        assert!(
            !r.id.starts_with("user-")
                && ["synth", "effect"].contains(&&*r.kind)
                && https(&r.homepage)
        );
        assert!(https(&r.package.url) && hash(&r.package.sha256) && r.package.size > 0);
        for b in &r.package.bundles {
            assert!(super::super::bundles::is_bundle(b) && !b.contains(['*', '?']));
        }
        // presets go to the folder with this name. A Windows plugin has the name that its installer gives it
        assert_eq!(r.name, clean_name(r.name.as_ref()));
        let first = super::super::bundles::bundle_name(&r.package.bundles[0]);
        assert!(r.package.is_windows() || first == r.name);
        let mut names = BTreeMap::new();
        for set in &r.presets {
            assert!(names.insert(&set.name, ()).is_none() && !set.from.is_empty());
            assert!(set.url.is_empty() || https(&set.url) && hash(&set.sha256) && set.size > 0);
        }
    }
}

/// The second set has a preset of the first one: the job knows what it added, and reads the User
/// Library once.
#[test]
fn library_read_once_per_job() {
    let mut sh = Bench::new();
    let reads = Arc::new(AtomicU32::new(0));
    let count = reads.clone();
    sh.helps = Arc::new(move |args| {
        if args[0] == "digests" {
            count.fetch_add(1, Ordering::Relaxed);
        }
        super::super::job::tests::tries(args)
    });
    let mut r = sh.recipe();
    let both = zipped(&[
        ("a.vital", PRESET1.as_bytes()),
        ("b.vital", PRESET2.as_bytes()),
    ]);
    let (url, sha256, size) = sh.serve("https://b.example/both.zip", both);
    let set = &mut r.presets[1];
    (set.url, set.sha256, set.size, set.from) = (url, sha256, size, "**".into());
    let got = sh.installs(&r);
    assert_eq!(got.notes, ["Vital: 1 preset was in your library already."]);
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    let muted = &sh.state().packs[1];
    assert_eq!((muted.same, muted.files.len()), (1, 1));
}
