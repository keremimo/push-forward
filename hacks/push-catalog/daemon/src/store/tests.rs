//! First the cases of the old shell program, with their names, then what is new.

use super::*;
use crate::file::tests::synced;
use crate::lock::tests::{Folder, pipe, soon};
use crate::places::tests::below;
use crate::service::tests::{kill, lives, pid, program};
use rustix::process::{Pid, Signal};
use std::fs::Permissions;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

mod install;

/// Stands for a service: lives longer than any test. With 60 s it ended in a test that was slow under Rosetta
const SLEEPS: &str = "#!/bin/sh\nexec sleep 600\n";
const ENDS: &str = "#!/bin/sh\nexit 0\n";
const SLOW: &str = "#!/bin/sh\ntrap 'sleep 2; exit 0' TERM\nwhile :; do sleep 0.1; done\n";
const CORE: [&str; 3] = ["push-manager", "push-display", "push-catalog"];

/// A Push in a folder. Hacks that still run end with it.
struct Push {
    p: Places,
    t: Folder,
}

type Act = fn(&Places, &str, Say) -> Done;
type All = fn(&Places, Say) -> Done;

impl Push {
    /// Empty; the core hack is there as on a real one.
    fn new() -> Push {
        let t = Folder::new();
        let p = below(&t.0);
        for dir in ["data/hacks", "initd", "run"] {
            fs::create_dir_all(t.0.join(dir)).unwrap();
        }
        let push = Push { p, t };
        push.rc_folders(true);
        push.hack("push-manager", "push-manager");
        push
    }

    fn rc_folders(&self, there: bool) {
        for n in 2..=5 {
            let dir = self.p.rc.join(format!("rc{n}.d"));
            if there {
                fs::create_dir_all(dir).unwrap();
            } else {
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    fn hack(&self, id: &str, binary: &str) {
        self.json(
            id,
            &format!("{{\"id\":\"{id}\",\"version\":\"1\",\"binary\":\"{binary}\"}}\n"),
        );
        if !binary.is_empty() {
            program(&self.p.hack(id).join(binary), SLEEPS);
        }
    }

    fn json(&self, id: &str, text: &str) {
        fs::create_dir_all(self.p.hack(id)).unwrap();
        fs::write(self.p.hack(id).join("hack.json"), text).unwrap();
    }

    /// Init script that does this. $1: what it is asked.
    fn script_that(&self, id: &str, does: &str) {
        program(&self.p.script(id), &format!("#!/bin/sh\n{does}\n"));
    }

    /// Stub service: says what it was asked.
    fn script(&self, id: &str) {
        self.script_that(id, &format!("echo \"$1 push-hack-{id}\""));
    }

    fn link_at(&self, id: &str) -> PathBuf {
        self.p.rc.join(format!("rc2.d/S99push-hack-{id}"))
    }

    fn link(&self, id: &str) {
        symlink(self.p.script(id), self.link_at(id)).unwrap();
    }

    fn on(&self, ids: &[&str]) {
        for id in ids {
            self.hack(id, "run");
            self.script(id);
            self.link(id);
        }
    }

    /// a, b on; c off; a core hack on
    fn abc(&self) {
        self.on(&["a", "b", "push-manager"]);
        self.hack("c", "run");
        self.script("c");
    }

    fn linked(&self, id: &str) -> bool {
        service::has_link(&self.p, id)
    }

    fn enabled(&self, text: &str) {
        fs::write(self.p.list(), text).unwrap();
    }

    fn list(&self) -> Option<String> {
        fs::read_to_string(self.p.list()).ok()
    }

    #[track_caller]
    fn list_is(&self, want: &str) {
        assert_eq!(self.list().as_deref(), Some(want));
    }

    fn all(&self, f: All) -> (bool, String) {
        let mut said = String::new();
        let ok = f(&self.p, &mut |line| said.extend([line, "\n"])).is_ok();
        (ok, said)
    }

    fn act(&self, f: Act, id: &str) -> (bool, String) {
        let mut said = String::new();
        let ok = f(&self.p, id, &mut |line| said.extend([line, "\n"])).is_ok();
        (ok, said)
    }

    #[track_caller]
    fn good(&self, (ok, said): (bool, String)) -> String {
        assert!(ok, "{said}");
        said
    }

    #[track_caller]
    fn bad(&self, (ok, said): (bool, String)) -> String {
        assert!(!ok, "{said}");
        said
    }
}

impl Drop for Push {
    fn drop(&mut self) {
        for file in fs::read_dir(self.t.0.join("run")).into_iter().flatten() {
            let text = fs::read_to_string(file.unwrap().path()).unwrap_or_default();
            if let Ok(pid) = text.trim().parse() {
                kill(pid);
            }
        }
    }
}

#[track_caller]
fn has(text: &str, lines: &[&str]) {
    for line in lines {
        assert!(text.lines().any(|l| l == *line), "no {line:?} in:\n{text}");
    }
}

// --- self_test_enabled ---

#[test]
fn enable_disable_remove_change_the_list() {
    let t = Push::new();
    t.good(t.all(remember));
    t.list_is("");
    for id in ["b", "a"] {
        t.hack(id, "run");
        t.script(id);
        t.good(t.act(enable, id));
    }
    t.list_is("a\nb\n");
    t.good(t.act(disable, "a"));
    t.list_is("b\n");
    let said = t.good(t.act(enable, "a"));
    assert_eq!(said, "restart push-hack-a\n>> enabled a\n");
    t.list_is("a\nb\n");
    let said = t.good(t.act(remove, "b"));
    assert_eq!(said, "stop push-hack-b\n>> removed b\n");
    t.list_is("a\n");
    assert!(!t.p.hack("b").exists() && !t.p.script("b").exists() && !t.linked("b"));
}

#[test]
fn core_hacks_never_go_in() {
    let t = Push::new();
    t.on(&["a"]);
    t.good(t.all(remember));
    t.script("push-manager");
    t.good(t.act(enable, "push-manager"));
    assert!(t.linked("push-manager"));
    t.list_is("a\n");
}

// W2
#[test]
fn remove_and_disable_refuse_them_and_touch_nothing() {
    let t = Push::new();
    t.on(&["a"]);
    t.on(&CORE);
    t.good(t.all(remember));
    for id in CORE {
        assert_eq!(
            t.bad(t.act(remove, id)),
            format!(
                "error: '{id}' is part of the base install — use scripts/uninstall.sh to remove it\n"
            )
        );
        assert_eq!(
            t.bad(t.act(disable, id)),
            format!(
                "error: '{id}' is part of the base install — disabling it from here could lock you out; use scripts/uninstall.sh if you really want it gone\n"
            )
        );
        assert!(t.linked(id) && t.p.script(id).exists() && t.p.hack(id).join("hack.json").exists());
    }
    t.list_is("a\n");
}

#[test]
fn enable_takes_them_back_but_not_push_catalog() {
    let t = Push::new();
    for id in CORE {
        t.hack(id, "run");
        t.script(id);
    }
    for id in &CORE[..2] {
        has(
            &t.good(t.act(enable, id)),
            &[&format!("restart push-hack-{id}")],
        );
        assert!(t.linked(id));
    }
    assert_eq!(
        t.bad(t.act(enable, "push-catalog")),
        "error: 'push-catalog' is running already\n"
    );
    assert!(!t.linked("push-catalog"));
}

#[test]
fn a_restart_that_fails_does_not_lose_the_record_of_an_enable() {
    let t = Push::new();
    t.enabled("");
    t.hack("a", "run");
    t.script_that("a", "echo \"$1 push-hack-a\"; exit 1");
    let said = t.good(t.act(enable, "a"));
    assert_eq!(
        said,
        "restart push-hack-a\n>> a: did not start\n>> enabled a\n"
    );
    t.list_is("a\n");
}

#[test]
fn a_bad_id_is_refused() {
    let t = Push::new();
    fs::write(t.p.push_hack.join("canary"), "").unwrap();
    for f in [remove, disable, enable] {
        for id in ["..", "../a", "a/..", "x/y", "", "A", "a\n", "-a"] {
            assert_eq!(
                t.bad(t.act(f, id)),
                format!("error: invalid id: {id}\n"),
                "{id}"
            );
        }
    }
    assert!(t.p.push_hack.join("canary").exists() && t.p.hacks().exists());
}

#[test]
fn remember_makes_a_missing_list_and_never_changes_one() {
    let t = Push::new();
    t.on(&["a", "push-manager"]);
    t.hack("b", "run");
    t.script("b");
    t.hack("c", "");
    t.good(t.all(remember));
    t.list_is("a\n");
    fs::remove_file(t.link_at("a")).unwrap();
    t.link("b");
    t.good(t.all(remember));
    t.list_is("a\n");
}

#[test]
fn remember_makes_no_list_when_scripts_are_gone() {
    let t = Push::new();
    t.hack("a", "run");
    t.hack("b", "run");
    t.good(t.all(remember));
    assert_eq!(t.list(), None);
    // one script is back: b has none, so it counts as on
    t.script("a");
    t.good(t.act(enable, "a"));
    t.list_is("a\nb\n");
}

#[test]
fn one_hack_without_a_script_is_no_update() {
    let t = Push::new();
    t.on(&["a"]);
    t.hack("b", "run");
    t.script("b");
    t.hack("dev", "run");
    t.good(t.all(remember));
    t.list_is("a\ndev\n");
    let mode = fs::metadata(t.p.list()).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o644);
}

#[test]
fn a_hack_json_that_cannot_be_read_no_list_made() {
    let t = Push::new();
    t.json("a", "broken\n");
    t.on(&["b"]);
    t.good(t.all(remember));
    assert_eq!(t.list(), None);
}

#[test]
fn a_folder_with_neither_hack_json_nor_script_is_no_hack() {
    let t = Push::new();
    t.on(&["a"]);
    fs::create_dir(t.p.hack("junk")).unwrap();
    t.good(t.all(remember));
    t.list_is("a\n");
}

#[test]
fn a_turned_off_hack_with_a_broken_hack_json() {
    let t = Push::new();
    t.on(&["a"]);
    t.json("b", "broken\n");
    t.script("b");
    t.good(t.all(remember));
    t.list_is("a\n");
    fs::create_dir(t.p.hack("junk")).unwrap();
    let said = t.good(t.all(repair));
    has(&said, &[">> a: on", ">> b: skipped, cannot read hack.json"]);
    assert!(!t.linked("b") && !said.contains("junk"), "{said}");
}

#[test]
fn repair_with_a_list() {
    let t = Push::new();
    t.hack("a", "run");
    t.hack("b", "run");
    t.hack("c", "");
    t.enabled("a\n");
    let said = t.good(t.all(repair));
    assert_eq!(
        said,
        "stopping push-hack-a\nstarting push-hack-a\n>> a: on\n>> b: off\n"
    );
    assert!(t.linked("a") && !t.linked("b") && t.p.script("b").exists());
    assert!(!t.p.script("c").exists() && !t.p.script("push-manager").exists());
    assert!(t.p.logs().is_dir() && lives(pid(&t.p, "a")));
    t.list_is("a\n");
}

#[test]
fn repair_without_a_list_turns_all_on() {
    let t = Push::new();
    t.hack("a", "run");
    t.hack("b", "run");
    t.hack("c", "");
    t.json("d", "broken");
    let said = t.good(t.all(repair));
    assert!(
        said.starts_with(">> no list of add-ons that were on — turning on all: a b\n"),
        "{said}"
    );
    assert!(t.linked("a") && t.linked("b") && !t.linked("push-manager"));
    t.list_is("a\nb\n");
}

#[test]
fn repair_names_a_bad_hack_json_and_goes_on() {
    let t = Push::new();
    t.json("a", "broken\n");
    t.hack("b", "run");
    t.enabled("a\nb\n");
    has(
        &t.good(t.all(repair)),
        &[">> a: skipped, cannot read hack.json", ">> b: on"],
    );
}

#[test]
fn repair_script_link_or_start_fails() {
    let two = || {
        let t = Push::new();
        t.hack("a", "run");
        t.hack("b", "run");
        t.enabled("a\nb\n");
        t
    };
    let t = two();
    symlink("/nowhere/a", t.p.script("a")).unwrap();
    has(
        &t.bad(t.all(repair)),
        &[">> a: could not make its service", ">> b: on"],
    );
    let t = two();
    t.rc_folders(false); // so b fails too
    has(
        &t.bad(t.all(repair)),
        &[
            ">> a: could not be turned on",
            ">> b: could not be turned on",
        ],
    );
    let t = two();
    fs::create_dir(t.p.pid_file("a")).unwrap();
    let said = t.bad(t.all(repair));
    has(&said, &[">> a: did not start", ">> b: on"]);
    assert!(t.linked("a") && !said.contains("a: on"), "{said}");
}

#[test]
fn suspend_turns_all_off_and_keeps_the_list() {
    let t = Push::new();
    t.abc();
    let said = t.good(t.all(suspend));
    assert_eq!(
        said,
        "stop push-hack-a\n>> a: off\nstop push-hack-b\n>> b: off\n"
    );
    assert!(!t.linked("a") && !t.linked("b") && t.linked("push-manager"));
    assert!(t.p.script("a").exists());
    t.list_is("a\nb\n");
    assert_eq!(t.good(t.all(suspend)), "");
    t.good(t.all(remember));
    t.list_is("a\nb\n");
    let said = t.good(t.all(resume));
    assert_eq!(
        said,
        "restart push-hack-a\n>> a: on\nrestart push-hack-b\n>> b: on\n"
    );
    assert!(t.linked("a") && t.linked("b") && !t.linked("c"));
    t.list_is("a\nb\n");
    t.good(t.all(resume));
}

#[test]
fn a_listed_hack_that_never_had_a_service_gets_one() {
    let t = Push::new();
    t.hack("dev", "run");
    t.enabled("dev\n");
    has(&t.good(t.all(resume)), &[">> dev: on"]);
    assert!(t.linked("dev"));
}

#[test]
fn one_hack_that_fails_does_not_stop_the_others() {
    let t = Push::new(); // stop
    t.abc();
    t.script_that("a", "echo \"$1 push-hack-a\"; exit 1");
    for _ in 0..2 {
        has(&t.bad(t.all(suspend)), &[">> a: could not be turned off"]);
        assert!(t.linked("a") && !t.linked("b"));
    }
    let t = Push::new(); // unlink
    t.abc();
    fs::remove_file(t.link_at("a")).unwrap();
    fs::create_dir(t.link_at("a")).unwrap();
    has(
        &t.bad(t.all(suspend)),
        &[">> a: could not be turned off", ">> b: off"],
    );
    let t = Push::new(); // link
    t.abc();
    t.good(t.all(suspend));
    t.rc_folders(false);
    has(
        &t.bad(t.all(resume)),
        &[
            ">> a: could not be turned on",
            ">> b: could not be turned on",
        ],
    );
}

#[test]
fn resume_names_a_hack_that_did_not_start_and_goes_on() {
    let t = Push::new();
    t.abc();
    t.good(t.all(suspend));
    t.script_that("a", "echo \"$1 push-hack-a\"; exit 1");
    let said = t.bad(t.all(resume));
    has(&said, &[">> a: did not start", ">> b: on"]);
    assert!(!said.contains("a: on"), "{said}");
}

#[test]
fn on_but_not_listed_is_listed_before_it_is_stopped() {
    let t = Push::new();
    t.on(&["a", "b"]);
    t.hack("c", "run");
    t.script("c");
    let list = t.p.list();
    t.script_that(
        "a",
        &format!("grep -qx a '{}' || echo NOT-LISTED", list.display()),
    );
    t.enabled("b\nc\n");
    let said = t.good(t.all(suspend));
    assert!(!said.contains("NOT-LISTED"), "{said}");
    t.list_is("a\nb\nc\n");
    t.good(t.all(resume));
    assert!(t.linked("a") && t.linked("b") && t.linked("c"));
}

#[test]
fn resume_names_listed_ids_with_no_script_and_no_hack_json() {
    let t = Push::new();
    t.hack("b", "run");
    fs::create_dir(t.p.hack("junk")).unwrap();
    t.enabled("b\ngone\njunk\n../x\npush-manager\n\n");
    let said = t.good(t.all(resume));
    has(
        &said,
        &[
            ">> b: on",
            ">> gone: skipped, no service and no hack.json",
            ">> junk: skipped, no service and no hack.json",
        ],
    );
    assert!(!said.contains("..") && !said.contains("push-manager"));
}

#[test]
fn what_is_on_cannot_be_written_down_stop_nothing() {
    let t = Push::new();
    t.on(&["a"]);
    t.json("b", "broken\n");
    assert_eq!(
        t.bad(t.all(suspend)),
        "error: cannot write down which add-ons are on (bad hack.json?): nothing stopped\n"
    );
    assert!(t.linked("a"));
}

#[test]
fn nothing_there_at_all() {
    let t = Push::new();
    fs::remove_dir_all(&t.p.push_hack).unwrap();
    assert_eq!(installed(&t.p), []);
    assert_eq!(t.good(t.all(repair)), ">> no add-ons installed\n");
    assert_eq!(t.good(t.all(suspend)), "");
    assert_eq!(
        t.good(t.all(resume)),
        ">> no list of add-ons that were on — nothing to turn on\n"
    );
    t.good(t.all(remember));
    for (f, want) in [
        (
            enable as Act,
            "has no service to enable — was it installed?",
        ),
        (disable, "is not installed"),
    ] {
        assert_eq!(t.bad(t.act(f, "a")), format!("error: add-on 'a' {want}\n"));
    }
    assert_eq!(t.good(t.act(remove, "a")), ">> removed a\n");
    assert!(!t.p.push_hack.exists());
}

// --- new ---

// W13
#[test]
fn installed_only_folders_with_a_valid_name() {
    let t = Push::new();
    t.on(&["on"]);
    t.hack("off", "run");
    t.script("off");
    t.json("no-service", "broken");
    fs::write(t.p.hack("file"), "").unwrap();
    for odd in ["two words", "Capital", ".hidden", "-x"] {
        fs::create_dir(t.p.hack(odd)).unwrap();
    }
    let want = [
        ("no-service", true),
        ("off", false),
        ("on", true),
        ("push-manager", true),
    ];
    assert_eq!(installed(&t.p), want.map(|(id, on)| (id.to_string(), on)));
}

#[test]
fn any_hack_json_stops_nobody() {
    let t = Push::new();
    let odd = [
        "",
        "[]",
        "5",
        "null",
        "{",
        "{}",
        r#"{"binary":null}"#,
        r#"{"binary":7,"port":"x"}"#,
        r#"{"binary":["run"],"install_path":5,"live_devices":{}}"#,
    ];
    for (i, text) in odd.iter().enumerate() {
        t.json(&format!("odd{i}"), text);
    }
    t.json("big", "");
    let big = fs::File::create(t.p.hack("big").join("hack.json")).unwrap();
    big.set_len(100 << 20).unwrap();
    fs::create_dir_all(t.p.hack("folder").join("hack.json")).unwrap();
    t.hack("z", "run");
    t.good(t.all(remember));
    assert_eq!(installed(&t.p).len(), odd.len() + 4);
    has(
        &t.bad(t.all(repair)),
        &[
            ">> odd0: skipped, cannot read hack.json",
            ">> big: skipped, cannot read hack.json",
            ">> odd6: could not make its service", // W15
            ">> z: on",
        ],
    );
    t.list_is("odd6\nodd7\nodd8\nz\n");
    for (id, _) in installed(&t.p) {
        if id != "push-manager" {
            t.good(t.act(remove, &id));
        }
    }
    assert_eq!(installed(&t.p).len(), 1);
}

// W15
#[test]
fn a_binary_that_must_not_get_into_a_script() {
    let t = Push::new();
    let ran = t.t.0.join("ran");
    t.json(
        "a",
        &format!(r#"{{"binary":"$(touch {})run"}}"#, ran.display()),
    );
    t.json("b", r#"{"binary":"../c/run"}"#);
    t.enabled("a\nb\n");
    for f in [repair, resume] {
        let said = t.bad(t.all(f));
        assert_eq!(
            said,
            ">> a: could not make its service\n>> b: could not make its service\n"
        );
    }
    assert!(!ran.exists() && !t.p.script("a").exists() && !t.linked("a"));
}

#[test]
fn a_hack_with_a_bad_binary_can_be_turned_off() {
    let why = ">> a: its hack.json names a binary that is not allowed\n";
    let bad = r#"{"binary":"$HOME/run"}"#;
    let t = Push::new();
    t.on(&["b"]);
    t.json("a", bad);
    t.link("a"); // of a script that is gone
    t.enabled("a\nb\n");
    assert!(installed(&t.p)[0].1);
    let said = t.good(t.act(disable, "a"));
    assert_eq!(said, format!("{why}>> disabled a\n"));
    t.list_is("b\n");
    assert!(!t.linked("a") && !installed(&t.p)[0].1);
    has(&t.good(t.all(resume)), &[">> b: on"]);
    has(&t.good(t.all(repair)), &[">> a: off", ">> b: on"]);
    t.list_is("b\n");
    let said = t.good(t.act(disable, "a")); // is off: no harm
    assert_eq!(said, format!("{why}>> disabled a\n"));

    // with a script from before
    t.hack("c", "run");
    t.enabled("b\nc\n");
    t.good(t.all(repair));
    let hack = pid(&t.p, "c");
    t.json("c", bad);
    let said = t.good(t.act(disable, "c"));
    has(&said, &["stopping push-hack-c", ">> disabled c"]);
    assert!(!lives(hack) && !t.linked("c"));
    t.good(t.all(repair));

    // runs, and nothing can stop it
    fs::write(t.p.pid_file("a"), std::process::id().to_string()).unwrap();
    let said = t.bad(t.act(disable, "a"));
    fs::remove_file(t.p.pid_file("a")).unwrap();
    assert!(said.contains("error: a: still running."), "{said}");
}

#[test]
fn a_hack_with_a_broken_or_missing_hack_json_can_be_turned_off() {
    type Break = fn(&Push);
    let json = |t: &Push| t.p.hack("a").join("hack.json");
    let broken: [(Break, &str); 6] = [
        (|t| t.json("a", "{\"id\":"), "its hack.json is broken"),
        (|t| t.json("a", "[]"), "its hack.json is broken"),
        (
            |t| {
                t.json("a", "");
                let big = fs::File::create(t.p.hack("a").join("hack.json")).unwrap();
                big.set_len(100 << 20).unwrap();
            },
            "its hack.json cannot be read (too big)",
        ),
        (
            |t| fs::create_dir_all(t.p.hack("a").join("hack.json")).unwrap(),
            "its hack.json cannot be read (no plain file)",
        ),
        (
            |t| fs::create_dir_all(t.p.hack("a")).unwrap(),
            "it has no hack.json",
        ),
        (|_| (), "its folder is gone"),
    ];
    for (make, why) in broken {
        let off = format!(">> a: {why}\n>> disabled a\n");
        let t = Push::new(); // no script
        t.on(&["b"]);
        make(&t);
        t.enabled("a\nb\n");
        assert_eq!(t.good(t.act(disable, "a")), off);
        t.list_is("b\n");
        let there = t.p.hack("a").is_dir();
        assert_eq!(installed(&t.p).contains(&("a".into(), false)), there);
        for f in [resume, repair] {
            has(&t.good(t.all(f)), &[">> b: on"]);
        }
        t.list_is("b\n");

        let t = Push::new(); // linked only, script is gone
        make(&t);
        t.link("a");
        t.enabled("");
        assert_eq!(t.good(t.act(disable, "a")), off);
        assert!(!t.linked("a"));

        let t = Push::new(); // runs
        t.hack("a", "run");
        t.enabled("a\n");
        t.good(t.all(repair));
        let hack = pid(&t.p, "a");
        fs::remove_dir_all(t.p.hack("a")).unwrap();
        make(&t);
        let said = t.good(t.act(disable, "a"));
        assert_eq!(said, format!("stopping push-hack-a\n{off}"));
        assert!(!lives(hack) && !t.linked("a"));
        t.list_is("");
        t.good(t.all(resume));
        t.good(t.all(repair));
    }

    // cannot be stopped
    let t = Push::new();
    t.on(&["a"]);
    fs::remove_file(json(&t)).unwrap();
    t.script_that("a", "exit 1");
    fs::write(t.p.pid_file("a"), std::process::id().to_string()).unwrap();
    let said = t.bad(t.act(disable, "a"));
    fs::remove_file(t.p.pid_file("a")).unwrap();
    assert!(said.contains("error: a: still running."), "{said}");
}

#[test]
fn what_is_nowhere_is_not_installed() {
    let t = Push::new();
    t.on(&["b"]);
    t.enabled("b\n");
    t.script("a"); // alone it says nothing
    let want = "error: add-on 'a' is not installed\n";
    assert_eq!(t.bad(t.act(disable, "a")), want);
    t.list_is("b\n");
    // fine, but without a service: as before
    t.hack("c", "");
    let want = "error: add-on 'c' has no service to disable\n";
    assert_eq!(t.bad(t.act(disable, "c")), want);
    // core is never listed, and never off for that
    t.json("push-manager", "broken");
    assert!(installed(&t.p).contains(&("push-manager".into(), true)));
}

// The limit is 3 s in tests
#[test]
fn an_update_rc_d_that_hangs_half_way_makes_no_second_link() {
    let mut t = Push::new();
    t.hack("a", "run");
    t.script("a");
    let program_of = |t: &Push, does: &str| {
        let path = t.t.0.join("update-rc.d");
        program(&path, &format!("#!/bin/sh\n{does}\n"));
        path
    };
    let (rc, script) = (t.p.rc.display(), t.p.script("a"));
    let does = format!(
        "for n in 2 3; do ln -sf '{}' '{rc}'/rc$n.d/S20push-hack-a; done; exec sleep 60",
        script.display()
    );
    t.p.update_rc = Some(program_of(&t, &does));
    for _ in 0..2 {
        t.good(t.act(enable, "a"));
        for (n, want) in [(2, "S20"), (3, "S20"), (4, "S99"), (5, "S99")] {
            let dir = fs::read_dir(t.p.rc.join(format!("rc{n}.d"))).unwrap();
            let names: Vec<_> = dir.map(|e| e.unwrap().file_name()).collect();
            assert_eq!(names, [format!("{want}push-hack-a").as_str()], "rc{n}.d");
        }
    }
    t.good(t.act(disable, "a"));
    assert!(!t.linked("a"));
}

#[test]
fn a_bad_hack_that_cannot_be_written_down_as_off() {
    let t = Push::new();
    t.json("a", r#"{"binary":5}"#);
    let new = t.p.push_hack.join("enabled-hacks.new");
    fs::create_dir(&new).unwrap();
    let said = t.bad(t.act(disable, "a"));
    let errors: Vec<_> = said.lines().filter(|l| l.starts_with("error: ")).collect();
    assert!(
        errors.len() == 1 && errors[0].contains("enabled-hacks"),
        "{said}"
    );
    assert!(!said.contains("disabled a"), "{said}");
    // stopped all the same, and named once also if record sees it too
    t.link("a");
    t.script("a");
    let said = t.bad(t.act(disable, "a"));
    has(&said, &["stop push-hack-a"]);
    assert_eq!(said.matches("error: ").count(), 1, "{said}");
    assert!(!t.linked("a"));
    fs::remove_dir(new).unwrap();
    t.good(t.act(disable, "a"));
    t.list_is("");
}

// after an update, before the repair. repair would turn all on
#[test]
fn a_hack_with_a_bad_binary_stays_off_without_a_list_too() {
    let t = Push::new();
    t.json("a", r#"{"binary":5}"#);
    t.hack("b", "run");
    t.good(t.act(disable, "a"));
    t.list_is("b\n");
    has(&t.good(t.all(repair)), &[">> a: off", ">> b: on"]);
}

// W10. The limit is 3 s in tests
#[test]
fn an_init_script_that_hangs_does_not_hold_the_others() {
    let t = Push::new();
    t.abc();
    t.script_that("a", "echo \"$1 push-hack-a\"; exec sleep 60");
    let start = Instant::now();
    let said = t.bad(t.all(suspend));
    assert_eq!(
        said,
        "stop push-hack-a\npush-hack-a stop: ended after 3 s\n>> a: could not be turned off\nstop push-hack-b\n>> b: off\n"
    );
    let said = t.good(t.act(enable, "a"));
    has(&said, &[">> a: did not start", ">> enabled a"]);
    // nobody lives: turned off all the same
    has(&t.good(t.act(disable, "a")), &[">> disabled a"]);
    assert!(!t.linked("a"));
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn core_hacks_have_no_limit() {
    let t = Push::new();
    t.script_that("push-display", "sleep 4; echo done");
    let said = t.good(t.act(enable, "push-display"));
    assert_eq!(said, "done\n>> enabled push-display\n");
}

// W11
#[test]
fn a_hack_that_cannot_be_stopped() {
    let t = Push::new();
    t.hack("a", "run");
    t.enabled("a\n");
    t.good(t.all(repair));
    let hack = pid(&t.p, "a");
    t.script_that("a", "echo 'stopping push-hack-a'; exit 1");
    assert_eq!(
        t.bad(t.act(disable, "a")),
        "stopping push-hack-a\nerror: a: still running. It stays off after the next start of your Push.\n"
    );
    assert!(!t.linked("a"));
    t.list_is("");
    has(&t.good(t.act(enable, "a")), &[">> a: did not start"]);
    t.list_is("a\n");
    assert_eq!(
        t.bad(t.act(remove, "a")),
        "stopping push-hack-a\nerror: a: still running, so it was not removed. Restart your Push, then remove it.\n"
    );
    assert!(!t.linked("a") && t.p.script("a").exists());
    assert!(t.p.hack("a").join("run").exists() && lives(hack));
    t.list_is("");
    kill(hack);
    while lives(hack) {
        sleep(Duration::from_millis(10));
    }
    t.good(t.act(remove, "a")); // stop fails, but nobody is there
    assert!(!t.p.hack("a").exists() && !t.p.script("a").exists());
}

// W12
#[test]
fn a_hack_that_ends_right_after_its_start() {
    let t = Push::new();
    for id in ["a", "b", "c"] {
        t.hack(id, "run");
    }
    program(&t.p.hack("a").join("run"), ENDS);
    t.enabled("a\nb\n");
    let ended = ">> a: ended right after its start, see its log";
    for f in [repair, resume] {
        let start = Instant::now();
        let said = t.good(t.all(f)); // no failure
        assert!(start.elapsed() >= Duration::from_secs(1));
        let own = said.lines().filter(|l| l.starts_with(">> "));
        let want: &[&str] = if said.contains("c: off") {
            &[ended, ">> b: on", ">> c: off"]
        } else {
            &[ended, ">> b: on"]
        };
        assert_eq!(own.collect::<Vec<_>>(), want);
    }
    assert_eq!(
        t.good(t.act(enable, "a")),
        format!("stopping push-hack-a\nstarting push-hack-a\n>> enabled a\n{ended}\n")
    );
    t.list_is("a\nb\n");
}

#[test]
fn lines_come_when_they_happen() {
    let t = Push::new();
    t.on(&["a", "b", "c"]);
    t.script_that("b", "sleep 1.5; echo b");
    t.enabled("a\nb\nc\n");
    let start = Instant::now();
    let mut at = Vec::new();
    resume(&t.p, &mut |line| {
        at.push((line.to_string(), start.elapsed()))
    })
    .unwrap();
    let order: Vec<_> = at.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        order,
        [
            "restart push-hack-a",
            ">> a: on",
            "b",
            ">> b: on",
            "restart push-hack-c",
            ">> c: on"
        ]
    );
    assert!(at[1].1 + Duration::from_millis(500) < at[5].1, "{at:?}"); // a is known before the end
}

// W5
#[test]
fn install_path_only_one_folder_in_remote_scripts() {
    let t = Push::new();
    let scripts = &t.p.remote_scripts;
    let victim = t.t.0.join("victim");
    for dir in [
        victim.clone(),
        scripts.join("PushHack"),
        scripts.join("x/y"),
        scripts.join("Mine"),
    ] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("mine"), "").unwrap();
    }
    symlink(&victim, scripts.join("link")).unwrap();
    let text = |path: PathBuf| path.to_str().unwrap().to_string();
    for path in [
        text(victim.clone()),
        text(scripts.clone()),
        text(scripts.join("PushHack")),
        text(scripts.join("PushHack/")),
        text(scripts.join("x/y")),
        text(scripts.join("../../victim")),
        text(scripts.join("Mine/..")),
        text(scripts.join("link/x")),
        "victim".into(),
        "/".into(),
        "a\n>> b: on".into(),
    ] {
        t.json(
            "a",
            &serde_json::json!({ "install_path": path }).to_string(),
        );
        let said = t.good(t.act(remove, "a"));
        let lines: Vec<_> = said.lines().collect();
        assert_eq!(lines.len(), 2, "{path}: {said}");
        assert!(
            lines[0].starts_with(">> left ") && lines[1] == ">> removed a",
            "{said}"
        );
        for kept in ["PushHack/mine", "x/y/mine", "Mine/mine", "link/mine"] {
            assert!(scripts.join(kept).exists(), "{path} took {kept}");
        }
        assert!(!t.p.hack("a").exists());
    }
    for path in [
        text(scripts.join("Mine")),
        text(scripts.join("link/")),
        text(scripts.join("gone")),
    ] {
        t.json(
            "a",
            &serde_json::json!({ "install_path": path }).to_string(),
        );
        assert_eq!(t.good(t.act(remove, "a")), ">> removed a\n");
    }
    assert!(!scripts.join("Mine").exists() && fs::symlink_metadata(scripts.join("link")).is_err());
    assert!(victim.join("mine").exists());
}

#[test]
fn remove_takes_the_link_not_what_it_leads_to() {
    let t = Push::new();
    let dev = t.t.0.join("dev");
    fs::create_dir(&dev).unwrap();
    fs::write(dev.join("hack.json"), "{}").unwrap();
    symlink(&dev, t.p.hack("a")).unwrap();
    assert_eq!(installed(&t.p)[0], ("a".into(), true));
    t.good(t.act(remove, "a"));
    assert!(dev.join("hack.json").exists() && fs::symlink_metadata(t.p.hack("a")).is_err());
}

#[test]
fn a_list_that_cannot_be_written_is_a_failure() {
    let t = Push::new();
    t.on(&["a", "b"]);
    t.enabled("a\nb\n");
    fs::create_dir(t.p.push_hack.join("enabled-hacks.new")).unwrap();
    let said = t.bad(t.act(disable, "a"));
    assert!(
        said.contains("error: ") && said.contains("enabled-hacks"),
        "{said}"
    );
    has(&said, &["stop push-hack-a"]); // stopped all the same
    t.list_is("a\nb\n");
}

#[test]
fn a_list_that_was_cut_short_is_no_problem() {
    let t = Push::new();
    t.on(&["a", "b"]);
    fs::write(t.p.push_hack.join("enabled-hacks.new"), "half").unwrap();
    fs::set_permissions(
        t.p.push_hack.join("enabled-hacks.new"),
        Permissions::from_mode(0o400),
    )
    .unwrap();
    t.enabled("b\n\n\u{fc}\nb\na");
    t.good(t.act(disable, "b"));
    t.list_is("a\n\u{fc}\n");
    assert!(!t.p.push_hack.join("enabled-hacks.new").exists());
}

#[test]
fn a_pipe_or_device_in_place_of_the_list() {
    let make = |what: &str| {
        let t = Push::new();
        match what {
            "pipe" => pipe(&t.p.list()),
            device => symlink(device, t.p.list()).unwrap(),
        }
        t
    };
    for what in ["pipe", "/dev/null", "/dev/zero"] {
        let t = make(what);
        let t = soon(move || {
            t.good(t.all(repair));
            t
        });
        assert!(fs::symlink_metadata(t.p.list()).unwrap().is_file());
        t.list_is("");
        let t = make(what);
        t.on(&["a"]);
        let (mut daemon, _page) = daemon(&t);
        daemon.kill().unwrap();
        daemon.wait().unwrap();
        assert!(fs::symlink_metadata(t.p.list()).unwrap().is_file());
        t.list_is("a\n");
    }
}

#[test]
fn a_very_big_list_is_not_read() {
    let t = Push::new();
    t.on(&["a"]);
    let big = fs::File::create(t.p.list()).unwrap();
    big.set_len(LIST).unwrap();
    assert!(list(&t.p, &mut |_| ()).is_ok());
    big.set_len(LIST + 1).unwrap();
    let want = format!("error: {}: too big\n", t.p.list().display());
    for f in [repair, resume] {
        assert_eq!(t.bad(t.all(f)), want);
    }
    assert!(t.bad(t.act(disable, "a")).contains(&want));
    assert!(!t.linked("a"));
}

#[test]
fn what_remove_deletes_is_gone_from_the_disk_too() {
    let t = Push::new();
    t.on(&["a"]);
    let payload = t.p.remote_scripts.join("Mine");
    fs::create_dir_all(&payload).unwrap();
    let json = serde_json::json!({"binary": "run", "install_path": payload});
    t.json("a", &json.to_string());
    synced(&t.t.0);
    t.good(t.act(remove, "a"));
    let done = synced(&t.t.0);
    for dir in [
        &t.p.remote_scripts,
        &t.p.initd,
        &t.p.hacks(),
        &t.p.push_hack,
    ] {
        assert!(done.contains(dir), "{dir:?} is not in {done:?}");
    }
    assert!(done.contains(&t.p.rc.join("rc2.d")));
}

// --- TERM during an action, then -repair ---

/// The program itself, in a process of its own: a cut action must really end.
#[test]
#[ignore = "only for the test below"]
fn the_program() {
    if let Ok(addr) = std::env::var("TEST_ADDR") {
        std::process::exit(crate::run(&["-addr".into(), addr.into()]));
    }
}

/// With a connection to it.
fn daemon(t: &Push) -> (Child, TcpStream) {
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap();
    drop(free);
    let mut daemon = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "store::tests::the_program", "--ignored"])
        .env("TEST_ADDR", addr.to_string())
        .env("PUSH_HACK_DIR", &t.p.push_hack)
        .env("PUSH_HACK_INITD_DIR", &t.p.initd)
        .env("PUSH_HACK_RC_DIR", &t.p.rc)
        .env("PIDF", t.p.pid_file("a"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        match TcpStream::connect(addr) {
            Ok(page) => return (daemon, page),
            Err(e) if start.elapsed() > Duration::from_secs(20) => {
                daemon.kill().unwrap();
                daemon.wait().unwrap();
                panic!("does not listen: {e}");
            }
            Err(_) => sleep(Duration::from_millis(20)),
        }
    }
}

/// The daemon does this and gets TERM as soon as the link is as wanted. It waits 1 s in tests, the
/// hack needs 2 s.
fn cut(t: &Push, verb: &str, on: bool) {
    let (mut daemon, mut page) = daemon(t);
    write!(page, "POST /api/{verb}?id=a HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    let start = Instant::now();
    while t.linked("a") != on {
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long");
        sleep(Duration::from_millis(5));
    }
    rustix::process::kill_process(Pid::from_child(&daemon), Signal::TERM).unwrap();
    let start = Instant::now();
    assert_eq!(daemon.wait().unwrap().code(), Some(0));
    let took = start.elapsed();
    assert!(
        took > Duration::from_millis(900) && took < Duration::from_millis(1900),
        "{took:?}"
    );
}

#[test]
fn an_enable_that_is_cut_can_be_mended() {
    cut_and_mend("enable", true);
}

#[test]
fn a_disable_that_is_cut_can_be_mended() {
    cut_and_mend("disable", false);
}

#[test]
fn a_remove_that_is_cut_can_be_mended() {
    cut_and_mend("remove", false);
}

fn cut_and_mend(verb: &str, on: bool) {
    let t = Push::new();
    t.hack("a", "run");
    program(&t.p.hack("a").join("run"), SLOW);
    t.hack("b", "run");
    t.enabled("a\nb\n");
    t.good(t.all(repair));
    let old = pid(&t.p, "a");
    sleep(Duration::from_millis(300)); // trap is set
    if on {
        service::unlink(&t.p, "a").unwrap();
        t.enabled("b\n");
    }
    cut(&t, verb, on);
    // list and link say what was wanted, and the script goes on alone
    assert_eq!(t.linked("a"), on);
    t.list_is(if on { "a\nb\n" } else { "b\n" });
    assert!(lives(old), "was not cut");
    sleep(Duration::from_millis(2500));
    assert!(!lives(old));
    assert!(t.p.hack("a").join("hack.json").exists());
    let said = t.good(t.all(repair));
    has(
        &said,
        &[if on { ">> a: on" } else { ">> a: off" }, ">> b: on"],
    );
    assert_eq!(service::alive(&t.p, "a").is_some(), on);
    t.good(t.act(remove, "a"));
    t.list_is("b\n");
}
