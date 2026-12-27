//! The promise: after a cut at any point (kill, power, our own end, one error) the state is the old
//! or the new one, each file in it is there and whole, and no file of the user has changed or gone.
//! Each job is cut before each of its steps, and the start after it before each of its steps too.

use super::*;

type Act = fn(&Shop) -> Result<(), String>;

struct Case {
    name: &'static str,
    /// What is there before.
    before: fn(&Shop),
    act: Act,
    /// While Live is stopped: one more restart after the cut must bring the end.
    restart: bool,
    /// What `act` takes back in its second half: a cut there can leave it as it was.
    first: Option<Act>,
}

const CASES: &[Case] = &[
    Case {
        name: "install",
        before: |_| {},
        act: |sh| place(sh, "1", FIRST),
        restart: false,
        first: None,
    },
    Case {
        name: "install, taken back",
        before: |_| {},
        act: |sh| taken_back(sh, "1", FIRST),
        restart: false,
        first: Some(|sh| place(sh, "1", FIRST)),
    },
    Case {
        name: "replace: a new version is staged",
        before: |sh| {
            sh.install();
            sh.restarted();
        },
        act: |sh| place(sh, "2", SECOND),
        restart: false,
        first: None,
    },
    Case {
        name: "replace a version that waits",
        before: |sh| {
            sh.put(sh.so("Vital.vst3"), "by hand");
            sh.put(sh.so("Vital FX.vst3"), "by hand too"); // else the start puts that one in
            sh.install();
        },
        act: |sh| place(sh, "2", SECOND),
        restart: false,
        first: None,
    },
    Case {
        name: "replace, taken back",
        before: |sh| {
            sh.install();
            sh.restarted();
        },
        act: |sh| taken_back(sh, "2", SECOND),
        restart: false,
        first: Some(|sh| place(sh, "2", SECOND)),
    },
    Case {
        name: "restart: replace",
        before: |sh| {
            sh.install();
            sh.restarted();
            sh.install_bare("2", SECOND);
        },
        act: restart,
        restart: true,
        first: None,
    },
    Case {
        name: "restart: manage",
        before: |sh| {
            sh.put(sh.so("Vital.vst3"), "by hand");
            sh.put(sh.so("Vital FX.vst3"), "by hand too");
            sh.install();
        },
        act: restart,
        restart: true,
        first: None,
    },
    Case {
        name: "restart: replace what the user changed",
        before: |sh| {
            sh.install();
            sh.restarted();
            sh.install_bare("2", SECOND);
            sh.put(sh.so("Vital.vst3"), "changed");
        },
        act: restart,
        restart: true,
        first: None,
    },
    Case {
        name: "restart: remove",
        before: |sh| {
            sh.install();
            sh.restarted();
            sh.put(sh.so("Vital.vst3"), "changed");
            sh.add_files("Mine", &[(ONE, "preset 1"), ("Mine.vstpreset", "mine")]);
            sh.mark_remove("vital").unwrap();
        },
        act: restart,
        restart: true,
        first: None,
    },
    Case {
        name: "restart: drop",
        before: |sh| {
            sh.install();
            sh.restarted();
            sh.install_bare("2", LONE);
        },
        act: restart,
        restart: true,
        first: None,
    },
    Case {
        name: "remove: only marked",
        before: |sh| sh.install(),
        act: |sh| sh.mark_remove("vital").map(drop),
        restart: false,
        first: None,
    },
    Case {
        name: "tidy",
        before: |sh| {
            sh.install();
            sh.restarted();
            sh.add_files("Mine", &[(ONE, "preset 1")]);
            sh.install_bare("2", SECOND);
            sh.restarted();
            sh.mark_remove("vital").unwrap();
            sh.restarted();
        },
        act: |sh| match sh.tidy().error {
            e if e.is_empty() => Ok(()),
            e => Err(e),
        },
        restart: false,
        first: None,
    },
    Case {
        name: "add a set",
        before: |sh| {
            sh.factory();
            sh.put(sh.preset("Vital/Mine/a.vstpreset"), "the user's own");
        },
        act: |sh| set(sh).map(drop),
        restart: false,
        first: None,
    },
    Case {
        name: "add a set, taken back",
        before: |sh| sh.factory(),
        act: |sh| set(sh)?.run(),
        restart: false,
        first: Some(|sh| set(sh).map(drop)),
    },
    Case {
        name: "add a set, all of it is there",
        before: |sh| sh.factory(),
        act: |sh| {
            let job = sh.try_job()?;
            let (p, from) = sh.sorted(&job, "Same", "user", &[(ONE, "preset 1")]);
            sh.add_pack(&job, p, &from).map(drop)
        },
        restart: false,
        first: None,
    },
    Case {
        name: "remove a set with shares",
        before: |sh| {
            sh.install_bare("1", FIRST);
            let files = &[(ONE, "preset 1"), (TWO, "preset 2"), ("C.vstpreset", "3")];
            sh.set_of_recipe("Factory", files);
            sh.add_files("Mine", &[(ONE, "preset 1"), ("Mine.vstpreset", "mine")]);
            sh.put(sh.preset("Vital/Factory/C.vstpreset"), "changed");
        },
        act: |sh| sh.remove_pack("Vital", "Factory").map(drop),
        restart: false,
        first: None,
    },
    Case {
        name: "finish a set",
        before: |sh| {
            super::packs::unrename(sh, &sh.add("Vital", "P", &["A"]));
            sh.put(sh.preset("Vital/P/own.vstpreset"), "the user's own");
        },
        act: |sh| sh.finish(),
        restart: false,
        first: None,
    },
];

fn place(sh: &Shop, version: &str, bundles: Files) -> Result<(), String> {
    let job = sh.try_job()?;
    sh.place_as(&job, sh.vital(version, bundles), bundles)
        .map(drop)
}

fn taken_back(sh: &Shop, version: &str, bundles: Files) -> Result<(), String> {
    let job = sh.try_job()?;
    sh.place_as(&job, sh.vital(version, bundles), bundles)?
        .run()
}

fn set(sh: &Shop) -> Result<Undo, String> {
    let job = sh.try_job()?;
    let files = &[(ONE, "preset 1"), (TWO, "a"), ("B.vstpreset", "b")];
    let (p, from) = sh.sorted(&job, "Mine", "user", files);
    sh.add_pack(&job, p, &from).map(|(_, undo)| undo)
}

fn restart(sh: &Shop) -> Result<(), String> {
    match sh.restart().error {
        e if e.is_empty() => Ok(()),
        e => Err(e),
    }
}

/// Path and content of all files below these folders.
fn contents(sh: &Shop, folders: &[&str]) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    for folder in folders {
        for name in tree(sh.top.join(folder)) {
            let path = sh.top.join(folder).join(name);
            if path.is_file() {
                all.insert(disk::text(&path), fs::read_to_string(&path).unwrap());
            }
        }
    }
    all
}

/// What is not ours by the state: not listed, or with another hash.
fn of_the_user(sh: &Shop) -> BTreeMap<String, String> {
    let state = sh.state();
    let mut all = contents(sh, &["vst3", "library", "p/replaced"]);
    if let Some(p) = &state.pending {
        all.retain(|path, _| !path.contains(&p.folder));
    }
    for (path, hash) in state.packs.iter().flat_map(|p| &p.files) {
        if all.get(path).is_some_and(|data| hash_of(data) == *hash) {
            all.remove(path);
        }
    }
    for (bundle, hash) in state.plugins.iter().flat_map(|p| &p.bundles) {
        if hash_at(bundle).is_ok_and(|now| now == *hash) {
            all.retain(|path, _| !path.starts_with(&format!("{bundle}/")));
        }
    }
    all
}

struct Known {
    old: State,
    /// After the next start.
    new: State,
    first: State,
    /// The user's, before.
    mine: BTreeMap<String, String>,
}

/// After a cut and a start.
#[track_caller]
fn whole(sh: &Shop, known: &Known, at: &str) {
    let state = sh.state();
    for p in &state.packs {
        for (path, hash) in &p.files {
            let data = fs::read_to_string(path).unwrap_or_else(|e| panic!("{at}: {path}: {e}"));
            let changed = known.mine.get(path) == Some(&data);
            assert!(changed || hash_of(&data) == *hash, "{at}: {path}: {data}");
        }
    }
    // one that leaves can be out already: the next restart forgets it
    let leaves = |p: &Plugin, path: &String| p.phase == REMOVING || p.drop.contains(path);
    let bundles = state.plugins.iter().flat_map(|p| {
        let all = p.bundles.iter();
        all.filter(move |(path, _)| !leaves(p, path) || Path::new(path).exists())
    });
    for (path, hash) in bundles {
        let now = hash_at(path).unwrap_or_else(|e| panic!("{at}: {path}: {e:?}"));
        let changed = known.mine.contains_key(&format!("{path}/{SO}"));
        assert!(changed || now == *hash, "{at}: {path}");
    }
    // where it was, or for a bundle: in replaced/
    let kept = contents(sh, &["p/replaced"]);
    for (path, data) in &known.mine {
        let there = fs::read_to_string(path).is_ok_and(|now| now == *data);
        let moved = path.contains("/vst3/") && kept.values().any(|now| now == data);
        assert!(there || moved, "{at}: {path} of the user: {data}");
    }
    // each place that had a bundle has a whole one, and ours is still ours
    for p in &known.old.plugins {
        let new = known.new.plugins.iter().find(|q| q.id == p.id);
        let stays = |path: &&String| {
            path.contains("/vst3/") && new.is_some_and(|q| q.bundles.contains_key(*path))
        };
        for path in p.bundles.keys().filter(stays) {
            assert!(hash_at(path).is_ok(), "{at}: {path} is empty");
            let mut now = state.plugins.iter();
            assert!(
                now.any(|q| q.bundles.contains_key(path)),
                "{at}: {path} is forgotten"
            );
        }
    }
    let left: Vec<_> = tree(sh.preset_root())
        .into_iter()
        .filter(|name| name.contains(".push-hack-new"))
        .collect();
    assert_eq!(left, [""; 0], "{at}");
    let jobs = tree(sh.dir("tmp"));
    assert!(
        !jobs.iter().any(|name| !name.starts_with("trash-")),
        "{at}: {jobs:?}"
    );
}

/// Before the next start: Live starts now, and finds a bundle in each place that had one. A step that
/// has begun ends, and an old one comes back if the new one cannot go in.
#[track_caller]
fn never_empty(sh: &Shop, known: &Known, at: &str) {
    let programs = known.mine.keys().filter(|path| path.contains("/vst3/"));
    let mine = programs.map(|path| path.strip_suffix(&format!("/{SO}")).unwrap().to_owned());
    let staged = known.old.plugins.iter().filter(|p| p.phase != REMOVING);
    let ours = staged.flat_map(|p| p.bundles.keys().filter(|path| !p.drop.contains(path)));
    for path in mine.chain(ours.cloned()) {
        if path.contains("/vst3/") && Path::new(&path).starts_with(&sh.top) {
            assert!(hash_at(&path).is_ok(), "{at}: {path} is empty");
        }
    }
}

/// Without what the order of two bundles or of the sets says.
fn same(a: &State, b: &State) -> bool {
    let sorted = |state: &State| {
        let mut state = state.clone();
        state.packs.sort_by(|a, b| a.name.cmp(&b.name));
        state
    };
    sorted(a) == sorted(b)
}

fn is_known(state: &State, known: &Known, case: &Case) -> bool {
    if [&known.old, &known.new, &known.first]
        .iter()
        .any(|k| same(state, k))
    {
        return true;
    }
    // Two more, both told in the plan. Bundles that had not gone in yet are lost, or half of a new
    // plugin was in: the entry has only what is in the plugin folder, and Install does it again
    let mut left = state.clone();
    let back = |p: &Plugin| {
        let mut bundles = p.bundles.keys();
        p.version.is_empty() && bundles.all(|path| path.contains("/vst3/"))
    };
    left.plugins.retain(|p| !back(p));
    let half = |p: &Plugin| {
        let new = known.new.plugins.iter().find(|q| q.id == p.id);
        let new = new.or(known.old.plugins.first());
        (p.phase == RESTART || case.restart && !p.drop.is_empty())
            && new.is_none_or(|q| {
                let mut stays = p.bundles.iter().filter(|(path, _)| !p.drop.contains(path));
                stays.all(|(path, hash)| q.bundles.get(path) == Some(hash))
            })
    };
    left.plugins.retain(|p| !half(p));
    if !case.restart {
        return left.plugins.is_empty() && same(&left, &without_plugins(&known.new));
    }
    // one of two bundles is in, the other one waits
    left.plugins.is_empty()
        || left
            .plugins
            .iter()
            .all(|p| p.phase == WAITS || p.phase == REMOVING)
}

fn without_plugins(state: &State) -> State {
    State {
        plugins: Vec::new(),
        ..state.clone()
    }
}

/// All that must hold at the next start, and that a second one changes nothing.
#[track_caller]
fn check(sh: &mut Shop, known: &Known, case: &Case, at: &str) {
    sh.start();
    whole(sh, known, at);
    let state = sh.state();
    assert!(
        is_known(&state, known, case),
        "{at}: {state:#?}\nold {:#?}\nnew {:#?}",
        known.old,
        known.new
    );
    let all = contents(sh, &["p", "vst3", "library"]);
    sh.start();
    assert_eq!(
        contents(sh, &["p", "vst3", "library"]),
        all,
        "{at}: a second start"
    );
    if case.restart {
        (case.act)(sh).unwrap();
        sh.start();
        let state = sh.state();
        assert!(
            same(&state, &known.new),
            "{at}: {state:#?}\nnew {:#?}",
            known.new
        );
        whole(sh, known, at);
    }
}

/// A new shop, ready for the job.
fn ready(case: &Case) -> Shop {
    let sh = Shop::new();
    (case.before)(&sh);
    sh
}

fn known(case: &Case) -> (Known, usize) {
    let mut sh = ready(case);
    let (old, mine, top) = (sh.state(), of_the_user(&sh), disk::text(&sh.top));
    let (done, steps) = cut::steps(|| (case.act)(&sh));
    done.unwrap_or_else(|e| panic!("{}: {e}", case.name));
    sh.start();
    let new = sh.state();
    let first = match case.first {
        Some(first) => {
            let sh = ready(case);
            first(&sh).unwrap();
            state_in(sh.state(), &sh.top, &top)
        }
        None => new.clone(),
    };
    let known = Known {
        old,
        new,
        first,
        mine,
    };
    check(&mut sh, &known, case, case.name);
    (known.to(&sh.top, "TOP"), steps.len())
}

/// With paths in another folder.
fn state_in(state: State, from: &Path, to: &str) -> State {
    let text = String::from_utf8(state.write()).unwrap();
    State::read(text.replace(from.to_str().unwrap(), to).as_bytes()).unwrap()
}

impl Known {
    /// With paths in another folder.
    fn to(&self, from: &Path, to: &str) -> Known {
        let state = |state: &State| state_in(state.clone(), from, to);
        let mine = self.mine.iter();
        let path = |path: &str| path.replace(from.to_str().unwrap(), to);
        Known {
            old: state(&self.old),
            new: state(&self.new),
            first: state(&self.first),
            mine: mine.map(|(at, data)| (path(at), data.clone())).collect(),
        }
    }

    /// For another shop.
    fn of(&self, sh: &Shop) -> Known {
        self.to(Path::new("TOP"), sh.top.to_str().unwrap())
    }
}

/// The job in a shop, cut before step `n`. Gives what it said: None, it was killed.
fn cut_job(sh: &mut Shop, case: &Case, how: How, n: usize) -> Option<Result<(), String>> {
    let store = sh.store.take().unwrap();
    let part = sh.part(store);
    let act = case.act;
    cut::at(how, n, move || act(&part)).0
}

/// Each case on a thread of its own, all at once: a case has its own folder, and a cut belongs to the
/// thread that asked for it (`cut`). One after the other they took a minute.
fn all_at_once(cases: &[&'static Case], f: impl Fn(&'static Case) + Sync) {
    std::thread::scope(|s| {
        for &case in cases {
            let f = &f;
            s.spawn(move || f(case));
        }
    });
}

fn each(from: usize, to: usize, how: How) {
    let cases: Vec<_> = CASES[from..to].iter().collect();
    all_at_once(&cases, |case| {
        let (all, steps) = known(case);
        assert!(steps > 2, "{}", case.name);
        println!("{how:?}: {}, {steps} steps", case.name);
        for n in 1..=steps {
            let at = format!("{how:?} {}: {n} of {steps}", case.name);
            let mut sh = ready(case);
            let known = all.of(&sh);
            let done = cut_job(&mut sh, case, how, n);
            assert_eq!(
                done.is_none(),
                matches!(how, How::Kill | How::Power),
                "{at}"
            );
            if done.is_some() {
                never_empty(&sh, &known, &at);
            }
            check(&mut sh, &known, case, &at);
        }
    });
}

const N: usize = CASES.len();

#[test]
fn killed_at_each_step() {
    each(0, N, How::Kill);
}

#[test]
fn power_goes_at_each_step() {
    each(0, N, How::Power);
}

#[test]
fn go_ends_at_each_step() {
    each(0, N, How::Closed);
}

#[test]
fn an_error_at_each_step() {
    each(0, N, How::Fail);
}

/// An error, and Push Manager goes on: the job has taken its work back by itself.
#[test]
fn an_error_is_taken_back_at_once() {
    for case in CASES
        .iter()
        .filter(|c| !c.restart && !c.name.contains("taken back"))
    {
        let (all, steps) = known(case);
        for n in 1..=steps {
            let at = format!("{}: {n} of {steps}", case.name);
            let sh = ready(case);
            let known = all.of(&sh);
            let (done, _) = cut::at(How::Fail, n, || (case.act)(&sh));
            let mut now = sh.state();
            let want = match done.unwrap() {
                Ok(()) => &known.new,
                Err(_) => &known.old,
            };
            let goes_on = ["tidy", "remove a set with shares", "finish a set"]; // the next look
            if goes_on.contains(&case.name) {
                sh.cleaned();
                now = sh.state();
                assert!(same(&now, &known.new) || same(&now, want), "{at}: {now:#?}");
            } else if now.pending.is_some() {
                sh.finish().unwrap(); // the note is left, the next change does this
                now = sh.state();
                assert!(same(&now, &known.new) || same(&now, want), "{at}: {now:#?}");
            } else {
                assert!(same(&now, want), "{at}: {now:#?}\nwant {want:#?}");
            }
        }
    }
}

/// Killed, and at the start after it again, before each step of that.
#[test]
fn killed_again_at_the_start() {
    let cases: Vec<_> = CASES.iter().collect();
    all_at_once(&cases, |case| {
        let (all, steps) = known(case);
        for n in 1..=steps {
            for again in 1.. {
                let at = format!("{}: {n} of {steps}, then {again}", case.name);
                let mut sh = ready(case);
                let known = all.of(&sh);
                cut_job(&mut sh, case, How::Kill, n);
                sh.open_with(no_sync());
                let store = sh.store.take().unwrap();
                let (done, _) = cut::at(How::Power, again, move || {
                    let _ = store.fill_empty();
                    let _ = store.clean_up();
                });
                check(&mut sh, &known, case, &at);
                if done.is_some() {
                    break;
                }
            }
        }
    });
}
