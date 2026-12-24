use super::*;

fn row(id: &str, name: &str) -> Row {
    Row {
        id: id.into(),
        name: name.into(),
        ..Row::default()
    }
}

fn missing(names: &[&str], size: u64, hosts: &[&str], removed: &[&str]) -> Missing {
    let list = |all: &[&str]| all.iter().map(|s| s.to_string()).collect();
    Missing {
        names: list(names),
        size,
        hosts: list(hosts),
        removed: list(removed),
    }
}

fn pack(plugin: &str, name: &str, source: &str) -> Pack {
    Pack {
        plugin: plugin.into(),
        name: name.into(),
        source: source.into(),
        ..Pack::default()
    }
}

#[test]
fn rows() {
    let none = Recipe {
        id: "none".into(),
        name: "None".into(),
        package: Package {
            url: "https://a.example/n".into(),
            size: 5,
            bundles: vec!["x/None.vst3".into()],
            ..Package::default()
        },
        presets: vec![Presets {
            name: "P".into(),
            url: "https://a.example/p".into(),
            size: 1,
            ..Presets::default()
        }],
        ..Recipe::default()
    };
    let sh = Shop::with(vec![none, recipe()]);
    let mut n = row("none", "None");
    (n.size, n.hosts, n.recipe) = (6, vec!["a.example".into()], true);
    let mut v = row("vital", "Vital");
    (v.kind, v.homepage) = ("synth".into(), "https://vital.audio".into());
    v.hosts = vec!["a.example".into(), "b.example".into()];
    (v.size, v.recipe) = (120, true);
    assert_eq!(sh.rows(&State::default()), [n.clone(), v.clone()]);

    // copied by hand: the second bundle of the recipe gets no row
    for name in [
        "Vital FX.vst3",
        "zeta.vst3",
        "yabridge/Alpha.vst3",
        "deep/er/No.vst3",
    ] {
        sh.put(sh.so(name), "x");
    }
    sh.put(sh.vst3("Hack.vst3/livedevice.json"), "{}");
    v.installed = true;
    let mut a = row("disk:yabridge/Alpha.vst3", "Alpha");
    let mut z = row("disk:zeta.vst3", "zeta");
    (a.installed, z.installed) = (true, true);
    let shown = |plugin: &str, name: &str, count, same| {
        vec![RowPack {
            plugin: plugin.into(),
            name: name.into(),
            source: "user".into(),
            count,
            same,
        }]
    };
    z.packs = shown("zeta", "Mine", 5, 3);
    let mut g = row("packs:Gone", "Gone");
    g.packs = shown("Gone", "Old", 1, 0);
    let mut mine = pack("zeta", "Mine", "user");
    mine.files = [("/a".into(), "".into()), ("/b".into(), "".into())].into();
    mine.same = 3;
    let mut gone = pack("Gone", "Old", "user");
    gone.files = [("/c".into(), "".into())].into();
    let mut half = pack("Gone", "Half", "user");
    half.removing = true;
    let mut state = State {
        packs: vec![mine, gone, half],
        ..State::default()
    };
    let all = [n.clone(), v.clone(), a.clone(), g.clone(), z.clone()];
    assert_eq!(sh.rows(&state), all);
    assert!(!state.needs_restart());

    // ours, with a staged bundle, and one that Add put in
    let ours = |id: &str, name: &str, phase: &str, bundle: String| Plugin {
        id: id.into(),
        name: name.into(),
        phase: phase.into(),
        bundles: [(bundle, String::new())].into(),
        ..Plugin::default()
    };
    state.plugins = vec![
        ours("vital", "Vital", WAITS, sh.in_staged("Vital.vst3")),
        ours("user-zeta", "zeta", READY, sh.vst3("zeta.vst3")),
        ours("user-none", "None", REMOVING, sh.vst3("None.vst3")),
    ];
    (v.phase, v.managed) = (WAITS.into(), true);
    v.missing = missing(
        &["Factory", "muted.io"],
        120,
        &["a.example", "b.example"],
        &[],
    );
    (z.id, z.phase, z.managed) = ("user-zeta".into(), READY.into(), true);
    (n.phase, n.managed) = (REMOVING.into(), true); // a bundle of the recipe, not there any more
    assert_eq!(sh.rows(&state), [n, v, a, g, z]);
    for (phase, need) in [
        (READY, false),
        (RESTART, true),
        (REMOVING, true),
        (WAITS, true),
    ] {
        let plugins = [READY, phase].map(|phase| ours("x", "x", phase, String::new()));
        let state = State {
            plugins: plugins.into(),
            ..State::default()
        };
        assert_eq!(state.needs_restart(), need, "{phase}");
        assert!(state.in_phase(&["other", phase]) && !state.in_phase(&["other"]));
    }
}

/// What Install would download for the sets that are not here.
#[test]
fn rows_missing() {
    let sh = Shop::new();
    let (inside, extra) = ("Factory", "muted.io");
    let mut ours = sh.vital("1", FIRST);
    ours.phase = READY.into();
    for (name, _) in FIRST {
        sh.put(sh.so(name), "x");
        ours.bundles.insert(sh.vst3(name), String::new());
    }
    let numbered = format!("{extra} (2)");
    let set = |name: &str| pack("Vital", name, "recipe");
    let change = |f: &dyn Fn(&mut Plugin)| {
        let mut p = ours.clone();
        f(&mut p);
        vec![p]
    };
    let mine = || change(&|_| {});
    let none = Missing::default;
    let (package, own) = (&["a.example"][..], &["b.example"][..]);
    let both = &["a.example", "b.example"][..];
    let cases: Vec<(&str, Vec<Plugin>, Vec<Pack>, Missing)> = vec![
        ("none", mine(), vec![set(inside), set(extra)], none()),
        (
            "none, one with a number",
            mine(),
            vec![set(inside), set(&numbered)],
            none(),
        ),
        (
            "own address",
            mine(),
            vec![set(inside)],
            missing(&[extra], 20, own, &[]),
        ),
        (
            "in the package",
            mine(),
            vec![set(extra)],
            missing(&[inside], 100, package, &[]),
        ),
        (
            "both",
            mine(),
            vec![],
            missing(&[inside, extra], 120, both, &[]),
        ),
        (
            "the user's own set has the name",
            mine(),
            vec![set(inside), pack("Vital", extra, "user")],
            missing(&[extra], 20, own, &[]),
        ),
        (
            "just installed",
            change(&|p| p.phase = RESTART.into()),
            vec![set(inside)],
            missing(&[extra], 20, own, &[]),
        ),
        // Install brings the plugin again too
        (
            "other version",
            change(&|p| p.version = "0".into()),
            vec![set(inside)],
            missing(&[extra], 120, both, &[]),
        ),
        (
            "put in by Add",
            change(&|p| p.id = "user-vital".into()),
            vec![set(inside)],
            missing(&[extra], 120, both, &[]),
        ),
        (
            "one bundle gone",
            change(&|p| _ = p.bundles.remove(&sh.vst3("Vital FX.vst3"))),
            vec![set(inside)],
            missing(&[extra], 120, both, &[]),
        ),
        // Keep it is an Install
        (
            "leaving",
            change(&|p| p.phase = REMOVING.into()),
            vec![set(inside)],
            missing(&[extra], 20, own, &[]),
        ),
        (
            "leaving, all there",
            change(&|p| p.phase = REMOVING.into()),
            vec![set(inside), set(extra)],
            none(),
        ),
        (
            "no presets missing, other version",
            change(&|p| (p.phase, p.version) = (REMOVING.into(), "0".into())),
            vec![set(inside), set(extra)],
            missing(&[], 100, package, &[]),
        ),
        (
            "one removed by the user",
            change(&|p| p.removed_packs = vec![numbered.clone(), "Old".into()]),
            vec![],
            missing(&[inside, extra], 120, both, &[extra]),
        ),
        (
            "removed, and back",
            change(&|p| p.removed_packs = vec![extra.into()]),
            vec![set(inside), set(extra)],
            none(),
        ),
        ("not ours", vec![], vec![], none()),
        (
            "files gone",
            change(&|p| p.bundles = [("/no/Vital.vst3".into(), String::new())].into()),
            vec![],
            none(),
        ),
    ];
    for (name, plugins, packs, want) in cases {
        if name == "files gone" {
            FIRST.iter().for_each(|(name, _)| sh.remove(sh.vst3(name)));
        }
        let state = State {
            plugins,
            packs,
            ..State::default()
        };
        assert_eq!(sh.rows(&state)[0].missing, want, "{name}");
    }
}

/// A set that is not there shows at once, and one that was removed.
#[test]
fn missing_after_install() {
    let sh = Shop::new();
    sh.install_bare("1", FIRST);
    sh.factory();
    let now = || sh.rows(&sh.state())[0].missing.clone();
    assert_eq!(now(), missing(&["muted.io"], 20, &["b.example"], &[]));
    sh.set_of_recipe("muted.io", &[(TWO, "preset 2")]);
    assert_eq!(now(), Missing::default());
    sh.remove_set("Factory");
    assert_eq!(
        now(),
        missing(&["Factory"], 100, &["a.example"], &["Factory"])
    );
}

/// The page nags about a set that failed, not about one the user removed.
#[test]
fn removed_set_is_remembered() {
    let sh = Shop::new();
    sh.install();
    let removed = || sh.rows(&sh.state())[0].missing.removed.clone();
    sh.remove_set("muted.io");
    assert_eq!(removed(), ["muted.io"]);
    // added and taken back, a job was stopped: that is no removal
    sh.remove_set("Factory");
    let state = sh.state();
    let job = sh.new_job();
    let (_, undo) = sh.set(&job, "More", "recipe", &[(ONE, "more")]);
    assert_eq!(take_back(vec![undo]), "");
    assert_eq!(sh.state(), state);
    // the page asks before Keep it, so the list is there
    sh.mark_remove("vital").unwrap();
    assert_eq!(removed(), ["Factory", "muted.io"]);
    // a set of the user is not remembered
    sh.add("Vital", "Mine", &["A"]);
    sh.remove_set("Mine");
    assert_eq!(removed(), ["Factory", "muted.io"]);
}
