use super::*;
use crate::live::stack::boot_environment;
use crate::tests::go::Folder;

const INDEX: &str = "/opt/push3/Ableton Index";

struct Made(Folder, Proc);

impl Made {
    fn new() -> Made {
        let t = Folder::new();
        let proc = Proc(t.0.clone());
        Made(t, proc)
    }

    fn put(&self, name: &str, text: &str) {
        let path = self.0.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn add(&self, number: u32, parent: u32, start: u64, state: &str, args: &[&str]) {
        let line: String = args.iter().map(|a| format!("{a}\0")).collect();
        self.put(&format!("{number}/cmdline"), &line);
        let stat = stat(number, state, parent, 1, start);
        self.put(&format!("{number}/stat"), &stat);
    }
}

/// As in /proc. The name can have brackets in it.
fn stat(number: u32, state: &str, parent: u32, threads: u32, start: u64) -> String {
    format!(
        "{number} (a) b (c)) {state} {parent} 1 1 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 {threads} 0 {start} 0 0\n"
    )
}

fn process(number: u32, start: u64, part: Part) -> Process {
    Process {
        number,
        start,
        part,
    }
}

fn child(name: &str) -> Part {
    Part::Child(name.into())
}

/// Command lines of a real Push 3 (AbletonOS 3.23, 2026-12-24), and others that only have the text.
#[test]
fn running_is_exact() {
    use Part::{Launcher, Live, Push3};
    let launcher = "/opt/push3/push3-launcher.pyc";
    let cases: &[(&[&str], Option<Part>)] = &[
        (&["/opt/push3/XPython3Exe", launcher], Some(Launcher)),
        (&["/opt/push3/Push3", "--use-native-sentry"], Some(Push3)),
        (&["/opt/push3/Live", "--crashpad-fd", "5"], Some(Live)),
        (&["XPython3Exe", "push3-launcher.py"], Some(Launcher)),
        (&["python3", launcher], Some(Launcher)),
        (&[INDEX, "--x"], None),
        (&["/opt/push3/PushWebServiceCli"], None),
        (
            &["/opt/push3/XCrashpadHandler", "--database=/opt/push3/Live"],
            None,
        ),
        (&["/opt/push3/UpdateDBusService"], None),
        (&["tail", "-f", "/opt/push3/Live/log"], None),
        (&["vi", "/opt/push3/Push3"], None),
        (&["vi", launcher], None),
        (&["grep", "push3-launcher"], None),
        (&["sh", "-c", "ls /opt/push3/Live"], None),
        (&["/bin/bash", "/etc/init.d/push3", "start"], None),
        (
            &[
                "start-stop-daemon",
                "-S",
                "--",
                "XPython3Exe",
                "push3-launcher.pyc",
            ],
            None,
        ),
        (&["python3", "plugin_info.py", launcher], None),
        (&["/opt/push3/Live2"], None),
        (&["/opt/push3/XPython3Exe"], None),
        (&[], None),
    ];
    for (args, want) in cases {
        let made = Made::new();
        made.add(1, 0, 1, "S", &["init"]);
        made.add(77, 1, 4711, "S", args);
        fs::create_dir(made.0.0.join("sys")).unwrap();
        let want: Vec<_> = want.iter().map(|p| process(77, 4711, p.clone())).collect();
        assert_eq!(made.1.stack(), Ok(want), "{args:?}");
    }
    assert!(Made::new().1.stack().is_err());
    assert!(Proc("/no/such/folder".into()).stack().is_err());
}

/// Gone: the number is free, somebody else has it, or dead and nobody has waited for it. A dead one
/// whose threads still work is not gone.
#[test]
fn lives() {
    let made = Made::new();
    let old = process(77, 4711, Part::Live);
    for (text, want) in [
        (stat(77, "S", 1, 30, 4711), true),
        (stat(77, "D", 1, 1, 4711), true),
        (stat(77, "Z", 1, 3, 4711), true),
        (stat(77, "Z", 1, 1, 4711), false),
        (stat(77, "Z", 1, 0, 4711), false),
        (stat(77, "X", 1, 1, 4711), false),
        (stat(77, "S", 1, 30, 9999), false),
        (String::new(), false),
    ] {
        made.put("77/stat", &text);
        assert_eq!(made.1.lives(&old), want, "{text:?}");
    }
    assert!(!made.1.lives(&process(78, 1, Part::Live)));
    // it has a command line: it must be the noted one
    let index = process(77, 4711, child(INDEX));
    for (args, want) in [
        (&["/opt/push3/Live"][..], [true, false]),
        (&[INDEX, "-x"], [false, true]),
        (&["important", "program"], [false, false]),
        (&["sh", "/opt/push3/Live"], [false, false]),
        (&[], [true, true]),
    ] {
        made.add(77, 1, 4711, "S", args);
        let got = [made.1.lives(&old), made.1.lives(&index)];
        assert_eq!(got, want, "{args:?}");
    }
}

/// All of ours below the launcher, also grandchildren. Not what only has the same name, not what is
/// below somebody who has the number now.
#[test]
fn below() {
    let made = Made::new();
    made.add(1, 0, 1, "S", &["init"]);
    let launcher = ["/opt/push3/XPython3Exe", "/opt/push3/push3-launcher.pyc"];
    made.add(10, 1, 100, "S", &launcher);
    made.add(11, 10, 101, "S", &["/opt/push3/Push3"]);
    made.add(12, 10, 102, "S", &["/opt/push3/Live"]);
    made.add(13, 12, 103, "S", &[INDEX, "x"]);
    made.add(14, 13, 104, "S", &["/opt/push3/XCrashpadHandler", "y"]);
    made.add(15, 12, 105, "Z", &[]); // dead
    made.add(16, 12, 106, "S", &[]); // no command line, but it has a child
    made.add(17, 16, 107, "S", &["/opt/push3/deep"]);
    made.add(18, 12, 108, "S", &["/opt/push3/two\nlines"]);
    made.add(20, 1, 109, "S", &[INDEX]); // a stranger
    made.add(21, 12, 110, "S", &["/usr/bin/wineserver"]); // not Ableton's
    made.add(22, 12, 111, "S", &["wineserver", "/opt/push3/Live"]);
    made.add(23, 21, 112, "S", &["/opt/push3/below-wine"]);
    let launcher = process(10, 100, Part::Launcher);
    let live = process(12, 102, Part::Live);
    let mut got = made.1.below(&[launcher.clone(), live.clone()]);
    got.sort_by_key(|p| p.number);
    let want = [
        process(11, 101, Part::Push3),
        live,
        process(13, 103, child(INDEX)),
        process(14, 104, child("/opt/push3/XCrashpadHandler")),
        process(17, 107, child("/opt/push3/deep")),
        process(23, 112, child("/opt/push3/below-wine")),
    ];
    assert_eq!(got, want);
    let others = [process(10, 99, Part::Launcher), process(99, 1, Part::Live)];
    assert_eq!(made.1.below(&others), []);

    assert_eq!(
        (made.1.age(&launcher), made.1.boot()),
        (Duration::ZERO, None)
    );
    made.put("uptime", "4.52 9.00\n");
    assert_eq!(made.1.age(&launcher), Duration::from_millis(3520));
    made.put("sys/kernel/random/boot_id", "0f1e-2\n");
    assert_eq!(made.1.boot(), Some("0f1e-2".into()));
}

/// Only a shell that runs exactly "push3 stop", so nobody else is ended.
#[test]
fn stops() {
    const SCRIPT: &str = "/etc/init.d/push3";
    let made = Made::new();
    let cases: &[(bool, &[&str])] = &[
        (true, &["/bin/sh", SCRIPT, "stop"]),
        (true, &["/bin/bash", "-e", SCRIPT, "stop"]),
        (true, &["sh", SCRIPT, "stop"]),
        (false, &["/bin/sh", SCRIPT, "start"]),
        (false, &["/bin/sh", SCRIPT, "restart"]),
        (false, &["/bin/sh", SCRIPT]),
        (false, &["/bin/sh", SCRIPT, "stop", "x"]),
        (false, &["/bin/sh", "/etc/init.d/push3.old", "stop"]),
        (
            false,
            &["/bin/sh", "/etc/init.d/push-hack-push-manager", "stop"],
        ),
        (false, &["/bin/sh", "/etc/rc0.d/K20push3", "stop"]), // shutdown
        (false, &["/bin/sh", "-c", crate::run::GATE, SCRIPT, "stop"]), // ends by itself
        (false, &["/bin/sh", "-c", SCRIPT, "stop"]),
        (false, &["/bin/sh", "-c", "/etc/init.d/push3 stop"]), // only its caller
        (false, &["vi", SCRIPT, "stop"]),
        (false, &["/opt/push3/Live", SCRIPT, "stop"]),
        (false, &[SCRIPT, "stop"]),
        (false, &["/bin/sh"]),
        (false, &[]),
    ];
    let mut want = Vec::new();
    for (number, (stop, args)) in (100..).zip(cases) {
        made.add(number, 1, 1, "S", args);
        want.extend(stop.then_some(number));
    }
    let mut got = made.1.scripts(SCRIPT, "stop");
    got.sort();
    assert_eq!(got, want);
    assert_eq!(made.1.scripts(SCRIPT, "start"), [103]);
}

#[test]
fn going_down() {
    let made = Made::new();
    assert!(!made.1.goes_down());
    for (line, want) in [
        ("init [0]\0\0\0", true),
        ("init [6]\0", true),
        ("init [6]  ", true),
        ("init [5]\0", false),
        ("/sbin/init\0", false),
        ("/sbin/init\x000\0", false),
        ("", false),
    ] {
        made.put("1/cmdline", line);
        assert_eq!(made.1.goes_down(), want, "{line:?}");
    }
}

#[test]
fn boot_env() {
    let boot = ["PATH=/x", "RUNLEVEL=5", "LANG=C"].map(String::from);
    assert_eq!(boot_environment(&boot), boot);
    let login = ["PATH=/x", "SSH_CONNECTION=1", "USER=root", "HOME=/root"].map(String::from);
    let want = [
        "PATH=/sbin:/usr/sbin:/bin:/usr/bin",
        "HOME=/",
        "SHELL=/bin/sh",
        "TERM=linux",
    ];
    assert_eq!(boot_environment(&login), want);
}

/// SIGKILL only for the one we noted, not for somebody with its number.
#[test]
fn kills_only_the_noted_one() {
    let mut child_ = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let proc = Proc::default();
    let number = child_.id();
    crate::tests::go::until("runs", || {
        proc.arguments(number).first().is_some_and(|a| a == "sleep")
    });
    let start = proc.stat(number).unwrap().start;
    proc.kill(&process(number, start, child("/opt/push3/other")));
    proc.kill(&process(number, start + 1, child("sleep")));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(child_.try_wait().unwrap(), None);
    proc.kill(&process(number, start, child("sleep")));
    assert!(!child_.wait().unwrap().success());
}
