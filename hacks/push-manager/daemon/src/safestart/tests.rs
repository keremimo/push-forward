use super::hook::tests::{HOOK, LAUNCHER, LAUNCHER_HOOK, PLAIN, UNREADABLE, procs};
use super::*;
use crate::tests::go::{Folder, until};
use crate::tests::part::Part;
use axum::body::Body;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::time::Instant;

/// A push-display folder with the guard, and a push-catalog that writes down how it is called.
struct Push {
    top: Folder,
    guard: Arc<Guard>,
}

const OK: &str = ":";

impl Push {
    fn new(files: &[(&str, &str)]) -> Push {
        let top = Folder::new();
        fs::create_dir_all(top.0.join("push-display/guard")).unwrap();
        fs::create_dir(top.0.join("proc")).unwrap();
        let mut guard = Guard::new(&top.0.join("push-display"), Vec::new(), || false);
        guard.init = top.0.join("push3");
        guard.catalog = top.0.join("push-catalog");
        guard.proc = top.0.join("proc"); // no Push3: "last" says it
        guard.has_timeout = Some(true);
        let push = Push {
            top,
            guard: Arc::new(guard),
        };
        push.put("start-guard", "#!/bin/sh\n");
        push.put("guard-watch", "#!/bin/sh\nexit 0\n");
        push.put("known-os", "3.23\n");
        push.put("guard/os", "3.23\n");
        push.put("guard/last", "on\n");
        files.iter().for_each(|(name, text)| push.put(name, text));
        push.init(&[&push.new_line("timeout 3 ")]);
        push.catalog("echo '>> a: off'", "echo '>> a: on'");
        push
    }

    fn set(&mut self) -> &mut Guard {
        Arc::get_mut(&mut self.guard).unwrap()
    }
    fn dir(&self) -> PathBuf {
        self.top.0.join("push-display")
    }
    fn at(&self) -> String {
        self.dir().to_str().unwrap().into()
    }
    fn put(&self, name: &str, text: &str) {
        let path = self.dir().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn drop(&self, name: &str) {
        let path = self.dir().join(name);
        let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(path));
    }
    fn file(&self, name: &str) -> String {
        let text = fs::read_to_string(self.dir().join(name));
        text.map_or("-".into(), |t| t.trim().into())
    }
    fn script(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// /etc/init.d/push3 with these lines before the launcher.
    fn init(&self, lines: &[&str]) {
        let lines = lines.join("\n");
        let text = format!(
            "#!/bin/sh\nif [ \"$1\" = \"start\" ]; then\n# push-hack: push-display\n{lines}\n    start-stop-daemon -S -- push3-launcher.py\nfi\n"
        );
        Push::script(&self.top.0.join("push3"), &text);
    }
    fn new_line(&self, timeout: &str) -> String {
        let dir = self.at();
        format!(
            r#"H=$({timeout}sh {dir}/start-guard 2>/dev/null) || H=; [ "$H" = {dir}/push_hook.so ] && [ -r "$H" ] && export LD_PRELOAD="$H" # push_hook"#
        )
    }
    fn old_line(&self) -> String {
        format!("export LD_PRELOAD={}/push_hook.so", self.at())
    }

    /// Shell code for each flag. Each call also notes what "off" says then.
    fn catalog(&self, suspend: &str, resume: &str) {
        let (off, log) = (self.dir().join("guard/off"), self.top.0.join("log"));
        let text = format!(
            "#!/bin/sh\necho \"$* off=$(cat '{}' 2>/dev/null)\" >>'{}'\ncase \"$1\" in\n-suspend) {suspend} ;;\n-resume) {resume} ;;\nesac\n",
            off.display(),
            log.display()
        );
        Push::script(&self.top.0.join("push-catalog"), &text);
    }
    fn calls(&self) -> Vec<String> {
        let text = fs::read_to_string(self.top.0.join("log")).unwrap_or_default();
        text.lines().map(Into::into).collect()
    }

    #[track_caller]
    fn is(&self, screen: &str, reason: &str, next: &str) {
        let s = self.guard.state();
        let word = |on| if on { "on" } else { "off" };
        assert_eq!(
            (word(s.screen), &*s.reason, word(s.next)),
            (screen, reason, next)
        );
    }

    #[track_caller]
    fn fails(&self, done: Done, with: &str) -> Trouble {
        let e = done.unwrap_err();
        assert!(e.text().contains(with), "{e:?}, not {with}");
        e
    }
    fn on_fails(&self, with: &str) -> Trouble {
        self.fails(self.guard.screen_on(), with)
    }
    fn prepare_fails(&self, with: &str) -> Trouble {
        self.fails(self.guard.prepare(), with)
    }
}

fn start_guard() -> String {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../push-display/start-guard"
    );
    fs::read_to_string(path).unwrap()
}

type Files = &'static [(&'static str, &'static str)];

#[test]
fn the_files_say_why() {
    let all: [(&str, Files, &[&str], [&str; 3]); 29] = [
        ("fine", &[], &[], ["on", "", "on"]),
        (
            "update",
            &[("guard/last", "update\n"), ("guard/off", "update\n")],
            &[],
            ["off", "update", "off"],
        ),
        (
            "crashes",
            &[
                ("guard/last", "crashes\n"),
                ("guard/off", "crashes\n"),
                ("guard/starts", "3\n"),
            ],
            &[],
            ["off", "crashes", "off"],
        ),
        (
            "version",
            &[("guard/last", "version\n"), ("guard/os", "3.24\n")],
            &[],
            ["off", "version", "off"],
        ),
        (
            "version not readable",
            &[("guard/last", "version\n"), ("guard/os", "\n")],
            &[],
            ["off", "version", "off"],
        ),
        (
            "version allowed",
            &[("guard/os", "3.24\n"), ("guard/allowed-os", "3.24\n")],
            &[],
            ["on", "", "on"],
        ),
        (
            "other one allowed",
            &[
                ("guard/last", "version\n"),
                ("guard/os", "3.25\n"),
                ("guard/allowed-os", "3.24\n"),
            ],
            &[],
            ["off", "version", "off"],
        ),
        (
            "update before all",
            &[
                ("guard/last", "version\n"),
                ("guard/os", "3.24\n"),
                ("guard/off", "update\n"),
            ],
            &[],
            ["off", "update", "off"],
        ),
        // the watcher saw a crash loop, or the user prepared: from the next start
        (
            "loop just seen",
            &[("guard/off", "crashes\n")],
            &[],
            ["on", "crashes", "off"],
        ),
        (
            "prepared",
            &[("guard/off", "update\n")],
            &[],
            ["on", "update", "off"],
        ),
        (
            "damaged off",
            &[("guard/off", "\0?\n")],
            &[],
            ["on", "crashes", "off"],
        ),
        // first minute of a third start: still open, so no reason to show yet
        (
            "third start",
            &[("guard/starts", "3\n")],
            &[],
            ["on", "", "off"],
        ),
        (
            "two failed",
            &[("guard/starts", "2\n")],
            &[],
            ["on", "", "on"],
        ),
        (
            "bad count",
            &[("guard/starts", "009\n")],
            &[],
            ["on", "", "on"],
        ),
        (
            "no watcher",
            &[("guard/last", "off watcher\n")],
            &["guard-watch"],
            ["off", "watcher", "off"],
        ),
        (
            "broken watcher",
            &[
                ("guard/last", "off watcher\n"),
                ("guard-watch", "if then\n"),
            ],
            &[],
            ["off", "watcher", "off"],
        ),
        (
            "watcher is back",
            &[("guard/last", "off watcher\n")],
            &[],
            ["off", "watcher", "on"],
        ),
        (
            "watcher now gone",
            &[],
            &["guard-watch"],
            ["on", "watcher", "off"],
        ),
        (
            "word of tomorrow",
            &[("guard/last", "off moon\n")],
            &[],
            ["off", "moon", "off"],
        ),
        (
            "word without off",
            &[("guard/last", "moon\n")],
            &[],
            ["off", "moon", "off"],
        ),
        (
            "guard script gone",
            &[],
            &["start-guard"],
            ["on", "guard", "off"],
        ),
        ("last missing", &[], &["guard/last"], ["off", "state", "on"]),
        (
            "last empty",
            &[("guard/last", "")],
            &[],
            ["off", "state", "on"],
        ),
        ("guard never ran", &[], &["guard"], ["off", "state", "on"]),
        (
            "old install",
            &[],
            &["guard", "start-guard", "guard-watch", "known-os"],
            ["on", "", "on"],
        ),
        ("nothing there", &[], &[""], ["on", "", "on"]),
        (
            "known-os is gone",
            &[("guard/last", "version\n")],
            &["known-os"],
            ["off", "version", "off"],
        ),
        (
            "last without break",
            &[("guard/last", "on")],
            &[],
            ["on", "", "on"],
        ),
        (
            "not the whole word",
            &[("guard/os", "3.2\n")],
            &[],
            ["on", "version", "off"],
        ),
    ];
    for (name, files, drop, want) in all {
        println!("{name}");
        let p = Push::new(files);
        drop.iter().for_each(|name| p.drop(name));
        if ["old install", "nothing there"].contains(&name) {
            p.init(&[&p.old_line()]);
        }
        p.is(want[0], want[1], want[2]);
    }
}

#[test]
fn the_page_gets_the_fields_of_go() {
    let p = Push::new(&[]);
    let want = r#"{"screen":"on","reason":"","next":"on","os":"3.23","newest_plugins":[],"hacks_off":false,"quiet":false,"prepared":"","offer":""}"#;
    assert_eq!(p.guard.state().json().to_string(), want);
    p.guard.offer.set(offer::OFFERED);
    assert_eq!(p.guard.state().json()["offer"], "offered");
    p.guard
        .set_newest(&["Vital".into(), "Two\nlines".into()])
        .unwrap();
    assert_eq!(p.guard.state().newest, ["Vital", "Two lines"]);
    p.guard.set_newest(&[]).unwrap();
    assert!(p.guard.state().newest.is_empty());
    p.drop("guard");
    p.drop("start-guard");
    p.guard.set_newest(&["Vital".into()]).unwrap(); // old install
    assert_eq!(p.file("guard/newest-plugins"), "-");
}

/// What we say of the next start is what the real start-guard does.
#[test]
fn next_is_what_the_guard_does() {
    let script = start_guard();
    let one = |off: &str, starts: &str, os: &str| {
        let p = Push::new(&[("start-guard", &script), ("guard/allowed-os", "3.24\n")]);
        p.put("guard/os", &format!("{os}\n"));
        for (name, text) in [("guard/off", off), ("guard/starts", starts)] {
            if !text.is_empty() {
                p.put(name, &format!("{text}\n"));
            }
        }
        let want = p.guard.state().next;
        p.put("os-release", &format!("VERSION_ID=\"x-v{os}\"\n"));
        let done = Command::new("sh")
            .arg(p.dir().join("start-guard"))
            .env("GUARD_DIR", p.dir())
            .env("GUARD_PROC", p.top.0.join("proc"))
            .env("GUARD_PIDFILE", "/nowhere/pid")
            .env("GUARD_OS_RELEASE", p.dir().join("os-release"))
            .output()
            .unwrap();
        let said = String::from_utf8(done.stdout).unwrap();
        let got = said.trim() == format!("{}/push_hook.so", p.at());
        assert!(
            done.status.success() && got == want,
            "{off:?} {starts:?} {os:?}: guard {got}"
        );
        assert_eq!(
            p.guard.state().screen,
            got,
            "after {off:?} {starts:?} {os:?}"
        );
    };
    thread::scope(|s| {
        for off in ["", "update", "crashes", "x"] {
            s.spawn(move || {
                for starts in ["", "2", "3", "12", "03"] {
                    for os in ["3.23", "3.24", "3.25", ""] {
                        one(off, starts, os);
                    }
                }
            });
        }
    });
}

/// All combinations. A wrong "ready": the Push freezes in the update.
#[test]
fn ready_only_when_it_is_safe() {
    // Push3 or its launcher: hook, no hook, cannot be read
    let rows = [
        (Some(HOOK), false, "restart"),
        (Some(PLAIN), false, "restart"),
        (Some(UNREADABLE), false, "restart"),
        (Some(LAUNCHER_HOOK), false, "restart"),
        (Some(LAUNCHER), false, "restart"),
        (None, false, "restart"),
        (Some(HOOK), true, "restart"), // some seconds, then quiet ends
        (Some(PLAIN), true, "ready"),
        (Some(UNREADABLE), true, "unchecked"),
        (Some(LAUNCHER_HOOK), true, "starting"), // the next Push3 has it too
        (Some(LAUNCHER), true, "starting"),
        (None, true, "unchecked"),
    ];
    let mut ready = 0;
    for (process, quiet, word) in rows {
        for (off, note, last) in (0..16).map(|n| (n & 1 > 0, n & 2 > 0, n >> 2)) {
            let last = ["on", UPDATE, CRASHES, "-"][last]; // must not matter
            let mut p = Push::new(&[]);
            p.put("guard/last", last);
            if last == "-" {
                p.drop("guard/last");
            }
            if off {
                p.put("guard/off", "update\n");
            }
            if note {
                p.put("guard/suspended", "hacks\n");
            }
            let proc = process.map(|one| procs(&[one]));
            p.set().proc = proc.as_ref().map_or("/none".into(), |f| f.0.clone());
            p.set().quiet = Box::new(move || quiet);
            let s = p.guard.state();
            let word = if off { word } else { "" };
            assert_eq!(
                (s.prepared, s.quiet, s.hacks_off),
                (word, quiet, note),
                "{s:?}"
            );
            if s.prepared == "ready" {
                ready += 1;
                assert!(!s.screen && !s.next && s.reason == UPDATE);
            }
            let screen = match process {
                Some(HOOK) => true, // Push3 itself says it
                Some(PLAIN) => false,
                _ => last == "on",
            };
            assert_eq!(s.screen, screen, "{s:?}");
        }
    }
    assert_eq!(ready, 8);

    // the next start is not safe
    let changes: [fn(&Push); 3] = [
        |p| p.init(&[&p.old_line()]),
        |p| p.drop("start-guard"),
        |p| p.put("guard/off", "crashes\n"),
    ];
    for change in changes {
        let mut p = Push::new(&[("guard/off", "update\n"), ("guard/last", "update\n")]);
        let proc = procs(&[PLAIN]);
        p.set().proc = proc.0.clone();
        p.set().quiet = Box::new(|| true);
        assert_eq!(p.guard.state().prepared, "ready");
        change(&p);
        assert_eq!(p.guard.state().prepared, "");
    }
}

#[test]
fn push3_says_if_the_screen_is_on() {
    let all: [(Files, bool, bool, [&str; 3]); 7] = [
        (&[], false, false, ["off", "guard", "off"]),
        (&[], false, true, ["on", "guard", "off"]),
        (&[("guard/last", "crashes\n")], true, true, ["on", "", "on"]),
        (&[], true, false, ["off", "", "on"]),
        (
            &[("guard/starts", "3\n")],
            true,
            false,
            ["off", "crashes", "off"],
        ),
        (&[("guard/starts", "3\n")], true, true, ["on", "", "off"]),
        (
            &[("guard/last", "update\n"), ("guard/off", "update\n")],
            true,
            true,
            ["on", "update", "off"],
        ),
    ];
    for (files, line, hook, want) in all {
        let mut p = Push::new(files);
        if !line {
            p.init(&[]);
        }
        let proc = procs(&[if hook { HOOK } else { PLAIN }]);
        p.set().proc = proc.0.clone();
        p.is(want[0], want[1], want[2]);
        if files.is_empty() {
            p.init(&[&p.old_line()]);
            p.is(if hook { "on" } else { "off" }, "", "on");
        }
    }
}

#[test]
fn prepare_turns_hacks_off_first_and_the_screen_last() {
    let p = Push::new(&[]);
    assert!(!p.guard.updating());
    p.guard.prepare().unwrap();
    assert_eq!(p.calls(), ["-suspend off="]);
    assert!(p.file("guard/off") == UPDATE && p.guard.updating());
    p.is("on", "update", "off");
    let mode = fs::metadata(p.dir().join("guard/off"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644);
    let left = fs::read_dir(p.dir().join("guard")).unwrap().count();
    assert_eq!(left, 4); // os, last, off, suspended
    p.guard.prepare().unwrap(); // again: no harm
}

#[test]
fn an_old_install_is_not_touched() {
    for drop in [&["guard", "start-guard"][..], &["guard"], &["start-guard"]] {
        let p = Push::new(&[]);
        drop.iter().for_each(|name| p.drop(name));
        assert_eq!(p.guard.prepare(), Err(Trouble::NoGuard));
        assert!(p.calls().is_empty() && p.file("guard/off") == "-");
        if drop.len() == 2 {
            assert_eq!(p.guard.screen_on(), Err(Trouble::NoGuard));
        }
    }
    // no timeout program: install.sh leaves the line out, so it is no way out
    let mut p = Push::new(&[]);
    p.init(&[]);
    let proc = procs(&[HOOK]);
    p.set().proc = proc.0.clone();
    p.set().has_timeout = Some(false);
    assert_eq!(p.guard.prepare(), Err(Trouble::NoTimeout));
    assert_eq!(p.guard.screen_on(), Err(Trouble::NoTimeout));
    assert!(p.calls().is_empty() && p.file("guard/off") == "-");
    assert_eq!(p.guard.state().prepared, "");
    p.init(&[&p.old_line()]);
    assert_eq!(p.guard.prepare(), Err(Trouble::NoTimeout));
    // and how we look for it
    let bin = p.top.0.join("bin");
    fs::create_dir(&bin).unwrap();
    p.set().has_timeout = None;
    p.set().environment = vec![format!("PATH={}:/bin:/usr/bin", bin.display())];
    for (body, want) in [
        ("exit 127", Trouble::NoTimeout),
        (r#"[ "$1" = 3 ] && shift && exec "$@""#, Trouble::NoGuard),
    ] {
        Push::script(&bin.join("timeout"), &format!("#!/bin/sh\n{body}\n"));
        assert_eq!(p.guard.no_guard(), want);
    }
}

const BAD: &str = r#"echo "stopping push-hack-a"; echo ">> a: off"; echo ">> b: could not be turned off"; echo "suspend: exit status 1" >&2; exit 1"#;

#[test]
fn a_hack_that_stays_on_means_not_ready() {
    let p = Push::new(&[]);
    p.catalog(BAD, "echo '>> a: on'");
    let e = p.prepare_fails("b: could not be turned off");
    let text = "Not every add-on could be turned off, so your Push is not ready for an update: b: could not be turned off";
    assert_eq!(e.text(), text);
    assert_eq!(p.calls(), ["-suspend off=", "-resume off="]);
    p.is("on", "", "on");
    assert!(!p.guard.updating());
    // the way back fails too
    p.catalog(BAD, r#"echo ">> c: could not be turned on"; exit 1"#);
    let e = p.prepare_fails("b: could not");
    assert!(
        e.text()
            .starts_with("Not every add-on could be turned on again: c: could not be turned on. ")
    );
    // no list: the program says so on one line
    p.catalog(
        r#"echo "error: cannot write down which add-ons are on: nothing stopped" >&2; exit 1"#,
        OK,
    );
    p.prepare_fails(": cannot write down which add-ons are on: nothing stopped");

    let mut p = Push::new(&[]);
    p.set().catalog = "/none".into();
    p.prepare_fails("Your Push is not ready for an update: ");
    assert_eq!(
        (p.file("guard/off"), p.file("guard/suspended")),
        ("-".into(), "-".into())
    );
    p.is("on", "", "on");

    // prepared before, and now not any more: "ready" must go
    let p = Push::new(&[]);
    p.guard.prepare().unwrap();
    p.catalog(BAD, OK);
    p.prepare_fails("b: could");
    p.is("on", "", "on");

    // "off" cannot be written: hacks back on
    let p = Push::new(&[("guard/off/x", "")]);
    p.prepare_fails("not ready");
    assert!(p.calls().len() == 2 && p.calls()[1].starts_with("-resume"));
}

#[test]
fn a_catalog_that_hangs_is_ended() {
    let mut p = Push::new(&[]);
    p.set().limit = Duration::from_millis(300);
    let late = p.top.0.join("late");
    p.catalog(
        &format!("(sleep 2; touch '{}') ; echo done", late.display()),
        OK,
    );
    let begin = Instant::now();
    p.prepare_fails("push-catalog -suspend took too long");
    assert!(begin.elapsed() < Duration::from_millis(1900));
    assert!(p.calls() == ["-suspend off=", "-resume off="] && !p.guard.updating());
    thread::sleep(Duration::from_millis(2200).saturating_sub(begin.elapsed()));
    assert!(!late.exists()); // it does not go on while the hacks come back

    // a hack that keeps our output open is no reason to wait
    p.set().limit = Duration::from_secs(10);
    p.catalog("sleep 8 & echo '>> a: off'", OK);
    let begin = Instant::now();
    p.guard.prepare().unwrap();
    assert!(begin.elapsed() < Duration::from_secs(6));
}

#[test]
fn screen_on_takes_it_back() {
    // before the power cycle, and after it
    for (last, want) in [
        ("on\n", ["on", "", "on"]),
        ("update\n", ["off", "update", "on"]),
    ] {
        let p = Push::new(&[("guard/last", last), ("guard/starts", "2\n")]);
        p.guard.prepare().unwrap();
        p.guard.screen_on().unwrap();
        // files first: when one cannot be written, the hacks are still off and the Push still ready
        assert_eq!(p.calls(), ["-suspend off=", "-resume off="]);
        let files = ["guard/off", "guard/starts", "guard/allowed-os"].map(|f| p.file(f));
        assert_eq!(files, ["-", "0", "-"]);
        p.is(want[0], want[1], want[2]);
    }
    // crashes: hacks were never turned off
    let p = Push::new(&[
        ("guard/last", "crashes\n"),
        ("guard/off", "crashes\n"),
        ("guard/starts", "3\n"),
    ]);
    p.guard.screen_on().unwrap();
    assert!(p.calls().is_empty() && p.file("guard/starts") == "0");
    p.is("off", "crashes", "on");
}

#[test]
fn a_new_version_is_a_question_of_its_own() {
    let p = Push::new(&[("guard/last", "version\n"), ("guard/os", "3.24\n")]);
    p.guard.screen_on().unwrap();
    assert_eq!(p.file("guard/allowed-os"), "3.24");
    p.is("off", "version", "on");

    let p = Push::new(&[
        ("guard/last", "update\n"),
        ("guard/off", "update\n"),
        ("guard/os", "3.24\n"),
    ]);
    p.guard.screen_on().unwrap();
    assert_eq!(p.file("guard/allowed-os"), "-");
    p.is("off", "version", "off");
    p.guard.screen_on().unwrap();
    p.is("off", "update", "on"); // why it is off now

    // not known: the guard would leave the hook out all the same
    let p = Push::new(&[("guard/last", "version\n"), ("guard/os", "\n")]);
    p.on_fails("cannot be read");
}

#[test]
fn trouble_on_the_way_back_is_said() {
    // one hack does not start: the screen comes back all the same
    let p = Push::new(&[("guard/last", "update\n"), ("guard/off", "update\n")]);
    p.catalog(
        OK,
        r#"echo ">> a: could not be turned on"; echo ">> b: on"; exit 1"#,
    );
    let e = p.on_fails("could be turned on: a: could not be turned on");
    assert!(!e.text().contains("b: on"));
    p.is("off", "suspended", "on");
    p.put("guard/last", "on\n"); // power cycle
    p.is("on", "suspended", "on");
    p.catalog(OK, OK);
    p.guard.screen_on().unwrap();
    p.is("on", "", "on");

    // it cannot help
    for files in [
        &[("guard/last", "off watcher\n"), ("guard-watch", "")][..],
        &[("guard/last", "off moon\n")],
    ] {
        let e = Push::new(files).guard.screen_on().unwrap_err();
        assert_eq!(e, Trouble::Other("Run install.sh from a computer.".into()));
    }
    // the guard could not write its answer: the real error, or fine when that is over
    let p = Push::new(&[("guard/starts/x", "")]);
    p.drop("guard/last");
    p.on_fails("starts");
    p.is("off", "state", "on");
    p.drop("guard/starts");
    p.guard.screen_on().unwrap();
    // count cannot be written: "off" stays, so that the button stays
    let p = Push::new(&[
        ("guard/last", "crashes\n"),
        ("guard/off", "crashes\n"),
        ("guard/starts/x", ""),
    ]);
    p.on_fails("starts");
    assert_eq!(p.file("guard/off"), CRASHES);
    // hacks stay off, the Push stays ready
    let p = Push::new(&[]);
    p.guard.prepare().unwrap();
    p.put("guard/starts/x", "");
    p.on_fails("starts");
    assert_eq!(p.calls(), ["-suspend off="]);
    p.is("on", "update", "off");

    // after the power cycle the user takes it back, and the hacks do not come
    for resume in ["exit 75", r#"echo ">> a: did not start"; exit 1"#] {
        let p = Push::new(&[]);
        p.guard.prepare().unwrap();
        p.put("guard/last", "update\n");
        p.catalog(OK, resume);
        p.on_fails("not every add-on could be turned on");
        p.is("off", "suspended", "on");
        p.catalog(OK, OK);
        p.guard.screen_on().unwrap();
        p.is("off", "update", "on");
    }
}

/// Hacks are off and the screen cannot come back here: hacks can.
#[test]
fn hacks_come_back_with_a_broken_guard() {
    let all: [(Files, &str, bool); 3] = [
        (&[], "start-guard", true),
        (&[], "none", false),
        (&[("guard/last", "off watcher\n")], "guard-watch", true),
    ];
    for (files, drop, line) in all {
        let p = Push::new(files);
        p.put("guard/suspended", "hacks\n");
        p.drop(drop);
        if !line {
            p.init(&[]);
        }
        let before = p.guard.state();
        assert!([GUARD, WATCHER].contains(&&*before.reason) && before.hacks_off);
        p.guard.screen_on().unwrap();
        assert_eq!(p.calls().len(), 1);
        let after = p.guard.state();
        assert!(after.reason == before.reason && !after.hacks_off);
        p.guard.screen_on().unwrap_err(); // nothing left that it can do
    }
}

#[test]
fn links_are_not_followed() {
    let p = Push::new(&[]);
    let victim = p.top.0.join("victim");
    fs::write(&victim, "mine").unwrap();
    for name in ["off", "off.manager", "starts", "starts.manager"] {
        symlink(&victim, p.dir().join("guard").join(name)).unwrap();
    }
    p.guard.prepare().unwrap();
    p.guard.screen_on().unwrap();
    assert_eq!(fs::read_to_string(&victim).unwrap(), "mine");
    // the folder itself
    let p = Push::new(&[]);
    let out = p.top.0.join("out");
    fs::create_dir(&out).unwrap();
    p.drop("guard");
    symlink(&out, p.dir().join("guard")).unwrap();
    let _ = p.guard.prepare();
    assert_eq!(fs::read_dir(out).unwrap().count(), 0);
}

/// Only the line in the start script counts.
#[test]
fn prepare_asks_the_start_script() {
    let p = Push::new(&[]);
    let dir = p.at();
    let (new, plain, old) = (p.new_line("timeout 3 "), p.new_line(""), p.old_line());
    let old_comment = format!("# {old}");
    let new_comment = format!("  #{plain}");
    let command = format!("LD_PRELOAD={dir}/push_hook.so start-it");
    let planned = format!("sh {dir}/start-guard planned");
    for (lines, asked, is_old) in [
        (&[&*new][..], true, false),
        (&[&plain], true, false),
        (&[&old_comment, &plain], true, false),
        (&[&old], false, true),
        (&[&command], false, true),
        (&[], false, false),
        (&[&new_comment], false, false),
        (&[&old, &plain], false, true),
        (&[&plain, &old], false, true),
        (&[&planned], false, false),
    ] {
        p.init(lines);
        for name in ["guard/off", "guard/suspended", "guard/starts"] {
            p.drop(name);
        }
        p.put("guard/last", "on\n");
        let calls = p.calls().len();
        let done = p.guard.prepare();
        if asked {
            done.unwrap();
            assert!(!p.guard.state().next);
            continue;
        }
        assert_eq!(done, Err(Trouble::NoGuard), "{lines:?}");
        assert_eq!(p.calls().len(), calls);
        assert_eq!([p.file("guard/off"), p.file("guard/suspended")], ["-", "-"]);
        // old line: hook is always loaded, "off" or not. No line: never
        if is_old {
            p.is("on", "", "on");
            p.put("guard/off", "update\n");
            p.is("on", "", "on");
            continue;
        }
        p.is("on", "guard", "off");
        p.put("guard/last", "crashes\n");
        p.is("off", "guard", "off");
        p.put("guard/off", "update\n");
        p.is("off", "update", "off");
        assert_eq!(p.guard.screen_on(), Err(Trouble::NoGuard));
    }
    fs::remove_file(p.top.0.join("push3")).unwrap();
    assert_eq!(p.guard.prepare(), Err(Trouble::NoGuard));
    // old line, guard never answered: the hook is loaded
    let p = Push::new(&[]);
    p.init(&[&p.old_line()]);
    p.drop("guard/last");
    p.is("on", "", "on");
}

/// Power cut or kill in the middle of Prepare: hacks are off, "off" is not there.
#[test]
fn a_prepare_that_is_cut_offers_the_way_back() {
    let p = Push::new(&[("guard/suspended", "hacks\n")]);
    p.is("on", "suspended", "on");
    p.guard.screen_on().unwrap();
    assert!(p.calls() == ["-resume off="] && p.file("guard/suspended") == "-");
    p.is("on", "", "on");
    // another reason goes first
    p.put("guard/suspended", "hacks\n");
    p.put("guard/off", "crashes\n");
    p.is("on", "crashes", "off");
    // screen still off from the last start, back at the next: hacks are the news
    p.drop("guard/off");
    for last in [UPDATE, CRASHES, VERSION] {
        p.put("guard/last", last);
        p.is("off", "suspended", "on");
    }
    // the note is there before the first hack goes off, and no bar meanwhile
    let p = Push::new(&[]);
    let dir = p.at();
    p.catalog(&format!("cp '{dir}/guard/suspended' '{dir}/seen'; while [ ! -e '{dir}/gate' ]; do sleep 0.02; done"), OK);
    let guard = p.guard.clone();
    let runs = thread::spawn(move || guard.prepare());
    until("suspend", || p.file("seen") == "hacks");
    p.is("on", "", "on");
    assert!(p.guard.running());
    p.put("gate", "");
    runs.join().unwrap().unwrap();
    assert!(!p.guard.running());
}

#[test]
fn a_late_resume_keeps_others_away() {
    let mut p = Push::new(&[("guard/suspended", "hacks\n")]);
    p.set().limit = Duration::from_millis(200);
    let gate = p.dir().join("gate");
    p.catalog(
        OK,
        &format!("while [ ! -e '{}' ]; do sleep 0.02; done", gate.display()),
    );
    p.on_fails("push-catalog -resume took too long");
    for done in [p.guard.prepare(), p.guard.screen_on()] {
        assert!(matches!(done, Err(Trouble::Busy(_))));
    }
    assert!(p.guard.running() && p.calls() == ["-resume off="] && p.file("guard/off") == "-");
    p.put("gate", "");
    until("late", || !p.guard.running());
    p.is("on", "", "on");
}

/// Somebody installs a hack: not now, and nothing was turned off.
#[test]
fn a_busy_catalog_is_no_failure() {
    let locked = r#"echo "Something else is running in Push Catalog." >&2; exit 75"#;
    let text = "Your Push is not ready for an update: Something else is running in Push Catalog.";
    let p = Push::new(&[]);
    p.catalog(locked, locked);
    assert_eq!(p.guard.prepare(), Err(Trouble::Busy(text.into())));
    assert_eq!(p.calls(), ["-suspend off="]);
    p.is("on", "", "on");
    p.put("guard/suspended", "hacks\n"); // an old note stays, and the way back
    assert!(matches!(p.guard.prepare(), Err(Trouble::Busy(_))));
    p.is("on", "suspended", "on");
    assert!(matches!(p.guard.screen_on(), Err(Trouble::Busy(_))));
    p.is("on", "suspended", "on");
    // prepared before: still ready, so do not say that it is not
    p.catalog(OK, OK);
    p.guard.prepare().unwrap();
    p.catalog(locked, locked);
    assert_eq!(
        p.guard.prepare(),
        Err(Trouble::Busy(
            "Something else is running in Push Catalog.".into()
        ))
    );
    p.is("on", "update", "off");
}

fn ask(changes: &Arc<Changes>, method: &str, path: &str) -> (u16, String) {
    let request = axum::http::Request::builder().method(method).uri(path);
    let answer = Part::ask(
        routes(changes.clone()),
        request.body(Body::empty()).unwrap(),
    );
    let text = String::from_utf8(answer.body().to_vec()).unwrap();
    (answer.status().as_u16(), text)
}

#[test]
fn the_routes_take_the_turn() {
    let (p, part) = (Push::new(&[]), Part::new());
    let changes = Changes::new(p.guard.clone(), part.app.link.clone());
    let (status, text) = ask(&changes, "GET", "/api/safestart");
    assert!(
        status == 200 && text.starts_with("{\n  \"screen\": \"on\",\n"),
        "{text}"
    );
    for (method, path, says) in [
        ("POST", "/api/safestart", "GET required\n"),
        ("GET", "/api/safestart/prepare", "POST required\n"),
        ("GET", "/api/safestart/on", "POST required\n"),
    ] {
        assert_eq!(ask(&changes, method, path), (405, says.into()));
    }
    // another turn: nothing is touched
    let held = part.app.link.turn(crate::link::Turn::Restart).unwrap();
    let no = "{\"error\":\"Live is restarting. Try again when it is done.\",\"ok\":false}\n";
    let refused = ask(&changes, "POST", "/api/safestart/prepare");
    assert_eq!(refused, (409, no.into()));
    drop(held);
    part.app.link.system_update(true);
    let no =
        "{\"error\":\"An AbletonOS update runs. Let it finish, then try again.\",\"ok\":false}\n";
    for path in ["/api/safestart/prepare", "/api/safestart/on"] {
        assert_eq!(ask(&changes, "POST", path), (409, no.into()));
    }
    part.app.link.system_update(false);
    assert!(p.calls().is_empty());

    let (status, text) = ask(&changes, "POST", "/api/safestart/prepare");
    assert!(status == 200 && text.starts_with("{\n  \"ok\": true,\n  \"state\": {\n    \"screen\": \"on\",\n    \"reason\": \"update\""), "{text}");
    part.took(&["Restart", "Restart over", "Prepare", "Prepare over"]);
    assert_eq!(ask(&changes, "POST", "/api/safestart/on").0, 200);
    p.catalog(BAD, OK);
    let (status, text) = ask(&changes, "POST", "/api/safestart/prepare");
    assert!(
        status == 500
            && text.contains("b: could not be turned off")
            && text.ends_with("\"ok\":false}\n")
    );
    p.catalog("exit 75", OK);
    assert_eq!(ask(&changes, "POST", "/api/safestart/prepare").0, 409);
    p.init(&[]);
    let no = "{\"error\":\"Run install.sh once from a computer.\",\"ok\":false}\n";
    assert_eq!(
        ask(&changes, "POST", "/api/safestart/prepare"),
        (501, no.into())
    );
}
