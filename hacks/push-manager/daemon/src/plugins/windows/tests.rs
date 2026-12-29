//! Windows plugins with a made-up Wine, and helpers that do not load anything.

use super::super::add::tests::adds;
use super::super::install::install;
use super::super::job::tests::{Bench, PRESET1, did, notes, zipped};
use super::super::recipe::{Package, Presets, Recipe};
use super::super::state::Plugin;
use super::super::store::Steady;
use super::super::store::tests::shop::{Shop, VITAL, hash_at, no_sync, tree};
use super::*;
use crate::winplugins::{Moment, Own, Wish};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

type Files = Vec<(String, Vec<u8>)>;

/// What it was asked, and what it answers.
#[derive(Default)]
pub struct Wine {
    pub loader: PathBuf,
    pub broken: AtomicBool,
    /// Broken only because another build made it.
    pub old: AtomicBool,
    pub installed: AtomicBool,
    pub fails: Mutex<String>,
    pub did: Mutex<Vec<String>>,
    /// What an installer brings: paths in `out`.
    pub brings: Mutex<Files>,
    pub others: Mutex<Vec<String>>,
    pub left: Mutex<Vec<(String, u64)>>,
    /// It needs the user.
    pub asks: AtomicBool,
    /// At `delete`: what is in this folder then.
    pub watch: PathBuf,
    pub awake: Mutex<Vec<String>>,
}

impl Wine {
    pub fn new(top: &Path) -> Arc<Wine> {
        let loader = top.join("loader.so");
        fs::write(&loader, "yabridge").unwrap();
        Arc::new(Wine {
            loader,
            installed: true.into(),
            watch: top.join("vst3"),
            ..Wine::default()
        })
    }

    fn say(&self, what: impl Into<String>) {
        self.did.lock().unwrap().push(what.into());
    }

    pub fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.did.lock().unwrap())
    }

    fn brings(&self, files: &[(&str, &[u8])]) {
        let files = files.iter().map(|(at, data)| ((*at).into(), data.to_vec()));
        *self.brings.lock().unwrap() = files.collect();
    }
}

impl Windows for Wine {
    fn ready(&self) -> bool {
        self.installed() && !self.broken.load(Relaxed)
    }

    fn old(&self) -> bool {
        !self.ready() && self.old.load(Relaxed)
    }

    fn installed(&self) -> bool {
        self.installed.load(Relaxed)
    }

    fn bytes(&self) -> u64 {
        if self.installed() { 2_600_000_000 } else { 0 }
    }

    fn turn_on(&self, _: &dyn Fn() -> bool, report: &dyn Fn(&str, u64, u64)) -> Result<(), String> {
        self.say("on");
        report("Downloading Wine", 1, 2);
        let fails = self.fails.lock().unwrap().clone();
        if !fails.is_empty() {
            return Err(fails);
        }
        self.installed.store(true, Relaxed);
        self.broken.store(false, Relaxed);
        self.old.store(false, Relaxed);
        Ok(())
    }

    fn delete(&self) -> Result<(), String> {
        self.say(format!("delete {:?}", names(&self.watch)));
        let fails = self.fails.lock().unwrap().clone();
        if !fails.is_empty() {
            return Err(fails);
        }
        self.installed.store(false, Relaxed);
        Ok(())
    }

    fn clean_up(&self) {}

    fn install(&self, exe: &Path, out: &Path, _: &dyn Fn() -> bool) -> Result<Brought, Trouble> {
        if self.asks.load(Relaxed) {
            return Err(Trouble::Asks("it asks".into(), Vec::new()));
        }
        assert!(names(out).is_empty() && out.is_dir());
        self.say(format!("run {}", exe.file_name().unwrap().display()));
        fs::create_dir(out.join("vst3")).unwrap();
        for (path, data) in &*self.brings.lock().unwrap() {
            put(&out.join(path), data);
        }
        let others = self.others.lock().unwrap().clone();
        Ok(Brought { others })
    }

    fn show(
        &self,
        exe: &Path,
        out: &Path,
        _: &Own,
        _: &(dyn Fn() -> Wish + Sync),
    ) -> Result<Brought, String> {
        self.asks.store(false, Relaxed);
        let done = self.install(exe, out, &|| false);
        self.asks.store(true, Relaxed);
        done.map_err(|_| "no".into())
    }

    fn now(&self) -> Option<Moment> {
        Some((7, 0))
    }

    fn leaves(&self, since: Moment) -> Result<(), String> {
        assert_eq!(since, (7, 0));
        *self.left.lock().unwrap() = vec![(r"C:\Made".into(), 5)];
        Ok(())
    }

    fn left(&self) -> Vec<(String, u64)> {
        self.left.lock().unwrap().clone()
    }

    fn keep(&self) -> Result<(), String> {
        self.left.lock().unwrap().clear();
        Ok(())
    }

    fn sweep(&self, _: &dyn Fn() -> bool) -> Result<(), String> {
        self.say("sweep");
        self.keep()
    }

    fn import(&self, data: &[u8], _: Duration) -> Result<(), String> {
        let data: Vec<_> = data
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        self.say(String::from_utf16(&data).unwrap());
        match self.fails.lock().unwrap().clone() {
            fails if fails.is_empty() => Ok(()),
            fails => Err(fails),
        }
    }

    fn sleeps(&self, bundle: &str) -> bool {
        !self.awake.lock().unwrap().iter().any(|name| name == bundle)
    }

    fn set_sleep(&self, bundle: &str, on: bool) -> Result<(), String> {
        let mut awake = self.awake.lock().unwrap();
        awake.retain(|name| name != bundle);
        if !on {
            awake.push(bundle.into());
        }
        Ok(())
    }

    fn loader(&self) -> PathBuf {
        self.loader.clone()
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut all = tree(folder);
    all.retain(|name| !name.contains('/'));
    all
}

fn put(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

/// The head of a Windows program.
fn program(machine: u16, more: &str) -> Vec<u8> {
    let mut all = b"MZ".to_vec();
    all.extend([0; 58]);
    all.extend(64u32.to_le_bytes());
    all.extend(b"PE\0\0");
    all.extend(machine.to_le_bytes());
    all.extend([0; 18]);
    all.extend(more.as_bytes());
    all
}

fn dll() -> Vec<u8> {
    program(0x8664, "dll")
}

const ON: Switch = Switch {
    on: true,
    delete: false,
};
const OFF: Switch = Switch {
    on: false,
    delete: false,
};
const ALL_GOES: Switch = Switch {
    on: false,
    delete: true,
};

/// Turned on, with a check that wants a whole bundle of ours.
fn bench() -> (Bench, Arc<Wine>) {
    let mut sh = Bench::new();
    let wine = Wine::new(&sh.top);
    sh.set_wine(wine.clone());
    sh.set_switch(ON).unwrap();
    sh.looks = Arc::new(|bundle| {
        let name = bundle_name(bundle.to_str().unwrap()).to_owned();
        let at = bundle.join("Contents");
        let good = fs::read(at.join(LINUX).join(format!("{name}.so"))).unwrap() == b"yabridge"
            && at.join(WIN).join(format!("{name}.vst3")).is_file()
            && at.join(MARK).is_file();
        assert!(good, "{:?}", tree(bundle));
        Ok(super::super::job::tests::classes(&[VITAL]))
    });
    (sh, wine)
}

/// What a wrapped file is.
fn whole(name: &str) -> Vec<String> {
    let all = [
        "".into(),
        "/Contents".into(),
        format!("/Contents/{MARK}"),
        format!("/Contents/{LINUX}"),
        format!("/Contents/{LINUX}/{name}.so"),
        format!("/Contents/{WIN}"),
        format!("/Contents/{WIN}/{name}.vst3"),
    ];
    all.iter().map(|at| format!("{name}.vst3{at}")).collect()
}

#[track_caller]
fn want_whole(sh: &Shop, name: &str, more: &[&str]) {
    let mut want = whole(name);
    want.extend(more.iter().map(|at| format!("{name}.vst3/{at}")));
    want.sort();
    assert_eq!(tree(sh.top.join("vst3")), want);
    let at = sh.top.join("vst3").join(format!("{name}.vst3/Contents"));
    let so = fs::read(at.join(LINUX).join(format!("{name}.so"))).unwrap();
    assert_eq!(so, b"yabridge");
    assert_eq!(
        fs::read(at.join(WIN).join(format!("{name}.vst3"))).unwrap(),
        dll()
    );
    let state = sh.state();
    assert!(sh.is_windows(&state.plugins[0]));
    assert!(sh.rows(&state).iter().any(|row| row.windows && row.managed));
}

#[test]
fn add_windows_file() {
    let (sh, wine) = bench();
    assert_eq!(adds(&sh, &[("Foo.vst3", &dll())]), did(&["Foo"], &[], &[]));
    want_whole(&sh, "Foo", &[]);

    // a folder: the rest of it comes too, and the names are those that Live and yabridge look for
    let (sh, _) = bench();
    let got = adds(
        &sh,
        &[
            ("My Foo.vst3/Contents/x86_64-WIN/Foo.VST3", &dll()),
            ("My Foo.vst3/Contents/Resources/a.txt", b"x"),
        ],
    );
    assert_eq!(got, did(&["My Foo"], &[], &[]));
    let more = ["Contents/Resources", "Contents/Resources/a.txt"];
    want_whole(&sh, "My Foo", &more);

    let (sh, wine2) = bench();
    wine2.brings(&[("vst3/Foo.vst3", &dll())]);
    let zip = zipped(&[("in/Setup.exe", &program(0x14c, ""))]);
    let got = adds(&sh, &[("foo.zip", &zip)]);
    assert_eq!(got, did(&["Foo"], &[], &[]));
    want_whole(&sh, "Foo", &[]);
    assert_eq!(wine2.asked(), ["run Setup.exe"]);
    assert_eq!(wine.asked(), [""; 0]);
}

#[test]
fn installer_presets() {
    let (sh, wine) = bench();
    wine.brings(&[
        ("vst3/Foo.vst3", &dll()),
        ("files/ProgramData/Foo/Bass/One.vital", PRESET1.as_bytes()),
        ("files/ProgramData/Foo/uninstall.exe", b"MZ"),
    ]);
    let got = adds(&sh, &[("Setup.exe", &program(0x14c, ""))]);
    assert_eq!(got, did(&["Foo"], &["Foo"], &["Foo: 1 preset added."]));
    sh.want_presets(&["Foo", "Foo/Foo", "Foo/Foo/Bass - One.vstpreset"]);
}

/// The user has clicked through it.
struct Clicks;

impl Shows for Clicks {
    fn show(
        &self,
        wine: &dyn Windows,
        exe: &Path,
        out: &Path,
        _: &Stop,
    ) -> Result<Brought, String> {
        let own = Own {
            display: ":7".into(),
            key: "/key".into(),
            job: "job-1".into(),
        };
        wine.show(exe, out, &own, &|| Wish::Go)
    }

    fn waits(&self) -> String {
        String::new()
    }
}

#[test]
fn installer_with_the_user() {
    let (sh, wine) = bench();
    wine.asks.store(true, Relaxed);
    let files: [(&str, &[u8]); 1] = [("Setup.exe", &program(0x14c, ""))];
    let want = notes(&["Setup.exe could not be installed: it asks"]);
    assert_eq!(adds(&sh, &files), want, "nobody can show it");
    assert_eq!(wine.left().len(), 1, "the user can delete it");
    sh.set_shows(Arc::new(Clicks));
    wine.others
        .lock()
        .unwrap()
        .push("the VST2 plugin Foo".into());
    let want = "Setup.exe brought no VST3 plugin, only the VST2 plugin Foo. Push needs a 64-bit VST3 plugin.";
    assert_eq!(adds(&sh, &files), notes(&[want]));
    wine.brings(&[("vst3/Foo.vst3", &dll())]);
    let msi = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
    assert_eq!(adds(&sh, &[("Setup.msi", msi)]), did(&["Foo"], &[], &[]));
    assert!(wine.left().is_empty(), "the plugin can need it");
    want_whole(&sh, "Foo", &[]);
}

/// Tried with the live link too, and linked by the restart that brings it in.
#[test]
fn installer_with_the_user_is_linked() {
    let (mut sh, wine) = bench();
    wine.asks.store(true, Relaxed);
    sh.set_shows(Arc::new(Clicks));
    wine.brings(&[("vst3/Foo.vst3", &dll())]);
    sh.put(sh.dir("plugin-link.so"), "link");
    sh.looks = Arc::new(|_| Ok(super::super::job::tests::classes(&[VITAL])));
    let got = adds(&sh, &[("Setup.exe", &program(0x14c, ""))]);
    assert_eq!(got, did(&["Foo"], &[], &[]));
    assert_eq!(sh.checks.lock().unwrap().len(), 2);
    sh.restarted();
    let so = format!("Foo.vst3/Contents/{LINUX}/Foo.so");
    sh.want_file(sh.vst3(&so), "link");
    let real = sh.real_bundle("Foo.vst3").unwrap();
    sh.want_file(real.join("Contents").join(LINUX).join("Foo.so"), "yabridge");
}

#[test]
fn linux_wins() {
    let (mut sh, wine) = bench();
    sh.looks = Bench::new().looks.clone();
    let so = "a/Foo.vst3/Contents/x86_64-linux/a.so";
    let zip = zipped(&[
        (so, b"linux"),
        ("b/Foo.vst3", &dll()),
        ("Setup.exe", &program(0x14c, "")),
    ]);
    assert_eq!(adds(&sh, &[("f.zip", &zip)]), did(&["Foo"], &[], &[]));
    assert!(!sh.is_windows(&sh.state().plugins[0]));
    assert_eq!(wine.asked(), [""; 0]);
}

#[test]
fn windows_off() {
    let (sh, wine) = bench();
    let zip = zipped(&[("Setup.exe", &program(0x14c, ""))]);
    let files: [(&str, &[u8]); 2] = [("Foo.vst3", &dll()), ("foo.zip", &zip)];
    sh.set_switch(OFF).unwrap();
    for turn in ["off", "damaged"] {
        for file in files {
            assert_eq!(adds(&sh, &[file]), notes(&[TURN_ON]), "{turn}");
        }
        sh.set_switch(ON).unwrap();
        wine.broken.store(true, Relaxed);
    }
    assert_eq!(wine.asked(), [""; 0]);
    sh.nothing();
    // and in a build without Wine
    let sh = Bench::new();
    sh.set_switch(ON).unwrap();
    assert_eq!(adds(&sh, &files), notes(&[TURN_ON]));
}

#[test]
fn windows32() {
    let (sh, wine) = bench();
    let old = program(0x14c, "");
    let text = "Foo is a 32-bit plugin. Push needs the 64-bit version.";
    assert_eq!(adds(&sh, &[("Foo.vst3", &old)]), notes(&[text]));
    wine.brings(&[("vst3/Foo.vst3", &old)]);
    assert_eq!(adds(&sh, &[("Setup.exe", &old)]), notes(&[text]));
    sh.nothing();
}

#[test]
fn same_name_stays() {
    let (sh, _) = bench();
    adds(&sh, &[("Foo.vst3", &dll())]);
    let before = sh.state();
    let new = program(0x8664, "another");
    let want = notes(&["Foo is already installed. Nothing changed."]);
    assert_eq!(adds(&sh, &[("Foo.vst3", &new)]), want);
    assert_eq!(sh.state(), before);
    want_whole(&sh, "Foo", &[]);
}

#[test]
fn nothing_inside() {
    let (sh, wine) = bench();
    let exe = program(0x14c, "");
    let want = notes(&["Setup.exe brought no VST3 plugin."]);
    assert_eq!(adds(&sh, &[("Setup.exe", &exe)]), want);
    assert_eq!(wine.asked(), ["run Setup.exe"]);
    assert_eq!(wine.left().len(), 1);
    sh.nothing();
}

fn windows_recipe(sh: &Bench) -> Recipe {
    let zip = zipped(&[("FooWin.exe", &program(0x14c, "")), ("read.txt", b"x")]);
    let (url, sha256, size) = sh.serve("https://a.example/foo.zip", zip);
    Recipe {
        id: "foo".into(),
        name: "Maker Foo".into(),
        kind: "effect".into(),
        package: Package {
            url,
            sha256,
            size,
            version: "1".into(),
            system: "windows".into(),
            bundles: vec!["vst3/Foo.vst3".into()],
            class_ids: vec![VITAL.into()],
        },
        presets: vec![Presets {
            name: "Factory".into(),
            from: "files/ProgramData/Foo, LLC/Presets/**".into(),
            ..Presets::default()
        }],
        ..Recipe::default()
    }
}

#[test]
fn windows_recipe_runs_installer() {
    let (sh, wine) = bench();
    let r = windows_recipe(&sh);
    wine.brings(&[
        ("vst3/Foo.vst3", &dll()),
        (
            "files/ProgramData/Foo, LLC/Presets/Bass/One.vital",
            PRESET1.as_bytes(),
        ),
        ("files/ProgramData/other/Two.vital", b"{}"),
    ]);
    sh.set_switch(OFF).unwrap();
    let order = || sh.order(&Stop::default());
    assert_eq!(install(order(), &r), Err(TURN_ON.into()));
    assert_eq!(sh.hits.load(Relaxed), 0);
    sh.set_switch(ON).unwrap();
    let got = install(order(), &r).unwrap();
    assert_eq!(got, did(&["Maker Foo"], &["Factory"], &[]));
    want_whole(&sh, "Foo", &[]);
    sh.want_presets(&[
        "Maker Foo",
        "Maker Foo/Factory",
        "Maker Foo/Factory/Bass - One.vstpreset",
    ]);
    let again = install(order(), &r).unwrap();
    assert_eq!(again, notes(&["Maker Foo is already installed."]));
    // the presets are gone: the installer runs again for them
    sh.remove_pack("Maker Foo", "Factory").unwrap();
    let got = install(order(), &r).unwrap();
    assert_eq!(got, did(&[], &["Factory"], &[]));
    assert_eq!(wine.asked(), ["run FooWin.exe"; 2]);
    sh.clean();
}

/// A Linux plugin and a Windows one, both in, on.
fn shop() -> (Shop, Arc<Wine>) {
    let sh = Shop::new();
    let wine = Wine::new(&sh.top);
    sh.set_wine(wine.clone());
    sh.set_switch(ON).unwrap();
    sh.add_plugin("Linux", "l");
    put_in(&sh, "Win", "w");
    sh.restarted();
    sh.tidied();
    (sh, wine)
}

pub fn put_in(sh: &Shop, name: &str, data: &str) {
    let job = sh.new_job();
    let from = job.work.join(format!("{name}.vst3"));
    put(&from.join("Contents/x86_64-win/a.vst3"), data.as_bytes());
    put(&from.join("Contents").join(MARK), b"");
    let p = Plugin {
        id: name.to_lowercase(),
        name: name.into(),
        ..Plugin::default()
    };
    sh.place(&job, p, &[from]).unwrap().keep();
    sh.drop_folder(&job.dir);
}

/// Each Windows bundle has a switch for sleep, also while it waits in staged/.
#[test]
fn a_windows_plugin_can_stay_awake() {
    let (sh, wine) = shop();
    put(
        &sh.top.join("vst3/Mine.vst3/Contents/x86_64-win/Mine.vst3"),
        b"m",
    );
    let shown = |id: &str| {
        let rows = sh.rows(&sh.state());
        rows.into_iter().find(|row| row.id == id).unwrap().sleep
    };
    let win = |on| vec![("Win.vst3".to_string(), on)];
    assert_eq!(shown("win"), win(true));
    assert_eq!(shown("user-linux"), []);
    assert_eq!(shown("disk:Mine.vst3"), [("Mine.vst3".to_string(), true)]);
    sh.set_sleep("Win.vst3", false).unwrap();
    assert_eq!(shown("win"), win(false));
    assert!(!sh.needs_restart(&sh.state()));
    sh.set_switch(OFF).unwrap();
    sh.restarted();
    assert_eq!(shown("win"), win(false));
    sh.set_sleep("Win.vst3", true).unwrap();
    assert_eq!(shown("win"), win(true));

    for bad in ["Linux.vst3", "None.vst3", "", "..", "../vst3/Win.vst3", "a"] {
        let e = sh.set_sleep(bad, false).unwrap_err();
        assert_eq!(e, format!("{bad} is not a Windows plugin"));
    }
    assert!(wine.awake.lock().unwrap().is_empty());
    // no Wine of ours: nobody would read it
    wine.installed.store(false, Relaxed);
    assert_eq!(shown("disk:Mine.vst3"), []);
}

#[test]
fn off_takes_out() {
    let (sh, _) = shop();
    let before = sh.state();
    let vst3 = tree(sh.top.join("vst3"));
    sh.set_switch(OFF).unwrap();
    assert!(sh.needs_restart(&sh.state()) && sh.windows_shown(&sh.state()).waits);
    assert_eq!(sh.restarted().notes, [""; 0]);
    sh.tidied();
    assert_eq!(names(&sh.top.join("vst3")), ["Linux.vst3"]);
    let p = sh.want_phase("win", STAGED);
    let hash = &before
        .plugins
        .iter()
        .find(|p| p.id == "win")
        .unwrap()
        .bundles;
    let hash = hash.values().next().unwrap();
    assert_eq!(p.bundles, [(sh.in_staged("Win.vst3"), hash.clone())].into());
    sh.want_phase("user-linux", READY);
    assert!(!sh.windows_shown(&sh.state()).waits);

    sh.set_switch(ON).unwrap();
    assert!(sh.needs_restart(&sh.state()));
    sh.restarted();
    assert_eq!(tree(sh.top.join("vst3")), vst3);
    assert_eq!(sh.state(), before);

    // changed by the user
    sh.put(sh.vst3("Win.vst3/mine"), "x");
    sh.set_switch(OFF).unwrap();
    let note = "Win.vst3 was changed, so it stays. Push Manager does not manage it any more.";
    assert_eq!(sh.restarted().notes, [note]);
    assert_eq!(names(&sh.top.join("vst3")), ["Linux.vst3", "Win.vst3"]);
    sh.want_phase("win", "");
    assert!(!sh.needs_restart(&sh.state()));
}

/// Off while a newer version waits: that one stays, the old one goes.
#[test]
fn off_with_an_update() {
    let (sh, _) = shop();
    put_in(&sh, "Win", "newer");
    sh.set_switch(OFF).unwrap();
    sh.restarted();
    sh.tidied();
    assert_eq!(names(&sh.top.join("vst3")), ["Linux.vst3"]);
    sh.set_switch(ON).unwrap();
    sh.restarted();
    sh.want_file(sh.vst3("Win.vst3/Contents/x86_64-win/a.vst3"), "newer");
    sh.want_phase("win", READY);
}

/// A linked Linux plugin beside it stays linked, and is no reason for anything.
#[test]
fn off_with_a_link() {
    let (sh, _) = shop();
    sh.put(sh.dir("plugin-link.so"), "link");
    sh.set_link("Linux.vst3", true).unwrap();
    sh.restarted();
    let linked = |sh: &Shop| sh.links().unwrap().iter().any(|l| l.on && l.is_in);
    assert!(linked(&sh));
    sh.set_switch(OFF).unwrap();
    sh.restarted();
    sh.tidied();
    assert!(linked(&sh));
    assert_eq!(names(&sh.top.join("vst3")), ["Linux.vst3"]);
    assert_eq!(names(&sh.dir("staged")), ["Win.vst3"]);
    sh.set_switch(ALL_GOES).unwrap();
    sh.tidied();
    sh.mark_remove("user-linux").unwrap();
    sh.restarted();
    assert_eq!(names(&sh.top.join("vst3")), [""; 0]);
}

#[test]
fn fill_empty_leaves_windows_out() {
    let (mut sh, wine) = shop();
    sh.set_switch(OFF).unwrap();
    sh.restarted();
    let out = |sh: &Shop| {
        assert_eq!(names(&sh.top.join("vst3")), ["Linux.vst3"]);
        assert!(!sh.needs_restart(&sh.state()));
        sh.want_phase("win", STAGED);
    };
    for damaged in [false, true] {
        if damaged {
            sh.set_switch(ON).unwrap();
            wine.broken.store(true, Relaxed);
        }
        sh.start();
        sh.set_wine(wine.clone());
        out(&sh);
        assert_eq!(sh.fill_empty().error, "");
        out(&sh);
        sh.restarted();
        out(&sh);
    }
}

/// The link is in front of the Windows plugin itself: off, on, a newer one, removed, all deleted.
#[test]
fn off_takes_its_link_out() {
    let (sh, wine) = shop();
    sh.put(sh.dir("plugin-link.so"), "link");
    sh.set_link("Linux.vst3", false).unwrap();
    let loader = |sh: &Shop, data: &str| {
        let job = sh.new_job();
        let from = job.work.join("Win.vst3/Contents");
        put(&from.join("x86_64-win/Win.vst3"), data.as_bytes());
        put(&from.join("x86_64-linux/Win.so"), b"loader");
        put(&from.join(MARK), b"");
        let p = Plugin {
            id: "win".into(),
            name: "Win".into(),
            ..Plugin::default()
        };
        sh.place(&job, p, &[job.work.join("Win.vst3")])
            .unwrap()
            .keep();
        sh.drop_folder(&job.dir);
    };
    let again = |sh: &Shop| {
        let done = sh.restarted();
        assert_eq!(done.notes, [""; 0]);
        sh.tidied();
        assert!(!sh.links_wait());
    };
    let hash = |sh: &Shop| hash_at(sh.real_bundle("Win.vst3").unwrap()).unwrap();
    let link = |sh: &Shop| -> Vec<_> {
        let all = sh.links().unwrap().into_iter();
        let win = all.filter(|l| l.bundle == "Win.vst3");
        win.map(|l| (l.on, l.is_in)).collect()
    };
    loader(&sh, "one");
    again(&sh);
    let maker = hash(&sh);
    // on by itself, with the same restart
    assert_eq!((link(&sh), hash(&sh)), (vec![(true, true)], maker.clone()));

    sh.set_switch(OFF).unwrap();
    assert!(sh.needs_restart(&sh.state()));
    again(&sh);
    assert_eq!(names(&sh.top.join("vst3")), ["Linux.vst3"]);
    assert_eq!(hash_at(sh.dir("staged/Win.vst3")).unwrap(), maker);
    assert_eq!(link(&sh), [(true, false)]);
    assert!(!sh.needs_restart(&sh.state()));
    again(&sh);
    sh.set_switch(ON).unwrap();
    again(&sh);
    assert_eq!((link(&sh), hash(&sh)), (vec![(true, true)], maker.clone()));
    sh.want_phase("win", READY);

    loader(&sh, "two");
    again(&sh);
    assert_eq!(link(&sh), [(true, true)]);
    assert_ne!(hash(&sh), maker);
    sh.want_file(
        sh.top
            .join("vst3-linked/Win.vst3/Contents/x86_64-win/Win.vst3"),
        "two",
    );

    sh.mark_remove("win").unwrap();
    again(&sh);
    assert_eq!(
        (link(&sh), names(&sh.top.join("vst3-linked"))),
        (vec![], vec![])
    );

    loader(&sh, "three");
    again(&sh);
    sh.set_link("Win.vst3", true).unwrap();
    again(&sh);
    sh.set_switch(ALL_GOES).unwrap();
    assert_eq!(wine.asked(), [""; 0]);
    again(&sh);
    assert_eq!(wine.asked(), [r#"delete ["Linux.vst3"]"#]);
    assert_eq!(
        (link(&sh), names(&sh.top.join("vst3-linked"))),
        (vec![], vec![])
    );
}

#[test]
fn delete_waits_for_a_window() {
    let (sh, wine) = shop();
    let run = sh
        .paths
        .dir
        .with_file_name("plugin-window")
        .join("run/wine/prefix");
    put(&run.join("user.reg"), b"licence");
    sh.set_switch(ALL_GOES).unwrap();
    sh.restarted();
    let open = sh.use_wine();
    assert!(!sh.wine_is_free());
    let note = "Wine is still on Push. Close the window of the Windows plugin first. Then delete it again.";
    assert_eq!(sh.tidy().notes, [note]);
    assert_eq!(wine.asked(), [""; 0]);
    assert!(run.exists());
    drop(open);
    sh.tidied();
    assert_eq!(wine.asked().len(), 1);
    assert!(!run.exists());
}

#[test]
fn delete_waits() {
    let (sh, wine) = shop();
    let job = sh.new_job();
    let (mut p, from) = sh.sorted(&job, "Factory", "recipe", &[("A.vstpreset", "a")]);
    p.plugin = "Win".into();
    sh.add_pack(&job, p, &from).unwrap().1.keep();
    sh.drop_folder(&job.dir);
    sh.factory(); // of a Linux plugin
    sh.set_switch(ALL_GOES).unwrap();
    assert!(!sh.can_delete_wine());
    // before the restart: nothing goes, and turning on takes it back
    let _ = sh.tidy();
    assert_eq!(wine.asked(), [""; 0]);
    assert!(sh.preset("Win/Factory/A.vstpreset").exists());
    sh.restarted();
    assert_eq!(wine.asked(), [""; 0]);
    sh.tidied();
    assert_eq!(wine.asked(), [r#"delete ["Linux.vst3"]"#]);
    sh.want_phase("win", "");
    sh.want_phase("user-linux", READY);
    assert_eq!(names(&sh.dir("staged")), [""; 0]);
    sh.clean();
    assert!(!sh.preset("Win").exists() && sh.preset("Vital/Factory").exists());
    assert_eq!(sh.switch(), OFF);
    sh.tidied();
    assert_eq!(wine.asked(), [""; 0]);
}

#[test]
fn delete_can_fail() {
    let (sh, wine) = shop();
    *wine.fails.lock().unwrap() = "no".into();
    sh.set_switch(ALL_GOES).unwrap();
    sh.restarted();
    assert_eq!(sh.tidy().error, "Wine could not be deleted: no");
    assert_eq!(sh.switch(), ALL_GOES);
    wine.fails.lock().unwrap().clear();
    sh.tidied();
    assert_eq!(sh.switch(), OFF);
}

#[test]
fn a_bad_switch_is_off() {
    let sh = Shop::new();
    assert_eq!(sh.switch(), OFF);
    for text in [
        "",
        "{",
        "[]",
        r#"{"windows_on": 1}"#,
        r#"{"windows_on": "true"}"#,
    ] {
        sh.put(sh.dir(SWITCH), text);
        assert_eq!(sh.switch(), OFF, "{text}");
    }
    sh.set_switch(ON).unwrap();
    assert_eq!(sh.switch(), ON);
}

/// Cut before each step of the restart that takes it out, and of the one that puts it back: after the
/// next start and restart it is whole, in the one place or the other.
#[test]
fn off_is_cut_at_each_step() {
    use super::super::disk::cut::{self, How};
    let restart = |sh: &Shop| sh.restart().error;
    let begin = |on: bool| {
        let (sh, wine) = shop();
        if on {
            sh.set_switch(OFF).unwrap();
            sh.restarted();
            sh.set_switch(ON).unwrap();
        } else {
            sh.set_switch(OFF).unwrap();
        }
        (sh, wine)
    };
    for on in [false, true] {
        let sh = begin(on).0;
        let steps = cut::steps(|| match restart(&sh) {
            e if e.is_empty() => Ok(()),
            e => Err(e),
        });
        let n = steps.1.len();
        assert!(n > 3, "{n}");
        for how in [How::Kill, How::Power, How::Fail] {
            for at in 1..=n {
                for then in [false, true] {
                    let (mut sh, wine) = begin(on);
                    let store = sh.store.take().unwrap();
                    let part = sh.part(store);
                    let _ = cut::at(how, at, move || {
                        let _ = part.restart();
                        Ok::<_, String>(())
                    });
                    sh.open_with(no_sync());
                    sh.set_wine(wine.clone());
                    assert_eq!(
                        (sh.fill_empty().error, sh.clean_up().error),
                        Default::default()
                    );
                    sh.set_switch(if then { ON } else { OFF }).unwrap();
                    sh.restarted();
                    sh.tidied();
                    let phase = if then { READY } else { STAGED };
                    let p = sh.want_phase("win", phase);
                    let place = if then {
                        sh.vst3("Win.vst3")
                    } else {
                        sh.in_staged("Win.vst3")
                    };
                    assert_eq!(p.bundles.keys().collect::<Vec<_>>(), [&place], "{on} {at}");
                    let file = format!("{place}/Contents/x86_64-win/a.vst3");
                    sh.want_file(file, "w");
                    let there = [names(&sh.top.join("vst3")), names(&sh.dir("staged"))];
                    assert_eq!(there.concat().len(), 2, "{there:?}");
                }
            }
        }
    }
}

#[test]
fn no_time_leaves_it_for_the_next_restart() {
    let (sh, _) = shop();
    sh.set_switch(OFF).unwrap();
    let steady: Steady = sh.hold(Duration::from_secs(5)).unwrap();
    let notes = steady.apply(Instant::now()).notes;
    assert_eq!(
        notes,
        ["There was not enough time for Win. Press Restart Live again."]
    );
    assert!(sh.needs_restart(&sh.state()));
    sh.restarted();
    assert_eq!(names(&sh.top.join("vst3")), ["Linux.vst3"]);
}

/// A serial number that a window stored.
#[test]
fn settings_of_a_window_go_in_at_the_restart() {
    let (sh, wine) = shop();
    wine.asked();
    let dir = sh.top.join("windows-plugins");
    let run = sh.top.join("plugin-window/run/wine/prefix");
    fs::create_dir_all(&run).unwrap();
    fs::create_dir_all(&dir).unwrap();
    let put = |user: &str| {
        put(&run.join("user.reg"), user.as_bytes());
        put(&run.join("system.reg"), b"");
    };
    let soon = || Instant::now() + Duration::from_secs(60);
    let before = Default::default();
    // nothing of a plugin
    put("[Software\\\\Wine\\\\Fonts] 1\n\"LogPixels\"=dword:000000c0\n");
    sh.keep_settings(&before).unwrap();
    assert!(!sh.settings_wait() && !sh.needs_restart(&sh.state()));
    sh.give_settings(soon()).unwrap();
    assert_eq!(wine.asked(), [""; 0]);

    put("[Software\\\\Maker] 1\n\"serial\"=\"1\"\n");
    sh.keep_settings(&before).unwrap();
    put("[Software\\\\Maker] 1\n\"size\"=dword:00000002\n");
    sh.keep_settings(&before).unwrap();
    assert!(sh.needs_restart(&sh.state()) && sh.windows_shown(&sh.state()).settings);
    // it stays after a trouble, and when there is no time
    *wine.fails.lock().unwrap() = "no".into();
    assert!(sh.give_settings(soon()).unwrap_err().ends_with("again: no"));
    let asked = wine.asked();
    assert!(sh.give_settings(Instant::now()).is_err());
    assert_eq!(wine.asked(), [""; 0]);
    wine.fails.lock().unwrap().clear();
    // off: it waits
    sh.set_switch(OFF).unwrap();
    assert!(!sh.windows_shown(&sh.state()).settings);
    sh.give_settings(soon()).unwrap();
    assert_eq!(wine.asked(), [""; 0]);
    sh.set_switch(ON).unwrap();
    sh.give_settings(soon()).unwrap();
    assert_eq!(wine.asked(), asked);
    let text = "[HKEY_CURRENT_USER\\Software\\Maker]\r\n\"serial\"=hex(1):31,00,00,00\r\n\"size\"=dword:00000002\r\n";
    assert!(asked[0].ends_with(text), "{asked:?}");
    assert!(!sh.settings_wait() && names(&dir).is_empty());

    // through a link of the user: nothing
    fs::remove_file(run.join("user.reg")).unwrap();
    let away = sh.top.join("away");
    fs::write(&away, "[Software\\\\Maker] 1\n").unwrap();
    std::os::unix::fs::symlink(&away, run.join("user.reg")).unwrap();
    assert!(sh.keep_settings(&before).is_err() && !sh.settings_wait());
}
