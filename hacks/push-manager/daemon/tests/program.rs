//! The real program, started as Go does it: from memory.
#![cfg(target_os = "linux")]

#[path = "../src/tests/go.rs"]
mod go;
#[path = "../src/tests/old_go.rs"]
mod old_go; // goes with link/go.rs, and `runs_from_memory` too

use go::Folder;
use old_go::Go;
use rustix::fs::{MemfdFlags, memfd_create};
use rustix::process::{Pid, Signal, getpgid, getpriority_process, getsid, kill_process_group};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_push-manager");

fn in_memory() -> File {
    let memory = File::from(memfd_create("pm-parts", MemfdFlags::CLOEXEC).unwrap());
    std::io::copy(&mut File::open(PROGRAM).unwrap(), &mut &memory).unwrap();
    memory
}

#[test]
fn runs_from_memory() {
    let t = Folder::new();
    let memory = in_memory();
    let mut command = Command::new(format!("/proc/self/fd/{}", memory.as_raw_fd()));
    command.arg0("pm-parts");
    let start = Instant::now();
    let mut go = Go::start(command, &t.0);
    drop(memory);
    let (text, with) = go.receive().expect("no ready");
    println!("ready after {:?}", start.elapsed());
    assert!(
        text.starts_with(r#"{"ready":["#) && with.is_empty(),
        "{text}"
    );
    assert_eq!(go.get("/ping"), (200, "ok\n".into()));
    let comm = fs::read_to_string(format!("/proc/{}/comm", go.child.id())).unwrap();
    assert_eq!(comm, "pm-parts\n");
    go.link = None;
    assert_eq!(go.want_end(Duration::from_secs(1)).code(), Some(0));
    let lines = usize::from(text != r#"{"ready":[]}"#); // nothing to say then
    assert_eq!(go.log().lines().count(), lines, "{}", go.log());
}

#[test]
fn a_worker_started_by_hand_says_so() {
    let run = Command::new(PROGRAM)
        .arg("-worker")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    let said = String::from_utf8(run.stderr).unwrap();
    assert!(said.contains("only Push Manager starts this"), "{said}");
}

/// As on the Push: `-b` gives Live a session of its own, and nobody closes descriptors for it.
const PUSH3: &str = r#"#!/bin/bash
P=/run/push3-test.pid
case $1 in
    start) exec start-stop-daemon -S -b -m -p $P -x /bin/bash -- -c \
        'exec -a /opt/push3/XPython3Exe bash /opt/push3/push3-launcher.pyc' ;;
    stop) kill -9 "$(cat $P)"; pkill -9 -s "$(cat $P.session)"; rm -f $P $P.session ;;
esac
"#;
const LAUNCHER: &str = "cut -d' ' -f6 /proc/$$/stat >/run/push3-test.pid.session
(exec -a /opt/push3/Push3 sleep 1000) &
(exec -a /opt/push3/Live sleep 1000) &
wait
";

/// All of the made-up Live. Gone when dropped.
struct Installed;

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = Command::new(SCRIPT).arg("stop").output();
        let _ = fs::remove_file(SCRIPT);
        let _ = fs::remove_dir_all("/opt/push3");
    }
}

const SCRIPT: &str = "/etc/init.d/push3";

impl Installed {
    /// None: not in a box, or somebody else has one there.
    fn new() -> Option<Installed> {
        if !Path::new("/.dockerenv").exists() || Path::new("/opt/push3").exists() {
            return None;
        }
        let script = File::options().write(true).create_new(true).open(SCRIPT);
        script.ok()?.write_all(PUSH3.as_bytes()).unwrap();
        fs::set_permissions(SCRIPT, fs::Permissions::from_mode(0o755)).unwrap();
        let all = Installed;
        fs::create_dir("/opt/push3").unwrap();
        fs::write("/opt/push3/push3-launcher.pyc", LAUNCHER).unwrap();
        Some(all)
    }

    /// Number, start time and name in the marker of all that run.
    fn stack() -> Vec<(i32, String, &'static str)> {
        let names = fs::read_dir("/proc").unwrap().flatten();
        let numbers = names.filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok());
        let one = |n: i32| {
            let line = fs::read_to_string(format!("/proc/{n}/cmdline")).ok()?;
            let part = match line.split('\0').next()? {
                "/opt/push3/Live" => "Live",
                "/opt/push3/Push3" => "Push3",
                "/opt/push3/XPython3Exe" => "launcher",
                _ => return None,
            };
            let stat = fs::read_to_string(format!("/proc/{n}/stat")).ok()?;
            Some((n, stat[stat.rfind(')')?..].split(' ').nth(20)?.into(), part))
        };
        numbers.filter_map(one).collect()
    }

    /// One of each. A child of the launcher has its name until it is another program.
    fn is_up() -> bool {
        let mut parts: Vec<_> = Installed::stack().into_iter().map(|p| p.2).collect();
        parts.sort();
        parts == ["Live", "Push3", "launcher"]
    }

    fn live() -> Option<i32> {
        let all = Installed::stack();
        all.iter().find(|p| p.2 == "Live").map(|p| p.0)
    }
}

/// What all of the group of Push Manager gets, kill -9 too, does not reach the guard. It starts a real
/// process as Live, with the environment of the boot and nothing of ours open.
#[test]
fn the_guard_outlives_us_and_starts_live() {
    let Some(_all) = Installed::new() else {
        println!("only in a box");
        return;
    };
    assert!(
        Command::new(SCRIPT)
            .arg("start")
            .status()
            .unwrap()
            .success()
    );
    go::until("the first Live", Installed::is_up);
    let t = Folder::new();
    let (marker, note) = (t.0.join("live-stopped"), t.0.join("push-display/note"));
    fs::create_dir(t.0.join("push-display")).unwrap();
    fs::write(
        t.0.join("push-display/start-guard"),
        "echo $1 >>$GUARD_DIR/note\n",
    )
    .unwrap();
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let mut text = format!("boot {boot}"); // has its new line
    for (number, start, part) in Installed::stack() {
        text += &format!("{number} {start} {part}\n");
    }
    fs::write(&marker, text).unwrap();
    let first = Installed::live().unwrap();

    // a Push Manager with the guard in its group
    let memory = in_memory();
    let mut us = Command::new("/bin/bash")
        .args([
            "-c",
            r#"exec 3<&0; "$0" "$@" <&3 3<&- & echo $!; exec sleep 1000 <&- >&- 3<&-"#,
        ])
        .arg(format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            memory.as_raw_fd()
        ))
        .args(["live-guard".as_ref(), marker.as_os_str(), t.0.as_os_str()])
        .env_clear()
        .envs([
            ("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"),
            ("RUNLEVEL", "5"),
            ("LANG", "x"),
        ])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = us.stdin.take().unwrap();
    let mut lines = BufReader::new(us.stdout.take().unwrap()).lines();
    let mut hear = || lines.next().unwrap().unwrap();
    let guard = Pid::from_raw(hear().parse().unwrap()).unwrap();
    assert_eq!(hear(), "ready");
    let read = |name: &str| fs::read_to_string(format!("/proc/{guard}/{name}")).unwrap();
    assert_eq!(read("comm"), "pm-live\n");
    assert_eq!(getsid(Some(guard)).unwrap(), guard);
    assert_eq!(getpgid(Some(guard)).unwrap(), guard);
    // nothing open but its pipes, the log and the marker. the emulator has programs open too
    let open = fs::read_dir(format!("/proc/{guard}/fd")).unwrap().flatten();
    let mut open: Vec<_> = open
        .filter_map(|e| {
            Some((
                e.file_name().into_string().ok()?,
                fs::read_link(e.path()).ok()?,
            ))
        })
        .filter(|(n, to)| !["0", "1", "2"].contains(&n.as_str()) && !is_program(to))
        .map(|(_, to)| to)
        .filter(|to| !to.ends_with("auxv")) // the emulator
        .collect();
    // two of tokio, for the signals
    open.retain(|to| {
        !["anon_inode:", "socket:"]
            .iter()
            .any(|s| to.to_string_lossy().starts_with(s))
    });
    assert_eq!(open, [fs::canonicalize(&marker).unwrap()]);

    to.write_all(b"stop 4000000\n").unwrap();
    assert_eq!(hear(), "ok");
    assert!(Command::new(SCRIPT).arg("stop").status().unwrap().success());
    kill_process_group(Pid::from_child(&us), Signal::KILL).unwrap();
    us.wait().unwrap();
    sleep(Duration::from_millis(300));
    assert_eq!(read("comm"), "pm-live\n"); // still there, with nothing to do
    assert_eq!(Installed::stack(), []);
    let begin = Instant::now();
    drop(to);
    assert_eq!(hear(), "mine");
    while marker.exists() {
        assert!(
            begin.elapsed() < Duration::from_secs(40),
            "Live is not back"
        );
        sleep(Duration::from_millis(20));
    }
    assert!(begin.elapsed() >= Duration::from_secs(8)); // the pause, and Live stays
    let live = Installed::live().unwrap();
    assert_ne!(live, first);
    assert!(Installed::is_up(), "{:?}", Installed::stack());
    assert_eq!(fs::read_to_string(note).unwrap(), "planned\n");
    let pid = Pid::from_raw(live);
    assert_ne!(getsid(pid).unwrap(), guard);
    assert_eq!(getpriority_process(pid).unwrap(), 0);
    let environment = fs::read_to_string(format!("/proc/{live}/environ")).unwrap();
    let mine = |name: &str| environment.split('\0').any(|pair| pair == name);
    assert!(mine("RUNLEVEL=5") && mine("LANG=x"), "{environment}");
    assert!(!environment.contains("GUARD_DIR"), "{environment}");
    for file in fs::read_dir(format!("/proc/{live}/fd")).unwrap().flatten() {
        let Ok(to) = fs::read_link(file.path()) else {
            continue;
        };
        let fine = to == Path::new("/dev/null") || to.ends_with("auxv") || is_program(&to);
        assert!(fine, "Live has this open: {to:?}");
    }
}

fn is_program(path: &Path) -> bool {
    let bits = fs::metadata(path).map_or(0, |m| m.permissions().mode());
    bits & 0o111 != 0 || path.to_string_lossy().starts_with("/memfd:pm-parts")
}
