//! The live link in front of a plugin: in, out, a new release of it, and a cut at each step.

use super::super::super::links::{Link, sockets};
use super::super::super::state::STAGED;
use super::*;

const X: &str = "Surge XT.vst3";
const OWN: &str = "Contents/x86_64-linux/Surge XT.so";

/// A plugin that the user copied by hand, and our program.
fn shop() -> Shop {
    let sh = Shop::new();
    sh.put(sh.dir("plugin-link.so"), "ours 1");
    sh.put(sh.top.join("vst3").join(X).join(OWN), "surge");
    let resource = "Contents/Resources/livedevice.json";
    sh.put(sh.top.join("vst3").join(X).join(resource), "device");
    sh
}

fn at(sh: &Shop, folder: &str) -> String {
    let path = sh.top.join(folder).join(OWN);
    fs::read_to_string(path).unwrap_or("-".into())
}

/// Programs in the plugin folder, and beside it.
fn programs(sh: &Shop) -> [String; 2] {
    [
        at(sh, &format!("vst3/{X}")),
        at(sh, &format!("vst3-linked/{X}")),
    ]
}

fn hash(sh: &Shop) -> String {
    hash_at(sh.real_bundle(X).unwrap()).unwrap()
}

#[test]
fn in_and_out() {
    let sh = shop();
    let before = (tree(sh.top.join("vst3")), hash(&sh));
    assert_eq!(sh.links(), Ok(vec![]));
    sh.set_link(X, true).unwrap();
    assert_eq!(programs(&sh), ["surge", "ours 1"]); // Live runs: only beside
    sh.clean();
    let link = |on, is_in| {
        Ok(vec![Link {
            bundle: X.into(),
            on,
            is_in,
            waits: on != is_in,
        }])
    };
    assert_eq!(sh.links(), link(true, false));
    sh.restarted();
    assert_eq!(programs(&sh), ["ours 1", "surge"]);
    assert_eq!(sh.links(), link(true, true));
    assert_eq!(hash(&sh), before.1);
    let bundle = sh.top.join("vst3").join(X);
    let text = fs::read_to_string(bundle.join("Contents/x86_64-linux/link.txt")).unwrap();
    let mut lines = text.lines();
    let real = sh.top.join("vst3-linked").join(X).join(OWN);
    assert_eq!(lines.next(), real.to_str());
    assert_eq!(lines.next(), sockets(X).to_str());
    // the same bundle and hash in scripts/test/links_test.sh
    let known = "34cf47ffec763b25253cc5cea5afaf2d9ab0ab92d63976490f700b348d8eae34";
    assert_eq!(lines.next(), Some(known));
    sh.want_file(bundle.join("Contents/Resources/livedevice.json"), "device");
    // again: nothing moves
    sh.tidied();
    sh.restarted();
    assert_eq!(programs(&sh), ["ours 1", "surge"]);

    sh.set_link(X, false).unwrap();
    assert_eq!(sh.links(), link(false, true));
    sh.restarted();
    sh.tidied();
    assert_eq!((tree(sh.top.join("vst3")), hash(&sh)), before);
    assert_eq!(tree(sh.top.join("vst3-linked")), [""; 0]);
    assert_eq!(sh.links(), Ok(vec![]));
}

/// The store and the uninstaller know it by its mark, also while ours is in front.
#[test]
fn a_windows_plugin_keeps_its_mark() {
    let sh = shop();
    let mark = sh
        .top
        .join("vst3")
        .join(X)
        .join("Contents/push-hack-windows");
    sh.put(mark.clone(), "");
    sh.put(
        sh.top
            .join("vst3")
            .join(X)
            .join("Contents/x86_64-win")
            .join(X),
        "exe",
    );
    sh.set_link(X, true).unwrap();
    sh.restarted();
    assert_eq!(programs(&sh), ["ours 1", "surge"]);
    sh.want_file(mark, "");
    assert!(
        !sh.top
            .join("vst3")
            .join(X)
            .join("Contents/x86_64-win")
            .exists()
    );
}

/// Another version by hand while Live stops: its program has another name.
#[test]
fn ours_stays_out_when_it_would_not_find_the_plugin() {
    let sh = shop();
    sh.set_link(X, true).unwrap();
    let own = sh.top.join("vst3").join(X).join(OWN);
    let other = own.with_file_name("Surge.so");
    let steady = sh.hold(Duration::from_secs(5)).unwrap(); // makes ours ready
    fs::rename(&own, &other).unwrap();
    let done = steady.apply(Instant::now() + Duration::from_secs(60));
    assert_eq!(done.error, "");
    sh.want_file(&other, "surge");
    assert_eq!(programs(&sh), ["-", "ours 1"]);
    fs::rename(&other, &own).unwrap();
    sh.restarted();
    assert_eq!(programs(&sh), ["ours 1", "surge"]);
}

#[test]
fn no_switch_no_folder() {
    let sh = shop();
    sh.restarted();
    sh.tidied();
    assert!(!sh.top.join("vst3-linked").exists());
    want_err(
        sh.set_link("Gone.vst3", true),
        "Gone.vst3 is not in the plugin folder",
    );
    want_err(sh.set_link("../p", true), "../p is not a plugin");
    fs::remove_file(sh.dir("plugin-link.so")).unwrap();
    assert!(sh.set_link(X, true).is_err());
    assert_eq!(sh.links(), Ok(vec![]));
    assert_eq!(programs(&sh), ["surge", "-"]);
}

#[test]
fn a_new_release_of_ours() {
    let mut sh = shop();
    sh.set_link(X, true).unwrap();
    sh.restarted();
    sh.put(sh.dir("plugin-link.so"), "ours 2");
    sh.start();
    assert_eq!(programs(&sh), ["ours 1", "surge"]);
    sh.restarted();
    assert_eq!(programs(&sh), ["ours 2", "surge"]);
    sh.tidied();
    assert!(!sh.top.join(format!("vst3-linked/{X}.new")).exists());
}

const V: &str = "Vital.vst3";

/// A new shop with our program, and Vital in place, before the restart.
fn with_vital() -> Shop {
    let sh = Shop::new();
    sh.put(sh.dir("plugin-link.so"), "ours 1");
    sh.install();
    sh
}

fn switches(sh: &Shop) -> String {
    fs::read_to_string(sh.dir("links.json")).unwrap_or_default()
}

/// Program in the plugin folder, and the maker's.
fn vital(sh: &Shop) -> [String; 2] {
    let read = |path: PathBuf| fs::read_to_string(path).unwrap_or("-".into());
    [read(sh.so(V)), read(sh.real_bundle(V).unwrap().join(SO))]
}

/// One restart brings the plugin and its link. No switch, no file. By hand: nothing.
#[test]
fn on_for_what_we_installed() {
    let sh = with_vital();
    sh.put(sh.top.join("vst3").join(X).join(OWN), "surge");
    sh.restarted();
    assert_eq!(vital(&sh), ["ours 1", "one"]);
    sh.tidied();
    assert_eq!(vital(&sh), ["ours 1", "one"]);
    assert_eq!(programs(&sh), ["surge", "-"]);
    assert_eq!(switches(&sh), "");
    assert!(!sh.links_wait());

    // staged: a new version, whose program has another name
    let job = sh.new_job();
    let other = "Contents/x86_64-linux/Other.so";
    let bundle = sh.put(job.work.join(V).join(other), "two");
    let bundle = bundle.ancestors().nth(3).unwrap().to_owned();
    let p = Plugin {
        id: "vital".into(),
        name: "Vital".into(),
        version: "2".into(),
        ..Plugin::default()
    };
    sh.place(&job, p, &[bundle]).unwrap().keep();
    sh.drop_folder(&job.dir);
    sh.want_phase("vital", STAGED);
    sh.restarted();
    sh.want_file(sh.top.join("vst3").join(V).join(other), "ours 1");
    sh.want_file(sh.real_bundle(V).unwrap().join(other), "two");
    sh.tidied();
    assert_eq!(
        fs::read_dir(sh.top.join("vst3-linked")).unwrap().count(),
        // the plugin and the file that lets plugins behind ours open their editor
        2 + usize::from(sh.top.join("vst3-linked/Vital FX.vst3").exists())
    );
    let editors = sh.top.join("vst3-linked/yabridge.toml");
    assert_eq!(
        fs::read(&editors).unwrap(),
        b"[\"*\"]\neditor_enabled = true\n"
    );
}

#[test]
fn the_editor_file_of_the_user_stays() {
    let sh = with_vital();
    let editors = sh.top.join("vst3-linked/yabridge.toml");
    let _ = fs::remove_file(&editors);
    fs::create_dir_all(sh.top.join("vst3-linked")).unwrap();
    fs::write(&editors, "mine").unwrap();
    sh.tidied();
    sh.set_link(V, false).unwrap();
    sh.restarted();
    sh.tidied();
    assert_eq!(fs::read(&editors).unwrap(), b"mine");
}

#[test]
fn off_stays_off() {
    let mut sh = with_vital();
    sh.set_link(V, false).unwrap();
    assert!(!sh.links_wait());
    sh.restarted();
    sh.tidied();
    sh.start();
    sh.restarted();
    assert_eq!(vital(&sh), ["one", "one"]);
    // on again, and off again: only then the page says that Live must restart
    sh.set_link(V, true).unwrap();
    assert!(sh.links_wait());
    sh.start(); // of Push Manager alone
    assert!(sh.links_wait());
    sh.restarted();
    sh.tidied();
    assert!(!sh.links_wait());
    assert_eq!(vital(&sh), ["ours 1", "one"]);
    sh.set_link(V, false).unwrap();
    assert!(sh.links_wait());
    sh.restarted();
    sh.tidied();
    assert!(!sh.links_wait());
    assert_eq!(vital(&sh), ["one", "one"]);
}

/// The first start of a release with the link: ready at once, in at the next restart, not a word.
#[test]
fn quiet_after_an_update() {
    let mut sh = Shop::new();
    sh.install();
    sh.restarted();
    sh.tidied();
    // of the release before: "on" was all there was
    sh.put(
        sh.dir("links.json"),
        r#"{"on": ["Vital.vst3", "Surge XT.vst3"]}"#,
    );
    sh.put(sh.top.join("vst3").join(X).join(OWN), "surge");
    sh.put(sh.dir("plugin-link.so"), "ours 1");
    let hand = |sh: &Shop| sh.set_link(X, false).unwrap();
    hand(&sh);
    let all = switches(&sh);
    assert_eq!(all, r#"{"off":[],"on":[],"asked":[]}"#);
    sh.start();
    assert_eq!(vital(&sh), ["one", "one"]);
    assert!(!sh.links_wait() && !sh.needs_restart(&sh.state()));
    assert!(sh.links().unwrap().iter().all(|l| !l.waits));
    sh.restarted();
    assert_eq!(vital(&sh), ["ours 1", "one"]);
    assert_eq!(programs(&sh), ["surge", "-"]);
}

/// The plugin goes in, whatever is wrong with the link.
#[test]
fn trouble_with_the_link_only() {
    // no program of ours
    let sh = with_vital();
    fs::remove_file(sh.dir("plugin-link.so")).unwrap();
    sh.restarted();
    sh.tidied();
    assert_eq!(vital(&sh), ["one", "one"]);
    sh.want_phase("vital", READY);

    // a damaged list, while ours is in and a new version waits
    let sh = with_vital();
    sh.restarted();
    sh.tidied();
    sh.install_bare("2", SECOND);
    sh.put(sh.dir("links.json"), "{");
    let _ = sh.restart();
    assert_eq!(vital(&sh), ["two", "two"]);

    // the device of a hack
    let sh = with_vital();
    sh.put(sh.top.join("vst3").join(V).join("livedevice.json"), "{}");
    sh.restarted();
    assert_eq!(vital(&sh), ["one", "one"]);
}

/// A plugin that Push Manager installed: a new version and Remove go to the maker's bundle.
#[test]
fn one_of_ours_changes_behind_the_link() {
    let sh = Shop::new();
    sh.put(sh.dir("plugin-link.so"), "ours 1");
    sh.install();
    sh.restarted();
    sh.set_link("Vital.vst3", true).unwrap();
    sh.restarted();
    sh.want_file(sh.so("Vital.vst3"), "ours 1");
    let p = sh.want_phase("vital", READY);
    assert!(sh.intact(&p, &recipe(), true).is_some());

    sh.install_bare("2", SECOND);
    sh.restarted();
    sh.want_file(sh.so("Vital.vst3"), "ours 1");
    sh.want_file(sh.real_bundle("Vital.vst3").unwrap().join(SO), "two");
    assert_eq!(tree(sh.dir("replaced")), [""; 0]);

    sh.mark_remove("vital").unwrap();
    sh.restarted();
    sh.tidied();
    assert_eq!(tree(sh.top.join("vst3")), [""; 0]);
    assert_eq!(tree(sh.top.join("vst3-linked")), [""; 0]);
    assert_eq!(sh.links(), Ok(vec![]));
}

/// What the user did by hand stays.
#[test]
fn changes_by_hand() {
    // a new version over ours: it is not ours any more, nothing goes
    let sh = shop();
    sh.set_link(X, true).unwrap();
    sh.restarted();
    sh.put(sh.top.join("vst3").join(X).join(OWN), "surge 2");
    sh.set_link(X, false).unwrap();
    sh.restarted();
    sh.tidied();
    assert_eq!(programs(&sh), ["surge 2", "surge"]);

    // ours deleted: off brings the plugin back
    let sh = shop();
    sh.set_link(X, true).unwrap();
    sh.restarted();
    sh.remove(sh.top.join("vst3").join(X));
    sh.set_link(X, false).unwrap();
    sh.restarted();
    assert_eq!(programs(&sh), ["surge", "-"]);
}

#[test]
fn no_time_no_change() {
    let sh = shop();
    sh.set_link(X, true).unwrap();
    let done = sh.hold(Duration::ZERO).unwrap().apply(Instant::now());
    assert_eq!(done.error, "no time left");
    assert_eq!(programs(&sh), ["surge", "ours 1"]);
}

/// At each step of each part: the maker's bundle is whole and found, Live finds a whole one, and one more
/// restart brings the end.
#[test]
fn cut_at_each_step() {
    type Part = (&'static str, fn(&Shop), fn(&Shop), [&'static str; 2]);
    let on = |sh: &Shop| {
        sh.set_link(X, true).unwrap();
        sh.restarted();
    };
    let newer = |sh: &Shop| {
        sh.set_link(X, true).unwrap();
        sh.restarted();
        sh.put(sh.dir("plugin-link.so"), "ours 2");
    };
    let all: [Part; 3] = [
        ("on", |_| {}, on, ["ours 1", "surge"]),
        (
            "off",
            on,
            |sh| {
                let _ = sh.set_link(X, false);
                let _ = sh.restart();
                let _ = sh.tidy();
            },
            ["surge", "-"],
        ),
        (
            "newer",
            newer,
            |sh| {
                let _ = sh.tidy();
                let _ = sh.restart();
                let _ = sh.tidy();
            },
            ["ours 2", "surge"],
        ),
    ];
    for (name, before, act, end) in all {
        let sh = shop();
        before(&sh);
        let steps = cut::steps(|| act(&sh)).1.len();
        assert!(steps > 2);
        for how in [How::Kill, How::Power] {
            for n in 1..=steps {
                let at = format!("{name}, {how:?} at {n} of {steps}");
                let mut sh = shop();
                let real = hash(&sh);
                before(&sh);
                let store = sh.store.take().unwrap();
                let part = sh.part(store);
                let done = cut::at(how, n, move || act(&part)).0;
                assert!(done.is_none(), "{at}");
                sh.open_with(no_sync());
                assert_eq!(hash(&sh), real, "{at}");
                // Live starts now
                let [live, _] = programs(&sh);
                assert!(
                    ["surge", "ours 1", "ours 2"].contains(&&live[..]),
                    "{at}: {live}"
                );
                sh.start();
                // the switch as it was before, or as it is after
                if name == "on" && sh.links() == Ok(vec![]) {
                    sh.set_link(X, true).unwrap();
                }
                if name == "off" {
                    sh.set_link(X, false).unwrap();
                }
                sh.restarted();
                sh.tidied();
                assert_eq!(programs(&sh), end, "{at}");
                assert_eq!(hash(&sh), real, "{at}");
                sh.clean();
            }
        }
    }
}
