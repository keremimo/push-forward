use super::super::tests::{GUARDS, NEW, OLD, World};
use super::super::{finish, sign};
use super::*;
use crate::update::Machine;
use serde_json::{Value, json};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

const GUARD: &str = swap::GUARD;
const WATCH: &str = swap::WATCH;

fn mode(w: &World, path: &str) -> u32 {
    fs::metadata(w.dest(path)).unwrap().mode() & 0o777
}

fn chmod(w: &World, path: &str, mode: u32) {
    fs::set_permissions(w.dest(path), fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn all_files_go_in_and_back() {
    let mut w = World::new(OLD);
    chmod(&w, GUARD, 0o700);
    chmod(&w, swap::KNOWN_OS, 0o600);
    chmod(&w, swap::MANAGER, 0o600);
    let release = w.add(NEW, NEW, &["release"]);
    let phases = std::cell::RefCell::new(Vec::new());
    let told = |s: ApplyState| phases.borrow_mut().push(s.phase);
    let (_end, pending) = run(&w.setup(), Some(&w.checker()), &release, &told).unwrap();
    assert_eq!(
        *phases.borrow(),
        ["downloading", "verifying", "installing", "restarting"]
    );
    w.all("new", &[]);
    for (path, want) in START {
        assert_eq!(mode(&w, path), want, "{path}");
    }
    assert_eq!(mode(&w, swap::MANAGER), 0o711);
    let prev = swap::beside(&w.dest(swap::MANAGER), ".prev");
    assert_eq!(
        fs::read_to_string(&prev).unwrap(),
        "old push-manager/push-manager"
    );
    assert_eq!(*w.fake.started.lock().unwrap(), [prev]);
    assert!(!w.dir().join(STAGING).exists());

    assert_eq!(Pending::load(&w.dir()).unwrap(), pending);
    assert_eq!((&*pending.target, &*pending.from), (NEW, OLD));
    assert!(pending.manager && pending.catalog && pending.hook && !pending.script);
    let order: Vec<_> = pending.swapped.iter().map(|s| s.dest.clone()).collect();
    assert_eq!(order, swap::ORDER.map(|p| w.dest(p)));
    let text = fs::read_to_string(w.dir().join(swap::PENDING)).unwrap();
    let all: Value = serde_json::from_str(&text).unwrap();
    let keys: Vec<_> = all
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "target",
            "from",
            "started_at",
            "helper_pid",
            "manager_changed",
            "catalog_changed",
            "hook_changed",
            "script_changed",
            "swapped",
            "dirs"
        ]
    );

    for _ in 0..2 {
        swap::restore(&pending).unwrap(); // the second time: as after a cut
        w.all("old", &[]);
    }
    assert_eq!((mode(&w, GUARD), mode(&w, swap::KNOWN_OS)), (0o700, 0o600));
}

#[test]
fn only_what_differs_goes_in() {
    let mut w = World::new(OLD);
    w.files
        .insert(swap::HOOK.into(), format!("old {}", swap::HOOK).into());
    fs::remove_dir_all(w.dest(swap::CATALOG).parent().unwrap()).unwrap(); // not installed
    let release = w.add(NEW, NEW, &["release"]);
    let (_end, pending) = w.run(&release).unwrap();
    assert!(!pending.hook && !pending.catalog && pending.swapped.len() == 4);
    assert!(!w.dest(swap::CATALOG).parent().unwrap().exists());
    assert!(!swap::beside(&w.dest(swap::HOOK), ".prev").exists());

    // the same files in all: nothing to do, and no helper
    let mut w = World::new(OLD);
    for path in swap::ORDER {
        fs::write(w.dest(path), &w.files[path]).unwrap();
    }
    let release = w.add(NEW, NEW, &["release"]);
    let error = w.run(&release).unwrap_err();
    assert_eq!(
        error,
        format!("every file is already the one in {NEW}: nothing to install")
    );
    assert!(w.fake.started.lock().unwrap().is_empty());

    // a release from before the start check
    let mut w = World::new(OLD);
    GUARDS.iter().for_each(|p| _ = w.files.remove(*p));
    let release = w.add(NEW, NEW, &["release"]);
    w.run(&release).unwrap();
    assert_eq!(
        (w.state(GUARD), w.state(swap::MANAGER)),
        ("old".into(), "new".into())
    );
}

/// What a bad release says, and that it changes nothing.
#[test]
fn bad_releases_leave_all_as_it_is() {
    type Change = fn(&mut World, &mut Value);
    fn entry(m: &mut Value, path: &str) {
        let files = m["files"].as_array_mut().unwrap();
        files.push(json!({ "path": path, "sha256": "b".repeat(64), "size": 1 }));
    }
    fn says(w: &World, what: Result<&str, &str>) {
        *w.fake.says.lock().unwrap() = what.map(Into::into).map_err(Into::into);
    }
    let nothing: Change = |_, _| {};
    // change before the build, after it, error, archive asked for
    #[allow(clippy::type_complexity)]
    let cases: [(fn(&mut World), Change, &str, bool); 24] = [
        (
            |_| {},
            |_, m| m["tarball"]["sha256"] = json!("0".repeat(64)),
            "tarball: SHA-256 does not match the manifest",
            true,
        ),
        (
            |_| {},
            |_, m| m["tarball"]["size"] = json!(m["tarball"]["size"].as_i64().unwrap() + 1),
            "tarball: got ",
            true,
        ),
        (
            |_| {},
            |_, m| m["tarball"]["size"] = json!(0),
            "tarball size 0 is not acceptable",
            false,
        ),
        (
            |_| {},
            |_, m| m["tarball"]["size"] = json!((64 << 20) + 1),
            "is not acceptable",
            false,
        ),
        (
            |_| {},
            |_, m| m["files"][0]["sha256"] = json!("a".repeat(64)),
            "SHA-256 does not match the manifest",
            true,
        ),
        (
            |_| {},
            |_, m| m["version"] = json!("0.1.12-alpha"),
            "manifest is for",
            false,
        ),
        (
            |_| {},
            |_, m| entry(m, "etc/passwd"),
            "does not know",
            false,
        ),
        (
            |_| {},
            |_, m| entry(m, "push-display/guard/off"),
            "does not know",
            false,
        ),
        (
            |_| {},
            |_, m| entry(m, "push-display/guard/../start-guard"),
            "does not know",
            false,
        ),
        (
            |_| {},
            |_, m| entry(m, "/etc/init.d/push3"),
            "does not know",
            false,
        ),
        (|_| {}, |_, m| entry(m, GUARD), "is bad", false),
        (
            |_| {},
            |_, m| m["layout"] = json!(2),
            NEEDS_INSTALLER,
            false,
        ),
        (
            |w| *w.fake.hook.lock().unwrap() = Some(2),
            nothing,
            HOOK_MISMATCH,
            false,
        ),
        (
            |w| *w.fake.free.lock().unwrap() = Some(10),
            nothing,
            "not enough free space (0 MB)",
            false,
        ),
        (
            |w| _ = w.files.insert(GUARD.into(), b"if true; then\n".into()),
            nothing,
            "push-display/start-guard is broken in this release, nothing was changed (sh -n: exit status ",
            true,
        ),
        (
            |w| _ = w.files.insert(WATCH.into(), b"while :; do (\n".into()),
            nothing,
            "push-display/guard-watch is broken",
            true,
        ),
        (
            |w| _ = w.files.insert(GUARD.into(), Vec::new()),
            nothing,
            "\"push-display/start-guard\" is empty in this release",
            false,
        ),
        (
            |w| _ = w.files.insert(swap::KNOWN_OS.into(), Vec::new()),
            nothing,
            "is empty",
            false,
        ),
        (
            |w| _ = w.files.remove(WATCH),
            nothing,
            "manifest has no entry for \"push-display/guard-watch\"",
            false,
        ),
        (
            |w| _ = w.files.remove(swap::HOOK),
            nothing,
            "manifest has no entry for",
            false,
        ),
        (
            |w| {
                _ = w
                    .files
                    .insert("remote-script/PushHack/hub.py".into(), b"x".into())
            },
            nothing,
            "manifest has no remote-script/PushHack/__init__.py",
            false,
        ),
        (
            |w| {
                _ = w
                    .files
                    .insert("remote-script/Other/__init__.py".into(), b"x".into())
            },
            nothing,
            "does not know",
            false,
        ),
        (
            |w| w.installed = "dev".into(),
            nothing,
            "this is a dev build (\"dev\"): it does not update itself",
            false,
        ),
        (
            |w| w.installed = NEW.into(),
            nothing,
            "0.1.11-alpha is not newer than 0.1.11-alpha",
            false,
        ),
    ];
    for (i, (before, after, want, asked)) in cases.into_iter().enumerate() {
        let mut w = World::new(OLD);
        before(&mut w);
        let (mut manifest, packed) = w.build(NEW);
        after(&mut w, &mut manifest);
        let release = w.put(NEW, &manifest, &packed, &["release"]);
        let error = w.run(&release).unwrap_err();
        assert!(error.contains(want), "{i}: {error}, not {want}");
        assert_eq!(w.asked_for_archive(), asked, "{i} {want}");
        w.all("old", &[]);
        assert!(w.fake.started.lock().unwrap().is_empty() && !w.has_record());
        assert!(!w.dir().join(STAGING).exists());
    }
    for (what, want) in [
        (
            Ok("0.1.9-alpha"),
            "reports version \"0.1.9-alpha\", not 0.1.11-alpha",
        ),
        (
            Err("exec format error"),
            "does not run here: exec format error",
        ),
    ] {
        let mut w = World::new(OLD);
        let release = w.add(NEW, NEW, &["release"]);
        says(&w, what);
        let error = w.run(&release).unwrap_err();
        assert!(error.contains(want), "{error}");
        w.all("old", &[]);
    }
    // no hook, or the same: fine
    let mut w = World::new(OLD);
    *w.fake.hook.lock().unwrap() = Some(1);
    let release = w.add(NEW, NEW, &["release"]);
    w.run(&release).unwrap();
}

#[test]
fn names_in_the_archive_cannot_lead_out() {
    for (name, want) in [
        ("../../evil", "bad name"),
        (
            "push-catalog/extra",
            "\"push-catalog/extra\" is not in the manifest",
        ),
        ("", "bad name"),
    ] {
        let mut w = World::new(OLD);
        let change = |path: &str| match path == swap::CATALOG {
            true => name.to_owned(),
            false => path.into(),
        };
        let (manifest, packed) = w.build_with(NEW, change);
        let release = w.put(NEW, &manifest, &packed, &["release"]);
        let error = w.run(&release).unwrap_err();
        assert!(error.contains(want), "{name}: {error}");
        w.all("old", &[]);
        assert!(!w.top.0.join("evil").exists() && !w.dir().join("evil").exists());
    }
    for (name, want) in [
        ("a/b/c", Some("b/c")),
        ("./a/b", Some("b")),
        ("a", None),
        ("/a/b", None),
        ("a/../b/c", None),
        ("a/b..c", None),
        ("", None),
    ] {
        assert_eq!(clean(name).as_deref(), want, "{name}");
    }
    // only plain files
    let t = crate::tests::go::Folder::new();
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let mut head = tar::Header::new_gnu();
    head.set_entry_type(tar::EntryType::Symlink);
    head.set_size(0);
    tar.append_link(&mut head, "top/push-catalog/push-catalog", "/etc/passwd")
        .unwrap();
    let packed = t.0.join("x.tar.gz");
    fs::write(&packed, tar.into_inner().unwrap().finish().unwrap()).unwrap();
    let error = unpack(&packed, &t.0.join("out"), &Manifest::default()).unwrap_err();
    assert_eq!(
        error,
        "\"top/push-catalog/push-catalog\" is not a plain file"
    );
}

#[test]
fn no_helper_no_update() {
    let mut w = World::new(OLD);
    *w.fake.no_helper.lock().unwrap() = Some("no such file".into());
    let release = w.add(NEW, NEW, &["release"]);
    assert_eq!(w.run(&release).unwrap_err(), "helper: no such file");
    w.all("old", &[]);
    assert!(!w.has_record());
}

/// One file cannot be replaced: the others go back.
#[test]
fn a_swap_that_fails_in_the_middle_goes_back() {
    let mut w = World::new(OLD);
    let guard = w.dest(GUARD);
    fs::remove_file(&guard).unwrap();
    fs::create_dir_all(guard.join("x")).unwrap();
    let release = w.add(NEW, NEW, &["release"]);
    w.run(&release).unwrap_err();
    assert!(guard.join("x").exists() && !w.has_record());
    fs::remove_dir_all(&guard).unwrap();
    w.all("old", &[GUARD]);
}

#[test]
fn a_helper_that_ends_early_is_seen() {
    let killed = || Err("signal: killed".to_owned());
    // files that were missing go away again
    for missing in [&GUARDS[..], &[GUARD], &[]] {
        let mut w = World::new(OLD);
        missing
            .iter()
            .for_each(|p| fs::remove_file(w.dest(p)).unwrap());
        let release = w.add(NEW, NEW, &["release"]);
        let (end, pending) = w.run(&release).unwrap();
        w.all("new", missing);
        w.fake
            .helper
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(killed())
            .unwrap();
        let state = watch(&w.setup(), &end, &pending);
        let text = "the update helper stopped before it finished: signal: killed. The old version was put back.";
        assert_eq!(state, ApplyState::failed(NEW, text.into()));
        w.all("old", missing);
        assert!(!w.has_record());
    }
    // an old file cannot go back: says so, and the record stays
    let mut w = World::new(OLD);
    let release = w.add(NEW, NEW, &["release"]);
    let (end, pending) = w.run(&release).unwrap();
    stuck(&w, WATCH);
    w.fake
        .helper
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(killed())
        .unwrap();
    let error = watch(&w.setup(), &end, &pending).error;
    assert!(
        error.contains("guard-watch") && !error.contains("was put back"),
        "{error}"
    );
    assert!(w.has_record());
    // it finished, and nothing of it was us
    fs::write(
        w.dir().join(finish::RESULT),
        r#"{"ok":true,"version":"0.1.11-alpha"}"#,
    )
    .unwrap();
    let (send, end) = std::sync::mpsc::channel();
    send.send(Ok(())).unwrap();
    assert_eq!(watch(&w.setup(), &end, &pending), ApplyState::default());
}

/// The old file of this path cannot go back.
pub fn stuck(w: &World, path: &str) {
    let prev = swap::beside(&w.dest(path), ".prev");
    fs::remove_file(&prev).unwrap();
    fs::create_dir_all(prev.join("x")).unwrap();
}

#[test]
fn a_running_watcher_and_the_state_of_the_guard_are_left_alone() {
    let mut w = World::new(OLD);
    let state = w.dest("push-display/guard");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("off"), "update\n").unwrap();
    let before = fs::metadata(&state).unwrap().mtime_nsec();
    let mut running = File::open(w.dest(WATCH)).unwrap();
    let release = w.add(NEW, NEW, &["release"]);
    let (_end, pending) = w.run(&release).unwrap();
    let mut text = String::new();
    running.read_to_string(&mut text).unwrap();
    assert_eq!(text, "old push-display/guard-watch");
    swap::restore(&pending).unwrap();
    assert_eq!(fs::metadata(&state).unwrap().mtime_nsec(), before);
    assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
}

// ── Live's Remote Script ────────────────────────────────────────────────────

const INIT: &str = "remote-script/PushHack/__init__.py";

#[test]
fn the_remote_script_goes_in_as_a_whole_and_back() {
    // new here
    let mut w = World::new(OLD);
    let script = w.script();
    w.files.insert(INIT.into(), b"new".into());
    w.files.insert(
        "remote-script/PushHack/ns/transport.py".into(),
        b"tr".into(),
    );
    fs::remove_dir(script.parent().unwrap()).unwrap(); // User Library is there, the folder not
    let release = w.add(NEW, NEW, &["release"]);
    let (_end, pending) = w.run(&release).unwrap();
    assert!(pending.script && !pending.folders[0].had);
    let file = script.join("ns/transport.py");
    assert_eq!(fs::read_to_string(&file).unwrap(), "tr");
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o644);
    assert_eq!(
        fs::metadata(file.parent().unwrap()).unwrap().mode() & 0o777,
        0o755
    );
    // a copy beside it would show in Live
    assert_eq!(fs::read_dir(script.parent().unwrap()).unwrap().count(), 1);
    swap::restore(&pending).unwrap();
    assert!(!script.exists());

    // over an old one: what the release does not have any more goes
    let mut w = World::new(OLD);
    let script = w.script();
    w.files.insert(INIT.into(), b"new".into());
    fs::create_dir_all(&script).unwrap();
    fs::write(script.join("__init__.py"), "old").unwrap();
    fs::write(script.join("stale.py"), "stale").unwrap();
    let release = w.add(NEW, NEW, &["release"]);
    let (_end, pending) = w.run(&release).unwrap();
    assert!(!script.join("stale.py").exists());
    assert!(w.dir().join("remote-script.prev/stale.py").exists());
    swap::restore(&pending).unwrap();
    assert_eq!(
        fs::read_to_string(script.join("__init__.py")).unwrap(),
        "old"
    );
    assert!(script.join("stale.py").exists());

    // the same already, not in the release, or no User Library: nothing happens
    for case in 0..3 {
        let mut w = World::new(OLD);
        let script = w.script();
        fs::create_dir_all(&script).unwrap();
        fs::write(script.join("__init__.py"), "same").unwrap();
        w.files.insert(INIT.into(), b"same".into());
        match case {
            1 => {
                fs::write(script.join("extra.py"), "kept").unwrap();
                w.files.remove(INIT);
            }
            2 => fs::remove_dir_all(w.top.0.join("User Library")).unwrap(),
            _ => {}
        }
        let release = w.add(NEW, NEW, &["release"]);
        let (_end, pending) = w.run(&release).unwrap();
        assert!(!pending.script && pending.folders.is_empty());
        assert_eq!(w.top.0.join("User Library").exists(), case != 2);
        assert!(case != 1 || script.join("extra.py").exists());
        assert!(!w.dir().join("remote-script.prev").exists());
    }

    // only the script is new: the helper is push-manager itself
    let mut w = World::new(OLD);
    for path in swap::ORDER {
        fs::write(w.dest(path), &w.files[path]).unwrap();
    }
    w.files.insert(INIT.into(), b"new".into());
    let release = w.add(NEW, NEW, &["release"]);
    let (_end, pending) = w.run(&release).unwrap();
    assert!(pending.script && pending.swapped.is_empty());
    assert_eq!(*w.fake.started.lock().unwrap(), [w.dest(swap::MANAGER)]);
    assert!(w.fake.layout() == 1 && !sign::MANIFEST.is_empty());
}
