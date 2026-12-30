use super::super::apply::tests::stuck;
use super::super::swap::{ORDER, WATCH};
use super::super::tests::{GUARDS, NEW, OLD, World, on_cut};
use super::*;
use crate::tests::go::Folder;
use std::os::unix::process::ExitStatusExt;

type Health = Box<dyn Fn(&Path, &str, usize) -> Result<String, String>>;

/// Services with a clock of their own.
struct Play {
    inst: PathBuf,
    now: Duration,
    calls: Vec<String>,
    asked: usize,
    health: Health,
    fails: Vec<String>,
    dead: bool,
}

impl Services for Play {
    fn health(&mut self, url: &str) -> Result<String, String> {
        self.asked += 1;
        (self.health)(&self.inst, url, self.asked)
    }
    fn act(&mut self, name: &str, action: &str) -> Result<(), String> {
        self.calls.push(format!("{action} {name}"));
        match self.fails.iter().position(|f| f == action) {
            Some(n) => Err(self.fails.remove(n)),
            None => Ok(()),
        }
    }
    fn await_exit(&mut self, name: &str) {
        self.calls.push(format!("wait {name}"));
    }
    fn is_alive(&self, _: &str) -> bool {
        !self.dead || !is_new(&self.inst)
    }
    fn clock(&self) -> Duration {
        self.now
    }
    fn sleep(&mut self, time: Duration) {
        self.now += time;
    }
}

fn is_new(inst: &Path) -> bool {
    fs::read_to_string(inst.join("push-manager")).unwrap() == "NEW"
}

/// An update that waits for its helper.
struct Swapped_ {
    top: Folder,
    play: Play,
}

fn swapped(health: Health) -> Swapped_ {
    let top = Folder::new();
    let mut swapped = Vec::new();
    for name in ["push-catalog", "push-manager"] {
        let dest = top.0.join(name);
        fs::write(&dest, "NEW").unwrap();
        fs::write(swap::beside(&dest, ".prev"), "OLD").unwrap();
        swapped.push(swap::Swapped { dest, had: true });
    }
    let pending = Pending {
        manager: true,
        catalog: true,
        swapped,
        ..Pending::new(NEW, OLD, SystemTime::now())
    };
    pending.save(&top.0).unwrap();
    let play = Play {
        inst: top.0.clone(),
        now: Duration::ZERO,
        calls: Vec::new(),
        asked: 0,
        health,
        fails: Vec::new(),
        dead: false,
    };
    Swapped_ { top, play }
}

impl Swapped_ {
    fn finish(&mut self) -> (Result<(), String>, Outcome) {
        let done = finish(&self.top.0, &mut self.play);
        (done, Outcome::load(&self.top.0).unwrap())
    }

    #[track_caller]
    fn is_back(&self) {
        for name in ["push-catalog", "push-manager"] {
            assert_eq!(fs::read_to_string(self.top.0.join(name)).unwrap(), "OLD");
        }
        assert!(!self.top.0.join(PENDING).exists());
        let starts = self
            .play
            .calls
            .iter()
            .filter(|c| *c == "start push-hack-push-manager");
        assert!(starts.count() >= 1);
    }

    fn change(&self, f: impl Fn(&mut Pending)) {
        let mut pending = Pending::load(&self.top.0).unwrap();
        f(&mut pending);
        pending.save(&self.top.0).unwrap();
    }
}

/// The version that is on the disk, as push-manager says it.
fn honest(inst: &Path, url: &str, _: usize) -> Result<String, String> {
    match url == MANAGER_URL {
        true => Ok(if is_new(inst) { NEW } else { OLD }.into()),
        false => Ok(String::new()),
    }
}

#[test]
fn a_good_update_restarts_both_and_stays() {
    let mut s = swapped(Box::new(honest));
    s.change(|p| p.script = true);
    let (done, outcome) = s.finish();
    done.unwrap();
    assert_eq!(
        s.play.calls,
        [
            "stop push-hack-push-catalog",
            "wait push-hack-push-catalog",
            "start push-hack-push-catalog",
            "stop push-hack-push-manager",
            "wait push-hack-push-manager",
            "start push-hack-push-manager",
        ]
    );
    assert!(outcome.ok && outcome.script && outcome.at.is_some());
    assert_eq!((&*outcome.version, &*outcome.from), (NEW, OLD));
    assert!(!s.top.0.join(PENDING).exists() && is_new(&s.top.0));
    Outcome::clear(&s.top.0);
    assert_eq!(Outcome::load(&s.top.0), None);

    let mut s = swapped(Box::new(honest)); // only what changed
    s.change(|p| p.catalog = false);
    s.finish().0.unwrap();
    assert!(!s.play.calls.iter().any(|c| c.contains("catalog")));
}

#[test]
fn a_bad_update_goes_back() {
    let down = || Err("connection refused".to_owned());
    let cases: [(&str, Health, &str); 4] = [
        (
            "never answers",
            Box::new(move |i, u, n| {
                if u == MANAGER_URL && is_new(i) {
                    down()
                } else {
                    honest(i, u, n)
                }
            }),
            "push-manager did not come back as 0.1.11-alpha: connection refused",
        ),
        (
            "another version",
            Box::new(|_, u, _| Ok(if u == MANAGER_URL { OLD } else { "" }.into())),
            "it reports \"0.1.10-alpha\"",
        ),
        // up once, then gone
        (
            "crash loop",
            Box::new(move |i, u, n| {
                if u == MANAGER_URL && is_new(i) && n >= 4 {
                    down()
                } else {
                    honest(i, u, n)
                }
            }),
            "connection refused",
        ),
        (
            "the catalog",
            Box::new(move |i, u, n| {
                if u == CATALOG_URL && is_new(i) {
                    down()
                } else {
                    honest(i, u, n)
                }
            }),
            "push-catalog did not come back: connection refused",
        ),
    ];
    for (name, health, want) in cases {
        let mut s = swapped(health);
        s.change(|p| p.script = true);
        let (done, outcome) = s.finish();
        let error = done.unwrap_err();
        assert!(error.contains(want), "{name}: {error}");
        assert!(
            !outcome.ok && !outcome.script && outcome.error == error,
            "{outcome:?}"
        );
        s.is_back();
    }
    // a script fails
    let mut s = swapped(Box::new(honest));
    s.play.fails = vec!["start".into()];
    assert_eq!(s.finish().0.unwrap_err(), "push-catalog: start");
    s.is_back();
    // dies at once: does not wait for all of the 30 s
    let mut s = swapped(Box::new(move |i, u, n| {
        if u == MANAGER_URL && is_new(i) {
            down()
        } else {
            honest(i, u, n)
        }
    }));
    s.change(|p| p.catalog = false);
    s.play.dead = true;
    let error = s.finish().0.unwrap_err();
    assert!(
        error.contains("push-hack-push-manager stopped right after it started"),
        "{error}"
    );
    assert!(s.play.now < Duration::from_secs(15));
    // the old one is dead too
    let mut s = swapped(Box::new(move |_, _, _| down()));
    let (_, outcome) = s.finish();
    assert!(
        outcome
            .error
            .contains("; the old version did not come back either: "),
        "{outcome:?}"
    );
    assert!(
        finish(&Folder::new().0, &mut s.play)
            .unwrap_err()
            .starts_with("no update to finish")
    );
}

/// push-manager itself cannot go back: the new one stays, and all with it. Else the next start says
/// "updated" over a mix.
#[test]
fn a_way_back_that_fails_keeps_the_record() {
    let mut w = World::new(OLD);
    let release = w.add(NEW, NEW, &["release"]);
    w.run(&release).unwrap();
    stuck(&w, "push-manager/push-manager");
    let mut s = swapped(Box::new(|_, _, _| Err("down".into())));
    finish(&w.dir(), &mut s.play).unwrap_err();
    let outcome = Outcome::load(&w.dir()).unwrap();
    assert!(
        !outcome.ok && outcome.error.contains("could be put back"),
        "{outcome:?}"
    );
    assert!(w.has_record());
    w.all("new", &[]);
}

// ── the next start ──────────────────────────────────────────────────────────

/// An update that was cut off after the swap.
fn cut_off(missing: &[&str]) -> World {
    let mut w = World::new(OLD);
    missing
        .iter()
        .for_each(|p| fs::remove_file(w.dest(p)).unwrap());
    let release = w.add(NEW, NEW, &["release"]);
    w.run(&release).unwrap();
    w
}

fn starts(w: &mut World, running: &str) -> bool {
    w.installed = running.into();
    recover(&w.setup(), Path::new("/proc"))
}

#[test]
fn what_runs_says_how_a_cut_update_ended() {
    let mut w = cut_off(&[]);
    assert!(starts(&mut w, NEW));
    assert!(Outcome::load(&w.dir()).unwrap().ok && !w.has_record());
    w.all("new", &[]);

    let mut w = cut_off(&GUARDS);
    assert!(starts(&mut w, OLD));
    let outcome = Outcome::load(&w.dir()).unwrap();
    assert_eq!(
        outcome.error,
        "the update was cut off; push-manager runs 0.1.10-alpha"
    );
    w.all("old", &GUARDS);
    assert!(!w.has_record());

    // install.sh put a third version in: its files stay
    for running in ["0.1.12-alpha", "0.1.9-alpha", "dev", ""] {
        let mut w = cut_off(&GUARDS);
        assert!(starts(&mut w, running));
        w.all("new", &[]);
        assert!(
            !w.has_record() && Outcome::load(&w.dir()).is_none(),
            "{running}"
        );
    }

    // damaged
    for text in ["", "{\"target\": \"0.1", "\0\0\0"] {
        let mut w = cut_off(&[]);
        fs::write(w.dir().join(PENDING), text).unwrap();
        assert!(starts(&mut w, NEW));
        w.all("new", &[]);
        let kept = fs::read_to_string(w.dir().join("pending.json.bad")).unwrap();
        assert!(!w.has_record() && kept == text);
    }

    // nothing pending: nothing happens
    let mut w = World::new(OLD);
    assert!(starts(&mut w, OLD));
    assert_eq!(fs::read_dir(w.dir()).unwrap().count(), 0);
}

/// A record of the old program in Go, with its times.
#[test]
fn a_record_of_go_is_read() {
    let mut w = cut_off(&[]);
    let text = fs::read_to_string(w.dir().join(PENDING)).unwrap();
    let mut all: Value = serde_json::from_str(&text).unwrap();
    all["started_at"] = "2026-12-23T12:00:00.123456789+01:00".into();
    all["dirs"] = Value::Null;
    fs::write(w.dir().join(PENDING), all.to_string()).unwrap();
    assert!(starts(&mut w, OLD));
    w.all("old", &[]);
}

#[test]
fn a_helper_that_lives_has_the_record() {
    let ours = std::process::id() as i32;
    let proc = Folder::new();
    let line = proc.0.join(ours.to_string());
    fs::create_dir(&line).unwrap();
    let line = line.join("cmdline");
    let says = |text: &str| fs::write(&line, text).unwrap();

    let mut w = cut_off(&[]);
    let mut pending = Pending::load(&w.dir()).unwrap();
    pending.helper = ours;
    pending.save(&w.dir()).unwrap();
    says("/x/push-manager.prev\0-finish-update\0-update-dir\0/x\0");
    w.installed = OLD.into();
    assert!(!recover(&w.setup(), &proc.0));
    w.all("new", &[]);
    assert!(w.has_record() && Outcome::load(&w.dir()).is_none());
    fs::remove_file(&line).unwrap();
    assert!(!recover(&w.setup(), &proc.0)); // cannot be read: do not work against a helper
    // after a reboot the number belongs to somebody else
    says("/usr/bin/other\0--x\0");
    assert!(recover(&w.setup(), &proc.0));
    w.all("old", &[]);
    assert!(!is_helper(&proc.0, 0) && !is_helper(&proc.0, i32::MAX));
}

/// It can stop us at any moment: no job and no restart of Live beside it.
#[test]
fn the_turn_is_ours_until_the_helper_is_gone() {
    let ours = std::process::id() as i32;
    let proc = Folder::new();
    let line = proc.0.join(ours.to_string());
    fs::create_dir(&line).unwrap();
    fs::write(line.join("cmdline"), FINISH).unwrap();
    let mut w = cut_off(&[]);
    let mut pending = Pending::load(&w.dir()).unwrap();
    pending.helper = ours;
    pending.save(&w.dir()).unwrap();
    w.installed = OLD.into();
    let part = crate::tests::part::Part::new();
    let u = crate::update::Updates::with(w.setup(), part.app.link.clone());
    u.wait_for_helper(&proc.0);
    part.took(&["Update"]);
    assert!(part.app.link.turn(crate::link::Turn::Restart).is_err());
    fs::write(line.join("cmdline"), "other").unwrap();
    part.took(&["Update", "Update over"]);
    assert!(!w.has_record() && !u.helper.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn a_file_that_cannot_go_back_is_tried_again() {
    let mut w = cut_off(&[]);
    stuck(&w, WATCH);
    assert!(starts(&mut w, OLD));
    let outcome = Outcome::load(&w.dir()).unwrap();
    assert!(!outcome.ok && outcome.error.contains("guard-watch") && w.has_record());
    // nothing after it went back: a new known-os never beside the old hook
    let states = ORDER.map(|p| w.state(p));
    assert_eq!(states, ["new", "new", "new", "new", "old", "old"]);
    let prev = swap::beside(&w.dest(WATCH), ".prev");
    fs::remove_dir_all(&prev).unwrap();
    fs::write(&prev, format!("old {WATCH}")).unwrap();
    assert!(starts(&mut w, OLD));
    w.all("old", &[]);
    assert!(!w.has_record());
}

// ── a real cut: the process is gone, nothing is dropped ─────────────────────

const CUT: i32 = 7;

/// Power goes at every point: on the way in, on the helper's way back, on the way back of the next
/// start. The push-manager on the disk then starts. All old or all new.
#[test]
fn a_power_cut_at_any_point_leaves_one_version() {
    let one = |way: &'static str, missing: bool| {
        std::thread::spawn(move || {
            let mut n = 1;
            while cut_at(way, missing, n) {
                n += 1;
            }
            assert!(n >= 14, "{way}: only {} points", n - 1);
        })
    };
    let all = ["swap", "helper", "recover"].map(|way| [one(way, false), one(way, true)]);
    for thread in all.into_iter().flatten() {
        thread.join().unwrap();
    }
}

fn cut_at(way: &str, missing: bool, n: usize) -> bool {
    let place = Folder::new();
    let out = Command::new("/proc/self/exe")
        .args([
            "--exact",
            "update::finish::tests::the_one_that_is_cut",
            "--ignored",
            "--nocapture",
        ])
        .env("CUT_WAY", way)
        .env("CUT_AT", n.to_string())
        .env("CUT_MISSING", if missing { "1" } else { "" })
        .env("TMPDIR", &place.0)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return false;
    }
    assert_eq!(
        out.status.code(),
        Some(CUT),
        "{:?} {said}",
        out.status.signal()
    );
    let at = said
        .lines()
        .find_map(|l| l.split_once("CUT "))
        .unwrap()
        .1
        .to_owned();
    // "helper" makes two folders. The first is the Push, and the disk gives them in any order
    let all = fs::read_dir(&place.0).unwrap();
    let left = all.map(|e| e.unwrap().path()).min().unwrap();
    // the same Push, in this process
    let mut w = World::new(OLD);
    fs::remove_dir_all(&w.top.0).unwrap();
    fs::rename(&left, &w.top.0).unwrap();
    let missing = if missing { &GUARDS[..] } else { &[] };

    // a start of the Push app now reads this mix
    let [_, hook, known, watch, guard, manager] = ORDER.map(|p| w.state(p) == "new");
    for (reader, read) in [
        (guard, watch),
        (watch, known),
        (known, hook),
        (manager, guard),
    ] {
        assert!(!reader || read, "{at}: {:?}", ORDER.map(|p| w.state(p)));
    }
    let (running, want) = if manager { (NEW, "new") } else { (OLD, "old") };
    // the record has the paths of the other folder
    let record = w.dir().join(PENDING);
    if let Ok(text) = fs::read_to_string(&record) {
        let text = text.replace(left.to_str().unwrap(), w.top.0.to_str().unwrap());
        fs::write(&record, text).unwrap();
    }
    assert!(starts(&mut w, running), "{at}");
    w.all(want, missing);
    let script = fs::read_to_string(w.script().join("__init__.py")).unwrap();
    assert_eq!(script, want, "{at}");
    assert!(!w.has_record() && !w.dir().join(STAGING).exists(), "{at}");
    true
}

#[test]
#[ignore = "another one starts it: it is cut"]
fn the_one_that_is_cut() {
    let word = |name: &str| std::env::var(name).unwrap();
    let mut left: usize = word("CUT_AT").parse().unwrap();
    let arm = move || {
        on_cut(Some(Box::new(move |what| {
            left -= 1;
            if left == 0 {
                println!("CUT {what}");
                std::process::exit(CUT);
            }
        })));
    };
    let mut w = World::new(OLD);
    if !word("CUT_MISSING").is_empty() {
        GUARDS
            .iter()
            .for_each(|p| fs::remove_file(w.dest(p)).unwrap());
    }
    fs::create_dir_all(w.script()).unwrap();
    fs::write(w.script().join("__init__.py"), "old").unwrap();
    w.files
        .insert("remote-script/PushHack/__init__.py".into(), b"new".into());
    let release = w.add(NEW, NEW, &["release"]);
    match word("CUT_WAY").as_str() {
        "swap" => {
            arm();
            w.run(&release).unwrap();
        }
        "helper" => {
            w.run(&release).unwrap();
            arm();
            let mut s = swapped(Box::new(|_, _, _| Err("down".into())));
            finish(&w.dir(), &mut s.play).unwrap_err();
        }
        _ => {
            // cut before push-manager went in, and again on the way back
            on_cut(Some(Box::new(|what| {
                assert_ne!(what, "before the swap of push-manager/push-manager");
            })));
            let run = std::panic::AssertUnwindSafe(|| w.run(&release).map(drop));
            assert!(std::panic::catch_unwind(run).is_err());
            arm();
            recover(&w.setup(), Path::new("/proc"));
        }
    }
    std::process::exit(0);
}
