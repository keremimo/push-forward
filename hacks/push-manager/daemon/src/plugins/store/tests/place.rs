use super::*;
use crate::helpers::{Class, Info};

/// A job that puts in a version, and is taken back after `then`.
fn taken_back(sh: &Shop, then: impl FnOnce()) -> String {
    let job = sh.new_job();
    let undo = sh.place_as(&job, sh.vital("1", FIRST), FIRST).unwrap();
    let (_, set) = sh.set(&job, "Factory", "recipe", &[(ONE, "preset 1")]);
    then();
    let failed = take_back(vec![undo, set]);
    sh.drop_folder(&job.dir);
    failed
}

#[test]
fn install_new() {
    let sh = Shop::new();
    sh.install();
    let p = sh.want_phase("vital", RESTART);
    sh.want_bundles(&p, &["Vital.vst3", "Vital FX.vst3"]);
    assert_eq!(p.version, "1");
    sh.clean();
    // all is the user's, also the folders
    for name in tree(sh.top.join("vst3")) {
        let m = fs::metadata(sh.top.join("vst3").join(&name)).unwrap();
        let mode = if m.is_dir() { 0o755 } else { 0o644 };
        assert_eq!(
            (m.uid(), m.gid(), m.mode() & 0o7777),
            (USER, USER, mode),
            "{name}"
        );
    }
}

/// A program keeps that it can run.
#[test]
fn copy_keeps_the_mode_of_programs() {
    let sh = Shop::new();
    let job = sh.new_job();
    let from = sh.bundles(&job, LONE);
    fs::set_permissions(from[0].join(SO), fs::Permissions::from_mode(0o4700)).unwrap();
    sh.place(&job, sh.vital("1", LONE), &from)
        .map(drop)
        .unwrap();
    assert_eq!(
        fs::metadata(sh.so("Vital.vst3")).unwrap().mode() & 0o7777,
        0o755
    );
}

#[test]
fn take_over() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), "by hand");
    sh.install();
    assert_eq!(sh.state().packs.len(), 2);
    sh.want_file(sh.so("Vital.vst3"), "by hand");
    sh.want_file(sh.staged_so("Vital.vst3"), "one");
    sh.want_file(sh.staged_so("Vital FX.vst3"), "fx");
    let p = sh.want_phase("vital", WAITS);
    assert_eq!(p.bundles.len(), 2);
    assert_eq!(sh.intact(&p, &recipe(), true).as_deref(), Some(WAITS));
    // new version while the first one waits
    sh.install_bare("2", FIRST);
    let state = sh.state();
    assert_eq!(
        (state.plugins.len(), &state.plugins[0].version[..]),
        (1, "2")
    );
    sh.want_phase("vital", WAITS);
    sh.want_file(sh.staged_so("Vital.vst3"), "one");
    sh.clean();
    sh.cleaned();
    assert_eq!(sh.state().plugins.len(), 1);
    sh.want_file(sh.so("Vital.vst3"), "by hand");
    sh.want_file(sh.so("Vital FX.vst3"), "fx"); // nothing was in its place
}

#[test]
fn update_and_repair() {
    let sh = Shop::new();
    sh.install();
    sh.put(sh.so("Vital.vst3"), "changed");
    sh.install_bare("1", FIRST);
    // the old ones stay ours until the swap
    assert_eq!(sh.want_phase("vital", WAITS).bundles.len(), 4);
    sh.want_file(sh.so("Vital.vst3"), "changed");
    sh.want_file(sh.staged_so("Vital.vst3"), "one");
}

/// A plugin added by hand gets a recipe: one entry, not two.
#[test]
fn recipe_after_add() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), "mine");
    let hash = hash_at(sh.vst3("Vital.vst3")).unwrap();
    let old = Plugin {
        id: "user-vital".into(),
        phase: READY.into(),
        bundles: [(sh.vst3("Vital.vst3"), hash.clone())].into(),
        ..sh.vital("", LONE)
    };
    sh.write(&State {
        plugins: vec![old],
        ..State::default()
    });
    assert_eq!(sh.state().find("vital", sh.recipes()), Some(0));
    sh.install_bare("1", FIRST);
    let all = sh.state().plugins;
    assert_eq!(
        (all.len(), &all[0].id[..], all[0].bundles.len()),
        (1, "vital", 3)
    );
    assert_eq!(all[0].bundles[&sh.vst3("Vital.vst3")], hash);
}

#[test]
fn place_fails() {
    let sh = Shop::new();
    let fails = |word: &str| {
        let job = sh.new_job();
        want_err(sh.place_as(&job, sh.vital("1", FIRST), FIRST), word);
        sh.drop_folder(&job.dir);
    };
    let block = sh.dir("state.json.tmp"); // the state cannot be saved
    fs::create_dir(&block).unwrap();
    fails("state.json.tmp");
    fs::remove_dir(&block).unwrap();
    sh.nothing();
    // the copy of a bundle goes before its rename, the first or the second
    for n in 1..=2 {
        let (tmp, mut renames) = (sh.dir("tmp"), 0);
        let on = move |step: &str| {
            renames += usize::from(step.starts_with("rename Vital"));
            if renames == n && step.starts_with("rename Vital") {
                let name = step.strip_prefix("rename ").unwrap();
                let at = tree(&tmp)
                    .into_iter()
                    .find(|p| p.contains("/new-") && p.ends_with(name));
                fs::remove_dir_all(tmp.join(at.unwrap())).unwrap();
            }
        };
        cut::with(on, || fails("no such file"));
        sh.nothing();
    }
    // not bundles of ours
    let job = sh.new_job();
    let outside = sh.put(sh.so("X.vst3"), "x");
    let bundle = outside.ancestors().nth(3).unwrap().to_owned();
    want_err(
        sh.place(&job, sh.vital("1", LONE), std::slice::from_ref(&bundle)),
        "outside",
    );
    let from = sh.bundles(&job, LONE);
    symlink("/etc/passwd", from[0].join("link")).unwrap();
    want_err(
        sh.place(&job, sh.vital("1", LONE), &from),
        "link is a link or special file",
    );
    let link = job.work.join("Link.vst3");
    symlink(&bundle, &link).unwrap();
    want_err(
        sh.place(&job, sh.vital("1", LONE), &[link]),
        "not a plain folder",
    );
    assert_eq!(sh.state(), State::default());
}

#[test]
fn clean_up_forgets_lost() {
    let sh = Shop::new();
    sh.install();
    sh.remove(sh.vst3("Vital FX.vst3"));
    sh.cleaned();
    let mut state = sh.state();
    assert_eq!(
        (state.plugins.len(), state.plugins[0].bundles.len()),
        (1, 1)
    );
    for (id, phase) in [("x", WAITS), ("y", READY)] {
        state.plugins.push(Plugin {
            id: id.into(),
            phase: phase.into(),
            bundles: [("/no".into(), String::new())].into(),
            ..Plugin::default()
        });
    }
    sh.write(&state);
    sh.remove(sh.vst3("Vital.vst3"));
    sh.cleaned();
    let left = sh.state();
    let ids: Vec<_> = left.plugins.iter().map(|p| &p.id[..]).collect();
    assert_eq!((ids, left.packs.len()), (vec!["x", "y"], 2));
}

#[test]
fn undo_keeps_users_bundle() {
    let sh = Shop::new();
    let mine = sh.so("Vital.vst3");
    assert_eq!(taken_back(&sh, || _ = sh.put(&mine, "user's own")), "");
    sh.clean();
    sh.want_file(&mine, "user's own");
    assert!(!sh.so("Vital FX.vst3").exists());
    assert_eq!(sh.state(), State::default());
    // an old entry for that path does not come back: the bundle is not ours
    let sh = Shop::new();
    let mine = sh.so("Vital.vst3");
    let mut old = sh.vital("0", LONE);
    old.phase = READY.into();
    old.bundles = [(sh.vst3("Vital.vst3"), "gone".into())].into();
    sh.write(&State {
        plugins: vec![old],
        ..State::default()
    });
    assert_eq!(taken_back(&sh, || _ = sh.put(&mine, "user's own")), "");
    sh.want_file(&mine, "user's own");
    assert_eq!(sh.state(), State::default());
}

#[test]
fn undo_bundle_gone() {
    let sh = Shop::new();
    assert_eq!(taken_back(&sh, || sh.remove(sh.vst3("Vital.vst3"))), "");
    sh.nothing();
}

/// F38 in an undo: we do not know whose it is, so nothing moves.
#[test]
fn undo_leaves_what_it_cannot_read() {
    let sh = Shop::new();
    let job = sh.new_job();
    let undo = sh.place_as(&job, sh.vital("1", FIRST), FIRST).unwrap();
    let before = (sh.state(), tree(&sh.top));
    let done = cut::unreadable(sh.vst3("Vital.vst3"), || undo.run());
    want_err(done, "Input/output error");
    assert_eq!((sh.state(), tree(&sh.top)), before);
}

/// An update that is taken back: the version that waited before waits again.
#[test]
fn undo_brings_the_last_version_back() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), "by hand");
    sh.install_bare("1", FIRST);
    let state = sh.state();
    let job = sh.new_job();
    let undo = sh.place_as(&job, sh.vital("2", SECOND), SECOND).unwrap();
    sh.want_file(sh.staged_so("Vital.vst3"), "two");
    undo.run().unwrap();
    assert_eq!(sh.state(), state);
    sh.want_file(sh.staged_so("Vital.vst3"), "one");
    sh.want_file(sh.staged_so("Vital FX.vst3"), "fx");
}

#[test]
fn staged_folder_synced() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), "by hand");
    let ((), steps) = cut::steps(|| sh.install_bare("1", FIRST));
    let last = steps
        .iter()
        .rposition(|s| s.starts_with("rename Vital"))
        .unwrap();
    assert_eq!(steps[last + 1..last + 3], ["sync .", "sync ."]); // vst3, staged
}

#[test]
fn no_room() {
    let sh = Shop::new();
    let job = sh.new_job();
    let from = sh.bundles(&job, LONE);
    let little = || FREE - 1;
    let done = cut::with_free(little, || sh.place(&job, sh.vital("1", LONE), &from));
    let told = "there is not enough free space, 3 GB are needed and 3.0 GB are free";
    want_err(done, told);
    let before = tree(sh.dir("tmp"));
    want_err(
        cut::with_free(little, || sh.new_folder("job")),
        "Push cannot do this now: ",
    );
    assert_eq!(tree(sh.dir("tmp")), before);
    assert_eq!(cut::with_free(|| FREE, || sh.room()), Ok(2 << 30));
    for (free, spare) in [(0, 0), (FREE - 1, 0), (FREE, 0), (FREE + 5, 5)] {
        assert_eq!(cut::with_free(move || free, || sh.spare()), Ok(spare));
    }
    let real = rustix::fs::statvfs(&sh.top).unwrap();
    assert!((1..=real.f_blocks * real.f_frsize).contains(&sh.free().unwrap()));
}

/// Stopped in the middle of the copy: nothing stays.
#[test]
fn cancel() {
    let sh = Shop::new();
    let job = sh.new_job();
    let stop = sh.stop.clone();
    let on = move |step: &str| {
        if step == "copy a.so" {
            stop.stop();
        }
    };
    let done = cut::with(on, || sh.place_as(&job, sh.vital("1", FIRST), FIRST));
    want_err(done, "The job was stopped.");
    sh.drop_folder(&job.dir);
    sh.nothing();
}

#[test]
fn work_folder_is_the_users() {
    let sh = Shop::new();
    let folder = sh.new_folder("upload").unwrap();
    assert!(text(&folder).starts_with(&text(&sh.dir("tmp/upload-"))));
    let owner = |path: &Path| {
        let m = fs::metadata(path).unwrap();
        (m.uid() == USER, m.mode() & 0o7777)
    };
    assert_eq!(owner(&folder), (false, 0o755));
    assert_eq!(owner(&folder.join("work")), (true, 0o755));
    // only a folder that we made
    for path in [
        sh.dir("tmp"),
        sh.dir("staged"),
        sh.dir("tmp/../../vst3"),
        folder.join("work"),
    ] {
        sh.drop_folder(&path);
        assert!(folder.join("work").exists());
    }
    sh.drop_folder(&folder);
    sh.clean();
}

fn text(path: &Path) -> String {
    disk::text(path)
}

#[test]
fn managed() {
    let sh = Shop::new();
    sh.install();
    let find = |id: &str, class: &str| sh.managed(&sh.state(), id, class);
    let at = |bundle: String| {
        Some(Target {
            name: "Vital".into(),
            bundle: bundle.into(),
        })
    };
    assert_eq!(find("", VITAL), at(sh.vst3("Vital FX.vst3")));
    assert_eq!(find("vital", VITAL), at(sh.vst3("Vital FX.vst3")));
    assert_eq!((find("other", VITAL), find("", SURGE)), (None, None));
    sh.install_bare("2", SECOND); // the new one waits
    assert_eq!(find("", VITAL), at(sh.in_staged("Vital FX.vst3")));
    sh.mark_remove("vital").unwrap();
    assert_eq!(find("", VITAL), None);
}

/// Remembers which bundles were asked.
#[derive(Default)]
struct Asks {
    asked: Mutex<Vec<String>>,
    fails: bool,
}

impl Check for Asks {
    fn info(&self, bundle: &Path) -> Result<Info, String> {
        self.asked.lock().unwrap().push(text(bundle));
        if self.fails {
            return Err("timeout".into());
        }
        Ok(Info {
            classes: vec![Class {
                uid: VITAL.into(),
                ..Class::default()
            }],
            ..Info::default()
        })
    }
}

#[test]
fn add_to_hand_copied() {
    let sh = Shop::new();
    sh.put(sh.vst3("Hack.vst3/livedevice.json"), "{}");
    sh.put(sh.so("Hack.vst3"), "x");
    let vee = sh.vst3("yabridge/Vee.vst3");
    sh.put(Path::new(&vee).join(SO), "x");
    sh.add_plugin("Ours", "x");
    let check = |fails| Asks {
        fails,
        ..Asks::default()
    };
    let asked = |c: &Asks| c.asked.lock().unwrap().clone();
    let state = sh.state();
    let slow = check(true);
    assert_eq!(sh.on_disk(&state, VITAL, &slow), None); // not remembered
    assert_eq!(asked(&slow), std::slice::from_ref(&vee));
    let good = check(false);
    let found = Some(Target {
        name: "Vee".into(),
        bundle: vee.clone().into(),
    });
    assert_eq!(sh.on_disk(&state, VITAL, &good), found);
    assert_eq!(sh.on_disk(&state, VITAL, &good), found);
    assert_eq!(sh.on_disk(&state, SURGE, &good), None);
    assert_eq!(asked(&good), std::slice::from_ref(&vee));
    // it changed: asked again
    let later = SystemTime::now() + Duration::from_secs(3600);
    fs::File::open(&vee).unwrap().set_modified(later).unwrap();
    assert_eq!(sh.on_disk(&state, VITAL, &good), found);
    assert_eq!(asked(&good).len(), 2);
}

/// Each new file and folder is synced alone before the state names it, a set with its own folder too.
/// Never the whole disk: that would write what others left waiting, and Live waits for it.
#[test]
fn only_our_own_things_are_synced() {
    let mut sh = Shop::new();
    let script = r#"[ $1 = after ] || echo "$2 $4" >>seen"#;
    fs::write(sh.top.join("on-sync"), script).unwrap();
    let top = fs::File::open(&sh.top).unwrap();
    sh.open_with(Arc::new(steps::tests::with_script(top, sh.top.clone())));
    let check = |folder: &Path| {
        let seen = fs::read_to_string(sh.top.join("seen")).unwrap();
        fs::remove_file(sh.top.join("seen")).unwrap();
        assert!(!seen.contains("Disk"), "{seen}");
        let at = |path: &Path| {
            let line = format!("File {}", fs::metadata(path).unwrap().ino());
            let at = seen.lines().position(|l| l == line);
            at.unwrap_or_else(|| panic!("{path:?} was not synced: {seen}"))
        };
        for path in tree(folder) {
            let path = folder.join(path);
            assert!(at(&path) < at(path.parent().unwrap()), "{path:?}");
        }
    };
    sh.install_bare("1", FIRST);
    check(&sh.top.join("vst3/Vital.vst3"));
    // more than two groups
    let names: Vec<_> = (0..150).map(|i| i.to_string()).collect();
    let names: Vec<_> = names.iter().map(|n| &n[..]).collect();
    sh.add("Vital", "Many", &names);
    let set = sh.preset("Vital/Many");
    assert_eq!(tree(&set).len(), 150);
    check(&set);
}
