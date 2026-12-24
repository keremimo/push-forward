//! The live link in front of a plugin: in, out, a new release of it, and a cut at each step.

use super::super::super::links::{Link, sockets};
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

/// Another version by hand, after the switch: its program has another name.
#[test]
fn ours_stays_out_when_it_would_not_find_the_plugin() {
    let sh = shop();
    sh.set_link(X, true).unwrap();
    let own = sh.top.join("vst3").join(X).join(OWN);
    let other = own.with_file_name("Surge.so");
    fs::rename(&own, &other).unwrap();
    sh.restarted();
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
