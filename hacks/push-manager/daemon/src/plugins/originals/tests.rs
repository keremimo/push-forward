use super::super::add::tests::adds;
use super::super::disk::cut;
use super::super::job::tests::{Bench, PRESET1, PRESET2, classes};
use super::super::store::tests::shop::{SO, tree};
use super::*;
use crate::run::Stop;
use std::os::unix::fs::symlink;
use std::sync::Arc;

const VITAL: &str = PLACES[0].class;
const ONE_FILE: &str = "vital/Mine/Presets/Bass/One.vital";
const TWO_FILE: &str = "vital/Mine/Presets/Pad/Two.vital";

/// Without spaces, as the converter keeps it.
fn short(preset: &str) -> String {
    preset.replace("\": ", "\":").replace(", ", ",")
}

impl Bench {
    fn home(&self, name: &str) -> PathBuf {
        self.paths().vst3.parent().unwrap().join(name)
    }

    fn share(&self, name: &str) -> PathBuf {
        self.home(".local/share").join(name)
    }

    fn sets(&self) -> Vec<Set> {
        self.load_sets().unwrap()
    }

    /// Vital, and a set with two presets.
    fn vital_and_set(&self) {
        let so = format!("Vital.vst3/{SO}");
        adds(self, &[(&so, b"x")]);
        let files = [("Mine/One.vital", PRESET1), ("Mine/Two.vital", PRESET2)];
        let done = adds(self, &files.map(|(name, data)| (name, data.as_bytes())));
        assert_eq!(done.packs, ["Mine"], "{:?}", done.notes);
        assert_eq!(done.notes, ["Vital: 2 presets added."]);
    }

    /// As an older release left it.
    fn forget(&self) {
        self.save_sets(&[]).unwrap();
    }

    fn way_over(&self) {
        for p in self.without_originals() {
            old_pack(self.order(&Stop::default()), &p).unwrap();
        }
        self.clean();
    }
}

#[test]
fn a_set_goes_to_the_plugin_and_away() {
    let sh = Bench::new();
    // a file of the user has the name of one of ours
    sh.put(sh.share(TWO_FILE), "mine");
    sh.vital_and_set();
    sh.want_file(sh.share(ONE_FILE), &short(PRESET1));
    sh.want_file(sh.share(TWO_FILE), "mine");
    let sets = sh.sets();
    assert_eq!((sets.len(), sets[0].with), (1, true));
    let one = disk::text(&sh.share(ONE_FILE));
    assert_eq!(sets[0].files.keys().collect::<Vec<_>>(), [&one]);
    assert!(sh.without_originals().is_empty());

    assert_eq!(sh.remove_pack("Vital", "Mine"), Ok(Some(0)));
    sh.tidy_originals();
    assert_eq!(sh.sets(), []);
    let left = ["Mine", "Mine/Presets", "Mine/Presets/Pad"];
    let left = [&left[..], &["Mine/Presets/Pad/Two.vital"]].concat();
    assert_eq!(tree(sh.share("vital")), left);
}

#[test]
fn a_changed_file_stays() {
    let sh = Bench::new();
    sh.vital_and_set();
    sh.put(sh.share(ONE_FILE), "changed");
    sh.remove_pack("Vital", "Mine").unwrap();
    sh.tidy_originals();
    sh.want_file(sh.share(ONE_FILE), "changed");
    assert!(!sh.share(TWO_FILE).exists());
    assert_eq!(sh.sets(), []);
}

/// The set stays in the User Library when its plugin goes.
#[test]
fn they_go_with_the_plugin_and_come_back() {
    let sh = Bench::new();
    sh.vital_and_set();
    let old = sh.state();
    sh.write(&State {
        plugins: Vec::new(),
        ..old.clone()
    });
    sh.tidy_originals();
    assert_eq!(tree(sh.share("vital")), [""; 0]);
    assert!(sh.sets()[0].away && sh.without_originals().is_empty());
    sh.write(&old);
    sh.tidy_originals();
    sh.way_over();
    sh.want_file(sh.share(ONE_FILE), &short(PRESET1));
}

/// Remove, one restart: the link and the plugin while Live is stopped, the originals when it is back.
#[test]
fn remove_takes_the_link_the_plugin_and_then_them() {
    let sh = Bench::new();
    sh.put(sh.dir("plugin-link.so"), "link");
    sh.vital_and_set();
    sh.restarted();
    sh.tidied();
    sh.want_file(sh.so("Vital.vst3"), "link");
    let id = sh.state().plugins[0].id.clone();
    sh.mark_remove(&id).unwrap();
    sh.tidy_originals();
    sh.restarted();
    assert_eq!(tree(sh.home("vst3")), [""; 0]);
    assert!(sh.share(ONE_FILE).exists());
    sh.tidied();
    assert_eq!(tree(sh.home("vst3-linked")), [""; 0]);
    sh.tidy_originals();
    assert_eq!(tree(sh.share("vital")), [""; 0]);
    assert!(sh.sets()[0].away);
}

#[test]
fn the_way_over_leaves_what_is_there() {
    let sh = Bench::new();
    sh.vital_and_set();
    // by hand under another name: not ours, and no second file
    let by_hand = sh.share("vital/Mine/Presets/By hand.vital");
    fs::rename(sh.share(ONE_FILE), &by_hand).unwrap();
    fs::remove_dir(sh.share("vital/Mine/Presets/Bass")).unwrap();
    fs::remove_file(sh.share(TWO_FILE)).unwrap();
    sh.put(sh.share("vital/Vital Presets/Presets/Old.vital"), PRESET1);
    sh.forget();
    sh.way_over();
    let two = sh.share(TWO_FILE);
    sh.want_file(&two, &short(PRESET2));
    assert!(!sh.share(ONE_FILE).exists());
    let sets = sh.sets();
    let files: Vec<_> = sets[0].files.keys().collect();
    assert_eq!((files, sets[0].done), (vec![&disk::text(&two)], true));

    sh.remove_pack("Vital", "Mine").unwrap();
    sh.tidy_originals();
    sh.want_file(&by_hand, &short(PRESET1));
    let left = tree(sh.share("vital"));
    assert_eq!(left.last().unwrap(), "Vital Presets/Presets/Old.vital");
    assert!(!two.exists());
}

/// Cut before each step: the next start finishes the set by itself, with the same end.
#[test]
fn after_a_cut_the_rest_comes() {
    let sh = Bench::new();
    sh.vital_and_set();
    let p = sh.state().packs[0].clone();
    let whole = (tree(sh.share("vital")), sh.sets());
    let fresh = || {
        sh.clean();
        sh.forget();
        fs::remove_dir_all(sh.share("vital")).unwrap();
        sh.order(&Stop::default())
    };
    let order = fresh();
    let ((), steps) = cut::steps(|| old_pack(order, &p).unwrap());
    let mut half = 0;
    for how in [cut::How::Kill, cut::How::Fail] {
        for at in 1..=steps.len() {
            let order = fresh();
            let _ = cut::at(how, at, || old_pack(order, &p));
            // as a start does
            for job in fs::read_dir(sh.dir("tmp")).unwrap().flatten() {
                fs::remove_dir_all(job.path()).unwrap();
            }
            half += usize::from(sh.sets().iter().any(|set| !set.done));
            sh.way_over();
            assert_eq!((tree(sh.share("vital")), sh.sets()), whole, "{how:?} {at}");
        }
    }
    assert!(half > 3, "{half}");
    // the user takes one away
    fs::remove_file(sh.share(ONE_FILE)).unwrap();
    sh.way_over();
    old_pack(sh.order(&Stop::default()), &p).unwrap();
    assert!(!sh.share(ONE_FILE).exists() && sh.share(TWO_FILE).exists());
}

#[test]
fn never_through_a_link() {
    let sh = Bench::new();
    let away = sh.home("elsewhere");
    fs::create_dir_all(&away).unwrap();
    fs::create_dir_all(sh.share("")).unwrap();
    symlink(&away, sh.share("vital")).unwrap();
    sh.vital_and_set();
    assert_eq!(tree(&away), [""; 0]);
    // also not when the link comes later
    fs::remove_file(sh.share("vital")).unwrap();
    sh.forget();
    sh.way_over();
    fs::rename(sh.share("vital"), away.join("vital")).unwrap();
    symlink(away.join("vital"), sh.share("vital")).unwrap();
    sh.remove_pack("Vital", "Mine").unwrap();
    sh.tidy_originals();
    assert!(away.join(ONE_FILE).exists());
}

/// A record that we cannot read: nothing goes, nothing comes.
#[test]
fn a_bad_record() {
    let sh = Bench::new();
    sh.vital_and_set();
    fs::write(sh.dir(FILE), "{").unwrap();
    sh.tidy_originals();
    assert!(sh.without_originals().is_empty());
    sh.want_file(sh.share(ONE_FILE), &short(PRESET1));
    sh.want_file(sh.dir(FILE), "{");
}

#[test]
fn a_stopped_add_leaves_nothing() {
    let sh = Bench::new();
    sh.vital_and_set();
    let p = sh.state().packs[0].clone();
    sh.forget();
    fs::remove_dir_all(sh.share("vital")).unwrap();
    let done = run(sh.order(&Stop::default()), None, |work| {
        work.originals(&p, true)?;
        assert!(sh.share(ONE_FILE).exists());
        Err("no".into())
    });
    assert_eq!(done, Err("no".into()));
    assert_eq!(
        (tree(sh.share("vital")), sh.sets()),
        (Vec::new(), Vec::new())
    );
}

fn fxp(name: &str) -> Vec<u8> {
    let mut all = b"CcnK\0\0\0\0FPCh\0\0\0\x01cjs3\0\0\0\x01\0\0\0\x01".to_vec();
    all.extend(name.as_bytes());
    all.resize(56, 0);
    all.extend(32u32.to_be_bytes());
    all.extend(b"sub3");
    all.resize(92, 0);
    all
}

#[test]
fn all_data_of_surge() {
    let mut sh = Bench::new();
    sh.looks = Arc::new(|_| Ok(classes(&[SURGE])));
    let so = format!("deb/lib/Surge XT.vst3/{SO}");
    let factory = "deb/usr/share/surge-xt/patches_factory/Bass/Deep.fxp";
    let wave = "deb/usr/share/surge-xt/wavetables/a.wt";
    let done = adds(&sh, &[(&so, b"x"), (factory, &fxp("Deep")), (wave, b"w")]);
    assert_eq!((done.packs.len(), done.plugins.len()), (1, 1), "{done:?}");
    let data = sh.share("surge-xt");
    assert_eq!(
        fs::read(data.join("patches_factory/Bass/Deep.fxp")).unwrap(),
        fxp("Deep")
    );
    sh.want_file(data.join("wavetables/a.wt"), "w");
    // it has the factory's patches already, not those of the user
    let patches = sh.home("Documents/Surge XT/Patches");
    assert!(!patches.exists());
    let other = fxp("Deep").into_iter().chain([0]).collect::<Vec<_>>();
    let mut other = other;
    other[59] = 33;
    adds(&sh, &[("Own/Lead/Loud.fxp", &other)]);
    assert_eq!(
        fs::read(patches.join("Own/Lead/Loud.fxp")).unwrap().len(),
        93
    );

    let state = sh.state();
    sh.write(&State {
        plugins: Vec::new(),
        ..state
    });
    sh.tidy_originals();
    assert!(!data.exists() && !patches.join("Own").exists() && patches.exists());
}

#[test]
fn presets_on_the_windows_drive() {
    let class = PLACES[2].class;
    let mut sh = Bench::new();
    sh.looks = Arc::new(move |_| Ok(classes(&[class])));
    adds(&sh, &[(&format!("Super.vst3/{SO}"), b"x")]);
    let one = br#"<ValhallaSupermassive presetName="Sky" a="1"/>"#;
    let two = br#"<ValhallaSupermassive presetName="Sea" a="2"/>"#;
    // no drive: nothing, and it is asked again later
    adds(&sh, &[("My/Sky.vpreset", one), ("My/Sea.vpreset", two)]);
    assert_eq!(sh.sets(), []);
    let drive = sh.home("windows-plugins/prefix/drive_c/ProgramData");
    let presets = drive.join("Valhalla DSP, LLC/ValhallaSupermassive/Presets");
    fs::create_dir_all(presets.join("Factory/A")).unwrap();
    fs::write(presets.join("Factory/A/Sky.vpreset"), one).unwrap();
    sh.way_over();
    let mine = tree(presets.join("User/My"));
    assert_eq!(mine, ["Sea.vpreset"]);
    assert_eq!(sh.sets()[0].files.len(), 1);
}

#[test]
fn paths_of_a_helper() {
    for good in ["a.vital", "Presets/Bass/One.vital"] {
        assert!(is_plain(good), "{good}");
    }
    for bad in [
        "",
        "/a",
        "a/../b",
        "a//b",
        ".ssh/a",
        "a/.b",
        "a/b/c/d/e",
        "a\0",
    ] {
        assert!(!is_plain(bad), "{bad}");
    }
    assert!(place_of(VITAL).is_some() && place_of("0").is_none());
}
