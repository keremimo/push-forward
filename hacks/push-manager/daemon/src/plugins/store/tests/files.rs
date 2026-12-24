//! Other things where our files should be, the lock of the owner, and an error in the last step.

use super::packs::fifo;
use super::*;
use rustix::fs::{CWD, FileType, Mode, makedev, mknodat};
use std::process::{Command, Stdio};

/// Puts something odd at a path.
type Put<'a> = &'a dyn Fn(&Path);

fn odd(f: impl Fn(&str, Put)) {
    // FIFO, folder and link always. A device only where root may make one
    f("pipe", &|at| fifo(at.into()));
    f("folder", &|at| fs::create_dir(at).unwrap());
    f("link", &|at| symlink("/etc/passwd", at).unwrap());
    let probe = Temp::new();
    let device = |at: &Path| {
        mknodat(
            CWD,
            at,
            FileType::CharacterDevice,
            Mode::RUSR,
            makedev(1, 5),
        ) // /dev/zero
    };
    if device(&probe.0.join("x")).is_ok() {
        f("device", &|at| device(at).unwrap());
    }
}

/// All of these at once: none waits.
fn quick(f: impl FnOnce()) {
    let start = Instant::now();
    f();
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn no_state_file() {
    odd(|what, put| {
        let sh = Shop::new();
        put(&sh.dir("state.json"));
        quick(|| {
            want_err(sh.load(), "state.json is not a plain file");
            want_err(sh.mark_remove("vital"), "state.json is not a plain file");
            assert_ne!(sh.clean_up().error, "", "{what}");
        });
    });
}

#[test]
fn no_file_to_write_to() {
    odd(|what, put| {
        let sh = Shop::new();
        put(&sh.dir("state.json.tmp"));
        quick(|| match what {
            "folder" => want_err(sh.try_add("Vital", "P", &["A"]), "state.json.tmp"),
            _ => _ = sh.add("Vital", "P", &["A"]), // what is no folder is of a cut
        });
        assert!(fs::metadata("/etc/passwd").unwrap().len() > 20);
    });
}

#[test]
fn no_bundle_and_no_preset() {
    odd(|what, put| {
        let sh = Shop::new();
        sh.install();
        sh.restarted();
        // in place of a preset: the user's now
        let preset = sh.preset("Vital/Factory").join(ONE);
        fs::remove_file(&preset).unwrap();
        put(&preset);
        // in a bundle, and in its place
        fs::remove_file(sh.so("Vital.vst3")).unwrap();
        put(&sh.so("Vital.vst3"));
        sh.remove(sh.vst3("Vital FX.vst3"));
        put(sh.vst3("Vital FX.vst3").as_ref());
        let p = sh.want_phase("vital", READY);
        quick(|| {
            assert_eq!(sh.remove_pack("Vital", "Factory"), Ok(Some(1)), "{what}");
            assert_eq!(sh.intact(&p, &recipe(), true), None);
            sh.mark_remove("vital").unwrap();
            assert_eq!(sh.restarted().notes.len(), 2);
        });
        assert!(exists(&preset) && exists(sh.so("Vital.vst3")));
        assert!(exists(sh.vst3("Vital FX.vst3")));
        sh.want_phase("vital", "");
    });
}

fn exists(path: impl AsRef<Path>) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[test]
fn no_folders() {
    odd(|what, put| {
        for name in ["tmp", "staged", "replaced"] {
            let sh = Shop::new();
            sh.put(sh.so("Vital.vst3"), "by hand");
            sh.install_bare("1", LONE);
            let _ = fs::remove_dir_all(sh.dir(name));
            put(&sh.dir(name));
            quick(|| _ = sh.restart());
            quick(|| _ = sh.clean_up());
            if what != "folder" {
                assert!(!sh.dir(name).is_dir());
            }
            let all = [sh.so("Vital.vst3"), sh.dir("replaced/Vital.vst3").join(SO)];
            let mine = |at: &PathBuf| fs::read_to_string(at).is_ok_and(|data| data == "by hand");
            assert!(all.iter().any(mine), "{what} at {name}");
        }
    });
}

#[test]
fn a_bad_owner_lock() {
    odd(|what, put| {
        let sh = Shop::new();
        let paths = Paths {
            dir: sh.top.join("other/p"),
            ..sh.paths()
        };
        fs::create_dir_all(&paths.dir).unwrap();
        put(&paths.dir.join("owner.lock"));
        quick(|| {
            let done = Store::open(&paths, Vec::new(), &sh.link, no_sync());
            let e = done.err().expect(what).to_string();
            assert!(e.contains("owner.lock: not a plain file"), "{e}");
        });
    });
}

/// Another process holds it, and is killed.
#[test]
fn a_killed_owner_frees_the_lock() {
    let mut sh = Shop::new();
    sh.store = None;
    let mut holder = Command::new("flock")
        .arg("--no-fork")
        .arg(sh.dir("owner.lock"))
        .args(["sh", "-c", "echo has it; exec sleep 100"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = [0; 6];
    io::Read::read_exact(holder.stdout.as_mut().unwrap(), &mut said).unwrap();
    let (paths, link) = (sh.paths(), sh.link.clone());
    let second = std::thread::spawn(move || {
        Store::open(&paths, Vec::new(), &link, no_sync()).map(|_| Instant::now())
    });
    sleep(Duration::from_millis(200));
    assert!(!second.is_finished());
    // no word to it: the kernel gives the lock back
    holder.kill().unwrap();
    holder.wait().unwrap();
    let got = second.join().unwrap();
    assert!(got.unwrap().elapsed() < Duration::from_secs(2));
}

#[test]
fn a_second_store_waits() {
    let sh = Shop::new();
    let open = |link: &Link| {
        let (paths, link) = (sh.paths(), link.clone());
        std::thread::spawn(move || {
            let done = Store::open(&paths, Vec::new(), &link, no_sync());
            done.map(drop).map_err(|e| e.to_string())
        })
    };
    let second = open(&sh.link);
    // the link of this one closes: it does not wait for ever
    let part = crate::tests::part::Part::new();
    let third = open(&part.app.link);
    sleep(Duration::from_millis(100));
    assert!(!second.is_finished() && !third.is_finished());
    part.end();
    want_err(third.join().unwrap(), "Push Manager has ended");
    assert!(!second.is_finished());
    drop(sh.store.as_ref().unwrap().clone()); // not the last one
    assert!(!second.is_finished());
    let _folder = sh.folder.clone();
    drop(sh);
    assert_eq!(second.join().unwrap(), Ok(()));
}

/// F50: only the last sync fails. The file is there, so it is no error.
#[test]
fn a_save_that_fails_at_its_end() {
    let sh = Shop::new();
    sh.install();
    let (_, steps) = cut::steps(|| sh.mark_remove("vital"));
    let want = [
        "write state.json.tmp",
        "sync state.json.tmp",
        "rename over state.json.tmp",
        "sync .",
    ];
    assert_eq!(steps, want);
    let sh = Shop::new();
    sh.install();
    let (done, _) = cut::at(How::Fail, 4, || sh.mark_remove("vital"));
    assert_eq!(done, Some(Ok(true)));
    sh.want_phase("vital", REMOVING);
    for n in 1..4 {
        let sh = Shop::new();
        sh.install();
        let (done, _) = cut::at(How::Fail, n, || sh.mark_remove("vital"));
        assert_eq!(done, Some(Err("no luck".into())));
        sh.want_phase("vital", RESTART);
        assert!(!sh.dir("state.json.tmp").exists());
    }
}
