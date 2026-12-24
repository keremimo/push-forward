use super::*;

/// `add` that is killed before step `step`.
fn crash(sh: &mut Shop, name: &str, step: &str, files: &[&str]) {
    fs::create_dir_all(sh.preset("Vital")).unwrap();
    let old = sh.store.take().unwrap();
    let part = sh.part(old);
    let done = cut::kill_at(step, move || part.add("Vital", name, files));
    assert_eq!(done, None, "not killed");
    sh.open_with(no_sync());
}

#[test]
fn add_pack() {
    let sh = Shop::new();
    let job = sh.new_job();
    let from = sh.files(
        &job,
        &[
            ("Bass - Örnek.vstpreset", "data of Bass"),
            ("Pad - Two.vstpreset", "data of Pad"),
        ],
    );
    let mut want = Pack {
        plugin: "Vital".into(),
        class_id: VITAL.into(),
        name: "Factory".into(),
        source: "recipe".into(),
        same: 3,
        bad: 1,
        ..Pack::default()
    };
    let (p, _) = sh.add_pack(&job, want.clone(), &from).unwrap();
    let path = |name: &str| disk::text(&sh.preset("Vital/Factory").join(name));
    want.files = [
        (path("Bass - Örnek.vstpreset"), hash_of("data of Bass")),
        (path("Pad - Two.vstpreset"), hash_of("data of Pad")),
    ]
    .into();
    assert_eq!(p, want);
    let state = State {
        packs: vec![want],
        ..State::default()
    };
    assert_eq!(sh.state(), state);
    let all = [
        "Vital",
        "Vital/Factory",
        "Vital/Factory/Bass - Örnek.vstpreset",
        "Vital/Factory/Pad - Two.vstpreset",
    ];
    sh.want_presets(&all);
    for name in [&[""][..], &all].concat() {
        let m = fs::metadata(sh.preset(name)).unwrap();
        let mode = if m.is_dir() { 0o755 } else { 0o644 };
        assert_eq!(
            (m.uid(), m.gid(), m.mode() & 0o7777),
            (USER, USER, mode),
            "{name}"
        );
    }
}

#[test]
fn add_pack_same_name() {
    let sh = Shop::new();
    let first = sh.add("Vital", "Mine", &["A"]);
    assert_eq!(sh.add("Vital", "Mine", &[]), first); // all are there
    assert_eq!(sh.add("Vital", "Mine", &["A"]).name, "Mine (2)");
    assert_eq!(sh.add("Vital", "MINE", &["A"]).name, "MINE (3)");
    // other plugin: own names
    assert_eq!(sh.add("Surge XT", "Mine", &["A"]).name, "Mine");
    // the user's own folder: not touched
    let own = sh.put(sh.preset("Vital/Own/x.vstpreset"), "x");
    assert_eq!(sh.add("Vital", "Own", &["x"]).name, "Own (2)");
    sh.want_file(own, "x");
    assert_eq!(sh.state().packs.len(), 5);
}

#[test]
fn all_same_is_a_pack() {
    let sh = Shop::new();
    let job = sh.new_job();
    let p = Pack {
        plugin: "Vital".into(),
        name: "Factory".into(),
        source: "recipe".into(),
        same: 50,
        ..Pack::default()
    };
    let (p, _) = sh.add_pack(&job, p, Path::new("")).unwrap();
    assert_eq!((p.same, sh.state().packs.len()), (50, 1));
    sh.want_presets(&[]);
    sh.remove_set("Factory");
    assert_eq!(sh.state().packs.len(), 0);
}

#[test]
fn clean_names() {
    let same = |name: &[u8], want: &str| assert_eq!(clean_name(name), want);
    same(b"../../etc", "-..-etc");
    same(b"a\0b\nc\x7f", "abc");
    same(b"\xff\xfe a", "_ a");
    for name in [
        "ö".repeat(200),
        "a".repeat(186) + ".push-hack-newer",
        ". ".repeat(300) + "x",
    ] {
        let got = clean_name(name.as_bytes());
        assert!(
            got.len() <= 200 && !got.is_empty() && !got.ends_with(".push-hack-new"),
            "{got}"
        );
        assert_eq!(clean_name(got.as_bytes()), got);
    }
    let long = free_name(&"ö".repeat(100), |name| !name.ends_with("(12)"));
    assert!(long.len() <= 200 && long.ends_with("ö (12)"), "{long}");
}

/// The source is a folder that user ableton writes. The target too.
#[test]
fn add_pack_refuses() {
    let sh = Shop::new();
    let job = sh.new_job();
    let secret = sh.put(sh.top.join("secret"), "secret");
    let refused = |from: &Path, word: &str| {
        let p = Pack {
            plugin: "Vital".into(),
            name: "P".into(),
            ..Pack::default()
        };
        want_err(sh.add_pack(&job, p, from), word);
        assert_eq!(sh.state(), State::default());
    };
    let with = |make: &dyn Fn(PathBuf)| {
        let from = sh.files(&job, &[("A.vstpreset", "a")]);
        make(from.join("B.vstpreset"));
        refused(&from, "B.vstpreset is not a plain preset file");
        sh.want_presets(&[]);
    };
    with(&|at| symlink(&secret, at).unwrap());
    with(&fifo);
    with(&|at| fs::create_dir(at).unwrap());
    let other = sh.files(&job, &[("A.vstpreset", "a"), ("passwd", "x")]);
    refused(&other, "plain preset file");
    let outside = sh.top.join("outside");
    sh.put(outside.join("A.vstpreset"), "x");
    refused(&outside, "outside");
    refused(&sh.dir("tmp/../../outside"), "outside");
    let link = sh.dir("tmp/link");
    symlink(&outside, &link).unwrap();
    refused(&link, "not a plain folder");
    refused(&sh.dir("tmp/no"), "no such file");
    // the folder of the plugin is a link
    fs::create_dir_all(sh.preset("")).unwrap();
    symlink(&outside, sh.preset("Vital")).unwrap();
    refused(
        &sh.files(&job, &[("A.vstpreset", "a")]),
        "not a plain folder",
    );
    assert_eq!(tree(&outside), ["A.vstpreset"]);
}

pub fn fifo(at: PathBuf) {
    use rustix::fs::{CWD, FileType, Mode, mknodat};
    mknodat(CWD, at, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
}

#[test]
fn preset_root_is_a_link() {
    let sh = Shop::new();
    let outside = sh.top.join("outside");
    sh.put(outside.join("Vital/P.push-hack-new/x"), "x");
    symlink(&outside, sh.preset_root()).unwrap();
    want_err(sh.try_add("Vital", "P", &["A"]), "not a plain folder");
    sh.write(&State {
        pending: Some(pending("Vital", "P", "P.push-hack-new")),
        ..State::default()
    });
    assert!(sh.clean_up().error.contains("not a plain folder"));
    assert_eq!(tree(&outside).len(), 3);
}

#[test]
fn add_pack_undo() {
    let sh = Shop::new();
    // the state cannot be saved, from the start and midway
    let block = sh.dir("state.json.tmp");
    fs::create_dir(&block).unwrap();
    want_err(sh.try_add("Vital", "P", &["A", "B"]), "state.json.tmp");
    sh.want_presets(&[]);
    fs::remove_dir(&block).unwrap();
    let at = block.clone();
    let on = move |step: &str| {
        if step == "copy B.vstpreset" {
            fs::create_dir(&at).unwrap();
        }
    };
    want_err(
        cut::with(on, || sh.try_add("Vital", "P", &["A", "B"])),
        "state.json.tmp",
    );
    // the note is still there, for the next change
    fs::remove_dir(&block).unwrap();
    assert_eq!(sh.add("Vital", "P", &["A", "B"]).name, "P");
    assert_eq!(sh.state().pending, None);
    sh.want_presets(&[
        "Vital",
        "Vital/P",
        "Vital/P/A.vstpreset",
        "Vital/P/B.vstpreset",
    ]);
}

/// `add` alone cleans up too.
#[test]
fn crash_then_add() {
    let mut sh = Shop::new();
    crash(&mut sh, "P", "copy B.vstpreset", &["A", "B"]);
    sh.want_presets(&[
        "Vital",
        "Vital/P.push-hack-new",
        "Vital/P.push-hack-new/A.vstpreset",
    ]);
    assert_eq!(sh.add("Vital", "P", &["A", "B"]).name, "P");
    sh.want_presets(&[
        "Vital",
        "Vital/P",
        "Vital/P/A.vstpreset",
        "Vital/P/B.vstpreset",
    ]);
}

/// Puts a finished set back to: the state lists it, its folder has the hidden name.
pub fn unrename(sh: &Shop, p: &Pack) {
    let mut state = sh.state();
    let temp = format!("{}.push-hack-new", p.name);
    state.pending = Some(pending(&p.plugin, &p.name, &temp));
    sh.write(&state);
    let folder = sh.preset(&p.plugin);
    fs::rename(folder.join(&p.name), folder.join(temp)).unwrap();
}

#[test]
fn crash_before_rename() {
    let sh = Shop::new();
    let p = sh.add("Vital", "P", &["A"]);
    unrename(&sh, &p);
    sh.cleaned();
    sh.want_presets(&["Vital", "Vital/P", "Vital/P/A.vstpreset"]);
    let state = sh.state();
    assert_eq!((state.pending, state.packs), (None, vec![p.clone()]));
    // removed before any clean-up: files go too
    unrename(&sh, &p);
    sh.remove_set("P");
    sh.want_presets(&[]);
    // the name got used meanwhile
    unrename(&sh, &sh.add("Vital", "P", &["A"]));
    sh.put(sh.preset("Vital/P/own.vstpreset"), "x");
    sh.cleaned();
    sh.want_presets(&[
        "Vital",
        "Vital/P",
        "Vital/P (2)",
        "Vital/P (2)/A.vstpreset",
        "Vital/P/own.vstpreset",
    ]);
    sh.remove_set("P (2)");
    sh.want_presets(&["Vital", "Vital/P", "Vital/P/own.vstpreset"]);
    // all gone: the note goes
    unrename(&sh, &sh.add("Surge XT", "Q", &["A"]));
    sh.remove(sh.preset("Surge XT"));
    sh.cleaned();
    assert_eq!(sh.state().pending, None);
}

#[test]
fn failed_rename() {
    let sh = Shop::new();
    let temp = sh.preset("Vital/P.push-hack-new");
    let on = move |step: &str| {
        if step == "rename P.push-hack-new" {
            fs::remove_dir_all(&temp).unwrap(); // nothing to rename
        }
    };
    want_err(
        cut::with(on, || sh.try_add("Vital", "P", &["A"])),
        "no such file",
    );
    sh.want_presets(&[]);
    assert_eq!(sh.state(), State::default());
}

/// Power cut after the rename, before the note is cleared.
#[test]
fn crash_after_rename() {
    let sh = Shop::new();
    let p = sh.add("Vital", "P", &["A"]);
    let mut state = sh.state();
    state.pending = Some(pending("Vital", "P", "P.push-hack-new"));
    sh.write(&state);
    sh.cleaned();
    sh.want_presets(&["Vital", "Vital/P", "Vital/P/A.vstpreset"]);
    let state = sh.state();
    assert_eq!((state.pending, state.packs), (None, vec![p]));
}

#[test]
fn name_taken_during_copy() {
    let sh = Shop::new();
    let own = sh.preset("Vital/P/own.vstpreset");
    let on = move |step: &str| {
        if step == "copy A.vstpreset" {
            fs::create_dir_all(own.parent().unwrap()).unwrap();
            fs::write(&own, "x").unwrap();
        }
    };
    let p = cut::with(on, || sh.add("Vital", "P", &["A"]));
    sh.want_presets(&[
        "Vital",
        "Vital/P",
        "Vital/P (2)",
        "Vital/P (2)/A.vstpreset",
        "Vital/P/own.vstpreset",
    ]);
    assert_eq!(p.name, "P (2)");
    let state = sh.state();
    assert_eq!((state.pending, state.packs), (None, vec![p]));
    sh.remove_set("P (2)");
    sh.want_presets(&["Vital", "Vital/P", "Vital/P/own.vstpreset"]);
}

#[test]
fn bad_pending() {
    let all = [
        pending("..", "P", "Samples.push-hack-new"),
        pending("Vital", "P", "../../Samples.push-hack-new"),
        pending("Vital", "P", "Mine"),
        pending("", "", ""),
        pending("Vital", "../../../outside/moved", "P.push-hack-new"),
        pending("Vital", "..", "P.push-hack-new"),
        pending("Vital", "", "P.push-hack-new"),
    ];
    for p in all {
        let sh = Shop::new();
        fs::create_dir(sh.top.join("outside")).unwrap();
        sh.put(sh.preset("Vital/P.push-hack-new/a"), "x");
        sh.put(sh.top.join("library/Samples.push-hack-new/a"), "x");
        sh.put(sh.preset("Vital/Mine/a"), "x");
        sh.write(&State {
            packs: vec![Pack {
                plugin: p.plugin.clone(),
                name: p.name.clone(),
                ..Pack::default()
            }],
            pending: Some(p),
            ..State::default()
        });
        let all = || [tree(sh.top.join("library")), tree(sh.top.join("outside"))].concat();
        let before = all();
        assert!(sh.clean_up().error.contains("pending"));
        assert_eq!(all(), before);
    }
}

#[test]
fn user_folders_stay() {
    let mut sh = Shop::new();
    sh.add("Vital", "One", &["A"]);
    sh.put(sh.preset("Vital/Mine.new/a"), "x");
    sh.put(sh.preset("Vital/P.push-hack-new/a"), "x");
    let mine = [
        "Vital",
        "Vital/Mine.new",
        "Vital/Mine.new/a",
        "Vital/One",
        "Vital/One/A.vstpreset",
        "Vital/P.push-hack-new",
        "Vital/P.push-hack-new/a",
    ];
    let with = |more: &[&'static str]| {
        let mut all = [&mine[..], more].concat();
        all.sort();
        all
    };
    sh.cleaned();
    sh.want_presets(&mine);
    // the hidden name is used: another one, also when it is killed
    crash(&mut sh, "P", "settle .", &["A"]);
    sh.want_presets(&with(&[
        "Vital/P (2).push-hack-new",
        "Vital/P (2).push-hack-new/A.vstpreset",
    ]));
    sh.cleaned();
    sh.want_presets(&mine);
    assert_eq!(sh.add("Vital", "P", &["A"]).name, "P");
    sh.want_presets(&with(&["Vital/P", "Vital/P/A.vstpreset"]));
}

/// The folder of the plugin becomes a link to outside, in the middle.
#[test]
fn chown_stays_inside() {
    let sh = Shop::new();
    let outside = sh.top.join("outside");
    let victim = sh.put(outside.join("P.push-hack-new/A.vstpreset"), "x");
    let look = |path: &Path| {
        let m = fs::metadata(path).unwrap();
        (m.uid(), m.mode(), m.ctime(), m.ctime_nsec())
    };
    let all = [
        victim.clone(),
        victim.parent().unwrap().into(),
        outside.clone(),
    ];
    let before: Vec<_> = all.iter().map(|p| look(p)).collect();
    let moved = sh.top.join("library/moved");
    let (from, to) = (sh.preset("Vital"), moved.clone());
    let on = move |step: &str| {
        if step == "copy A.vstpreset" {
            fs::rename(&from, &to).unwrap();
            symlink(&outside, &from).unwrap();
        }
    };
    cut::with(on, || sh.add("Vital", "P", &["A"]));
    assert_eq!(all.iter().map(|p| look(p)).collect::<Vec<_>>(), before); // not even touched
    for name in ["", "P", "P/A.vstpreset"] {
        assert_eq!(look(&moved.join(name)).0, USER, "{name}");
    }
}

#[test]
fn same_name_other_class() {
    let sh = Shop::new();
    let job = sh.new_job();
    let add = |plugin: &str, class: &str| {
        let p = Pack {
            plugin: plugin.into(),
            class_id: class.into(),
            name: "P".into(),
            source: "user".into(),
            same: 1,
            ..Pack::default()
        };
        let p = sh.add_pack(&job, p, Path::new("")).unwrap().0;
        (p.name, p.class_id)
    };
    for _ in 0..2 {
        assert_eq!(add("A/B", VITAL), ("P".into(), VITAL.into()));
        assert_eq!(add("A-B", SURGE), ("P (2)".into(), SURGE.into()));
    }
    assert_eq!(sh.state().packs.len(), 2);
}

#[test]
fn nothing_to_add() {
    let sh = Shop::new();
    let job = sh.new_job();
    for from in [PathBuf::new(), sh.files(&job, &[])] {
        let p = Pack {
            plugin: "Vital".into(),
            name: "P".into(),
            bad: 1,
            ..Pack::default()
        };
        want_err(sh.add_pack(&job, p, &from), "no presets");
    }
    assert_eq!(sh.state(), State::default());
}

#[test]
fn remove_keeps_changed() {
    let sh = Shop::new();
    sh.add("Vital", "P", &["A", "B", "C", "D"]);
    let at = |name: &str| sh.preset(&format!("Vital/P/{name}.vstpreset"));
    sh.put(at("B"), "mine now");
    fs::remove_file(at("C")).unwrap();
    // same content through a link: not ours
    let real = sh.put(sh.preset("real"), "data of D");
    fs::remove_file(at("D")).unwrap();
    symlink(real, at("D")).unwrap();
    assert_eq!(sh.remove_pack("Vital", "P"), Ok(Some(2)));
    let left = [
        "Vital",
        "Vital/P",
        "Vital/P/B.vstpreset",
        "Vital/P/D.vstpreset",
        "real",
    ];
    sh.want_presets(&left);
    assert_eq!(sh.state(), State::default());
    // nothing changed: empty folders go, the root stays
    sh.add("Surge XT", "P", &["A"]);
    assert_eq!(sh.remove_pack("Surge XT", "P"), Ok(Some(0)));
    sh.want_presets(&left);
}

#[test]
fn remove_keeps_other_packs() {
    let sh = Shop::new();
    sh.add("Vital", "One", &["A"]);
    let two = sh.add("Vital", "Two", &["A"]);
    sh.remove_set("One");
    sh.want_presets(&["Vital", "Vital/Two", "Vital/Two/A.vstpreset"]);
    assert_eq!(sh.state().packs, [two]);
    assert_eq!(sh.remove_pack("Vital", "One"), Ok(None));
}

#[test]
fn remove_stays_inside() {
    let sh = Shop::new();
    let out = sh.put(sh.top.join("library/Samples/a.wav"), "x");
    let inside = sh.put(sh.preset("Vital/P/A.vstpreset"), "x");
    let set = |name: &str, paths: [String; 2]| State {
        packs: vec![Pack {
            plugin: "Vital".into(),
            name: name.into(),
            files: paths.map(|path| (path, hash_of("x"))).into(),
            ..Pack::default()
        }],
        ..State::default()
    };
    let text = |path: PathBuf| disk::text(&path);
    let bad = [
        text(out.clone()),
        text(sh.preset("../Samples/a.wav")),
        text(sh.preset_root()),
        text(sh.preset("a.wav")),
        "Vital/P/A.vstpreset".into(),
    ];
    for bad in bad {
        let before = set("P", [text(inside.clone()), bad]);
        sh.write(&before);
        want_err(sh.remove_pack("Vital", "P"), "outside");
        assert_eq!(sh.state(), before);
        assert!(out.exists() && inside.exists());
    }
    // a parent became a link
    let before = set("L", [text(inside.clone()), text(sh.preset("Link/L/a.wav"))]);
    sh.write(&before);
    fs::create_dir_all(sh.preset("Link")).unwrap();
    symlink(out.parent().unwrap(), sh.preset("Link/L")).unwrap();
    want_err(sh.remove_pack("Vital", "L"), "not a plain folder");
    assert_eq!(sh.state(), before);
    assert!(out.exists() && inside.exists());
}

/// F38: a file that cannot be read is not "changed": it stays ours, and nothing is deleted before.
#[test]
fn remove_stops_at_what_it_cannot_read() {
    let sh = Shop::new();
    sh.add("Vital", "P", &["A"]);
    let file = sh.preset("Vital/P/A.vstpreset");
    let done = cut::unreadable(&file, || sh.remove_pack("Vital", "P"));
    want_err(done, "Input/output error");
    assert_eq!(sh.state().packs[0].files.len(), 1);
    sh.want_file(&file, "data of A");
    sh.cleaned(); // the user had asked for it
    sh.want_presets(&[]);
}

#[test]
fn start_cleans_up() {
    let mut sh = Shop::new();
    sh.add("Vital", "Done", &["A"]);
    crash(&mut sh, "Lost", "settle .", &["A"]);
    // leftovers of a job, with a link to outside
    let out = sh.put(sh.top.join("library/keep"), "x");
    sh.put(sh.dir("tmp/job/deep/f"), "x");
    symlink(sh.top.join("library"), sh.dir("tmp/link")).unwrap();
    for _ in 0..2 {
        sh.cleaned();
        sh.want_presets(&["Vital", "Vital/Done", "Vital/Done/A.vstpreset"]);
        sh.clean();
    }
    assert!(out.exists());
}

#[test]
fn clean_up_nothing_there() {
    let sh = Shop::new();
    sh.remove(sh.dir(""));
    assert!(sh.clean_up().error.contains("no such file")); // its lock is gone too
    let sh = Shop::new();
    sh.remove(sh.dir("tmp"));
    assert_eq!(sh.clean_up(), Applied::default());
}
