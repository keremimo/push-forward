//! Real processes: a Push Manager that gets killed, the guard, and scripts that hang. Only what a test
//! started itself gets a signal, by its number.

use crate::live::windows::Window;
use super::*;
use crate::live::look::{Part, Proc, Process};
use crate::live::stack::{NOT_SAFE, Push, Real, Times};
use crate::tests::go::Folder;
use rustix::process::{Pid, Signal, getpgid, getsid, kill_process, kill_process_group};
use std::fs::{self, File};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Who a process of these tests is: "guard" or "manager". And its folder.
const WHO: &str = "PUSH_TEST_WHO";
const DIR: &str = "PUSH_TEST_LIVE";

/// Made-up /etc/init.d/push3. Live is the file "live" with the number of its start script. The test
/// puts files there that make the script hold, fail once, or leave a child with the output open.
/// late-stop: seconds that Live needs to end.
const PUSH3: &str = r#"#!/bin/sh
exec 9>&- # the pipe of the guard, see this_again. The real one stays in the guard
was="$(pwd)"
cd "$(dirname "$0")" || exit 9
echo "$1" >>calls
[ ! -e "child-$1" ] || sleep 30 &
while [ -e "hold-$1" ]; do sleep 0.02; done
[ ! -e "look-$1" ] || {
    env | sort | grep -v '^_='; echo "folder $was"; echo "umask $(umask)"; echo "nice $(nice)"
    echo "oom $(cat /proc/$$/oom_score_adj)"; [ "$(cut -d' ' -f5 /proc/$$/stat)" != $$ ] || echo "own group"
    grep -E '^Sig(Ign|Blk)' /proc/self/status
    cat /proc/$$/limits; } >"look-$1"
[ ! -e "look-$1" ] || {
    open="$(for f in /proc/$$/fd/*; do echo "${f##*/} $(readlink "$f")"; done)"; echo "$open" >"open-$1"; }
[ ! -e "fail-$1" ] || { rm "fail-$1"; echo "no way"; exit 1; }
case $1 in
    stop) if [ -e late-stop ]; then { sleep "$(cat late-stop)"; rm -f live; } & else rm -f live; fi ;;
    start) [ ! -e live ] || { echo two >>twice; exit 1; }; echo $$ >live
        [ ! -e linger-start ] || { sleep 60 & echo $! >livepid; while sleep 0.05; do :; done; } ;;
esac
"#;

/// Real scripts, a made-up Live.
struct FileLive {
    dir: PathBuf,
    real: Real,
}

impl FileLive {
    fn live(&self) -> Option<Process> {
        let number = fs::read_to_string(self.dir.join("live")).ok()?;
        Some(Process {
            number: number.trim().parse().ok()?,
            start: 1,
            part: Part::Live,
        })
    }
}

impl Push for FileLive {
    fn stack(&self) -> Result<Vec<Process>, String> {
        Ok(self.live().into_iter().collect())
    }
    fn lives(&self, p: &Process) -> bool {
        if fs::remove_file(self.dir.join("asked")).is_ok() {
            return false; // it looks ended to who asked it to quit
        }
        self.live().as_ref() == Some(p)
    }
    fn below(&self, _: &[Process]) -> Vec<Process> {
        Vec::new()
    }
    fn kill(&self, p: &Process) {
        if self.lives(p) {
            fs::write(self.dir.join("killed"), "").unwrap();
            fs::remove_file(self.dir.join("live")).unwrap();
        }
    }
    fn quit(&self, _: &Process) {
        fs::write(self.dir.join("asked"), "").unwrap();
    }
    fn windows(&self, _: &Process) -> Option<Vec<Window>> {
        None
    }
    fn close(&self, _: &Window) {}
    fn save(&self) -> bool {
        false
    }
    fn age(&self, _: &Process) -> Duration {
        Duration::ZERO
    }
    fn boot(&self) -> Option<String> {
        self.real.boot()
    }
    fn goes_down(&self) -> bool {
        false
    }
    fn planned(&self) -> Result<(), String> {
        Ok(())
    }
    fn run(
        &self,
        action: Action,
        limit: Duration,
        begin: &mut dyn FnMut(u32) -> bool,
    ) -> Result<(), String> {
        self.real.run(action, limit, begin)
    }
    fn script_runs(&self, number: u32) -> bool {
        self.real.script_runs(number)
    }
    fn kill_script(&self, action: Action, number: u32) {
        self.real.kill_script(action, number);
    }
    fn scripts(&self, action: Action) -> Vec<u32> {
        self.real.scripts(action)
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Long where only a broken one needs it: the machine can be slow. The files limit, silence and frozen
/// (ms) of a test say something shorter.
const TIMES: Times = Times {
    answer: Duration::ZERO,
    tick: Duration::from_millis(100),
    pause: Duration::from_millis(200),
    retry: Duration::from_millis(100),
    settle: Duration::from_millis(50),
    limit: Duration::from_secs(20),
    changes: Duration::from_secs(60),
    word: Duration::from_secs(10),
    frozen: Duration::from_secs(10),
    silence: Duration::from_secs(60),
    guard: Duration::from_secs(60),
};

fn stack(dir: &Path) -> Stack {
    let environment = std::env::vars().map(|(k, v)| format!("{k}={v}"));
    let push = FileLive {
        dir: dir.into(),
        real: Real {
            proc: Proc::default(),
            script: dir.join("push3"),
            environment: environment.collect(),
            push_display: dir.into(),
            save: Box::new(|| false),
        },
    };
    let mut times = TIMES;
    let of = |name: &str| {
        let text = fs::read_to_string(dir.join(name)).ok()?;
        Some(ms(text.trim().parse().unwrap()))
    };
    times.limit = of("limit").unwrap_or(times.limit);
    times.silence = of("silence").unwrap_or(times.silence);
    times.frozen = of("frozen").unwrap_or(times.frozen);
    let mut stack = Stack::new(Arc::new(push), times, dir.join("plugins/live-stopped"));
    let dir = dir.to_owned();
    stack.guard = Some(Arc::new(move |_| this_again("guard", &dir, true)));
    stack
}

/// This program once more, as somebody else. The frame of the tests prints on standard output: that
/// must not go into the pipe to the guard. `with_out`: it finds the real one at descriptor 9.
fn this_again(who: &str, dir: &Path, with_out: bool) -> Command {
    let me = std::env::current_exe().unwrap();
    let mut command = if with_out {
        let mut command = Command::new("/bin/bash");
        let text = r#"exec 9>&1 >/dev/null; exec -a pm-live "$0" "$@""#;
        command.args(["-c", text]).arg(me);
        command
    } else {
        Command::new(me)
    };
    command
        .args(["--exact", "live::guard::tests::this_program_again"])
        .args(["--ignored", "--nocapture", "--test-threads=1"])
        .env(WHO, who)
        .env(DIR, dir);
    if !with_out {
        command.stdout(Stdio::null());
    }
    command
}

/// Not a test: a second process of the ones below.
#[test]
#[ignore = "the others start it"]
fn this_program_again() {
    let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
        return;
    };
    let mut stack = stack(&dir);
    if std::env::var(WHO).unwrap() == "guard" {
        let out = File::options().write(true).open("/proc/self/fd/9").unwrap();
        std::process::exit(guard(&mut stack, std::io::stdin(), out));
    }
    // Push Manager, for one restart
    let put = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
    stack.restart(|_, _| {
        put("working", "");
        while dir.join("hold-work").exists() {
            sleep(ms(10));
        }
    });
    put("ended", &format!("{}{}", stack.step, stack.trouble));
    std::process::exit(0);
}

/// Longer than that of the others: many shells start here, on a machine with a lot to do.
#[track_caller]
fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        let late = start.elapsed() > Duration::from_secs(60);
        assert!(!late, "never: {what}");
        sleep(ms(10));
    }
}

struct Made(Folder);

/// A Push Manager. Gone with all of its group when dropped.
struct Manager(Child);

impl Manager {
    fn pid(&self) -> Pid {
        Pid::from_child(&self.0)
    }

    fn kill(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }

    #[track_caller]
    fn ends(&mut self) {
        let start = Instant::now();
        while self.0.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < Duration::from_secs(60), "no end");
            sleep(ms(5));
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Made {
    fn new() -> Made {
        let made = Made(Folder::new());
        made.put("push3", PUSH3);
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(made.path("push3"), mode).unwrap();
        made.put("live", "4999999"); // no real number: a script of the test can get a small one
        made
    }

    fn with(files: &[&str]) -> Made {
        let made = Made::new();
        for file in files {
            let (name, text) = file.split_once(' ').unwrap_or((file, ""));
            made.put(name, text);
        }
        made
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.0.join(name)
    }
    fn has(&self, name: &str) -> bool {
        self.path(name).exists()
    }
    fn put(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }
    fn remove(&self, name: &str) {
        let _ = fs::remove_file(self.path(name));
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap_or_default()
    }
    fn calls(&self) -> Vec<String> {
        self.read("calls").lines().map(String::from).collect()
    }
    fn called(&self, action: &str) -> bool {
        self.calls().iter().any(|call| call == action)
    }
    fn marked(&self) -> bool {
        self.has("plugins/live-stopped")
    }

    fn stack(&self) -> Stack {
        stack(&self.0.0)
    }

    /// A Push Manager that restarts Live at once, in a group of its own.
    fn manager(&self) -> Manager {
        let mut command = this_again("manager", &self.0.0, false);
        Manager(command.process_group(0).spawn().unwrap())
    }

    /// It is in the middle of the change.
    fn working(&self) -> Manager {
        self.put("hold-work", "");
        let manager = self.manager();
        until("work", || self.has("working"));
        manager
    }

    /// Guards of this Push, by our folder in their environment. Not one that is still bash.
    fn guards(&self) -> Vec<Pid> {
        let want = format!("{DIR}={}", self.0.0.display());
        let me = |pid: &u32| {
            let read = |name: &str| fs::read(format!("/proc/{pid}/{name}")).unwrap_or_default();
            let environment = String::from_utf8_lossy(&read("environ")).into_owned();
            let mut pairs = environment.split('\0');
            let ours = pairs.clone().any(|pair| pair == want);
            ours && pairs.any(|pair| pair == format!("{WHO}=guard"))
                && read("cmdline").starts_with(b"pm-live\0")
        };
        let names = fs::read_dir("/proc").unwrap().flatten();
        let numbers = names.filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
        let pids = numbers.filter(me).map(|n| Pid::from_raw(n as i32).unwrap());
        pids.collect()
    }

    /// Live runs, marker and guard are gone, and Live was never started twice.
    #[track_caller]
    fn back(&self, starts: usize) {
        let start = Instant::now();
        while !self.has("live") || self.marked() || !self.guards().is_empty() {
            let late = start.elapsed() > Duration::from_secs(60);
            assert!(!late, "calls {:?}, marker {}", self.calls(), self.marked());
            sleep(ms(50));
        }
        sleep(ms(300));
        let calls = self.calls();
        let got = calls.iter().filter(|call| *call == "start").count();
        assert_eq!(got, starts, "{calls:?}");
        assert!(!self.has("twice") && self.has("live"), "{calls:?}");
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        for action in ["stop", "start", "work"] {
            self.remove(&format!("hold-{action}")); // scripts that hold
        }
    }
}

/// Push Manager is killed at each point of a restart.
#[test]
fn guard_starts_live() {
    // files before the restart; moment of the kill; what goes a bit after the kill; starts
    type Case = (
        &'static str,
        &'static [&'static str],
        &'static str,
        &'static str,
        usize,
    );
    let cases: &[Case] = &[
        ("in the stop script", &["hold-stop"], "stop", "hold-stop", 1),
        (
            "stop script hangs",
            &["hold-stop", "limit 3000"],
            "stop",
            "",
            1,
        ),
        ("while plugins change", &["hold-work"], "work", "", 1),
        (
            "in the start script",
            &["hold-start"],
            "start",
            "hold-start",
            1,
        ),
        (
            "Live dies slowly",
            &["late-stop 1.5", "hold-stop"],
            "stop",
            "hold-stop",
            1,
        ),
        (
            "Live does not die",
            &["late-stop 60", "hold-stop"],
            "stop",
            "hold-stop",
            1,
        ),
        ("between two tries", &["fail-start"], "start", "", 2),
        ("kill of the group", &["hold-work"], "work", "", 1),
    ];
    thread::scope(|all| {
        for &(name, files, when, drops, starts) in cases {
            all.spawn(move || {
                let p = Made::with(files);
                let mut manager = p.manager();
                until(when, || match when {
                    "work" => p.has("working"),
                    call => p.called(call),
                });
                assert!(p.marked(), "{name}");
                assert_eq!(p.guards().len(), 1, "{name}");
                if name == "kill of the group" {
                    // the guard takes a session of its own first
                    let _ = kill_process_group(manager.pid(), Signal::TERM);
                    let _ = kill_process_group(manager.pid(), Signal::KILL);
                }
                manager.0.kill().unwrap();
                manager.0.wait().unwrap();
                if !drops.is_empty() {
                    sleep(ms(300));
                    p.remove(drops);
                }
                p.back(starts);
                let kills = ["stop script hangs", "Live does not die"].contains(&name);
                assert_eq!(p.has("killed"), kills, "{name}");
            });
        }
    });
}

/// All went well: the guard goes at once and starts nothing. While it is there: its name, its session,
/// and no descriptor but its pipes, the marker and the log.
#[test]
fn guard_is_done() {
    let p = Made::new();
    let mut stack = p.stack();
    // open here and not close-on-exec would be a leak. all of std is
    let _ours = File::open("/etc/passwd").unwrap();
    stack.protect().unwrap();
    let pid = Pid::from_child(stack.link.as_ref().unwrap().child.as_ref().unwrap());
    let dir = PathBuf::from(format!("/proc/{pid}"));
    let args = fs::read(dir.join("cmdline")).unwrap();
    let args = String::from_utf8_lossy(&args).into_owned();
    // "push_manager-<hash>" is the test program itself, as its only word
    assert!(
        args.starts_with("pm-live\0") && !args.contains("push-manager"),
        "{args:?}"
    );
    let names: Vec<_> = fs::read_dir(dir.join("task"))
        .unwrap()
        .map(|task| fs::read_to_string(task.unwrap().path().join("comm")).unwrap())
        .collect();
    assert!(names.contains(&"pm-live\n".to_string()), "{names:?}");
    assert_eq!(
        (getsid(Some(pid)).unwrap(), getpgid(Some(pid)).unwrap()),
        (pid, pid)
    );
    let mut open: Vec<_> = fs::read_dir(dir.join("fd"))
        .unwrap()
        .filter_map(|fd| fs::read_link(fd.unwrap().path()).ok())
        .map(|to| to.to_string_lossy().into_owned())
        .collect();
    open.retain(|to| to.starts_with('/') && to != "/dev/null" && !to.contains("push_manager-"));
    let marker = p.path("plugins/live-stopped");
    let marker = fs::canonicalize(marker).unwrap();
    assert!(
        open.contains(&marker.to_string_lossy().into_owned()),
        "{open:?}"
    );
    assert!(!open.contains(&"/etc/passwd".into()), "{open:?}");

    stack.release();
    let begin = Instant::now();
    until("the guard is gone", || p.guards().is_empty());
    assert!(begin.elapsed() < ms(5000), "{:?}", begin.elapsed());
    stack.restart(|_, _| {});
    p.back(1);
    assert_eq!(p.calls(), ["stop", "start"]);
}

#[test]
fn no_guard_no_stop() {
    for (name, args) in [
        ("no program", &["/no/such/program"][..]),
        ("ends at once", &["true"]),
        ("says nothing", &["sleep", "20"]),
        ("says nonsense", &["echo", "hello"]),
        (
            "says a lot",
            &["sh", "-c", "head -c 9999 /dev/zero; exec sleep 20"],
        ),
        ("goes after yes", &["echo", "ready"]),
        ("no more words", &["sh", "-c", "echo ready; exec sleep 20"]),
        (
            "another word",
            &["sh", "-c", "echo ready; echo no; exec sleep 20"],
        ),
    ] {
        let p = Made::new();
        let mut stack = p.stack();
        stack.times.word = ms(300);
        stack.guard = Some(Arc::new(move |_| {
            let mut command = Command::new(args[0]);
            command.args(&args[1..]);
            command
        }));
        stack.restart(|s, _| s.step = "work done".into()); // a panic would only be logged
        assert_eq!(
            (p.calls().len(), stack.step.as_str()),
            (0, NOT_SAFE),
            "{name}"
        );
        assert!(
            !p.marked() && stack.link.is_none() && p.has("live"),
            "{name}"
        );
    }
    // another guard is there
    let p = Made::new();
    let mut stack = p.stack();
    stack.mark().unwrap();
    let _lock = stack.lock().unwrap();
    stack.restart(|s, _| s.step = "work done".into());
    assert!(p.calls().is_empty() && p.marked() && stack.step == NOT_SAFE);
}

/// The guard is killed: Push Manager starts Live itself. Nobody else does.
#[test]
fn guard_is_killed() {
    let p = Made::new();
    let mut manager = p.working();
    kill_process(p.guards()[0], Signal::TERM).unwrap(); // killall finds it by its file
    sleep(ms(200));
    assert_eq!(p.guards().len(), 1, "TERM ends the guard");
    kill_process(p.guards()[0], Signal::KILL).unwrap();
    p.remove("hold-work");
    manager.ends();
    p.back(1);
    assert_eq!(p.read("ended"), "");
}

/// Push Manager hangs: the guard starts Live after some silence. Push Manager wakes up and starts no
/// second one.
#[test]
fn manager_hangs() {
    let p = Made::with(&["silence 1500"]);
    let mut manager = p.working();
    kill_process(manager.pid(), Signal::STOP).unwrap();
    p.back(1);
    kill_process(manager.pid(), Signal::CONT).unwrap();
    p.remove("hold-work");
    manager.ends();
    p.back(1);
}

/// The same, and the guard is killed in its start: its script goes on, and no second one begins.
#[test]
fn guard_is_killed_in_its_start() {
    let p = Made::with(&["silence 1500", "hold-start"]);
    let mut manager = p.working();
    kill_process(manager.pid(), Signal::STOP).unwrap();
    until("the guard starts Live", || p.called("start"));
    kill_process(p.guards()[0], Signal::KILL).unwrap();
    p.remove("hold-work");
    kill_process(manager.pid(), Signal::CONT).unwrap();
    sleep(ms(1000));
    assert_eq!(p.calls().len(), 2, "{:?}", p.calls());
    p.remove("hold-start");
    manager.ends();
    p.back(1);
}

/// It wakes up while the guard starts Live: it must wait for the guard.
#[test]
fn never_two_starters() {
    let p = Made::with(&["silence 1500", "frozen 400", "hold-start"]);
    let mut manager = p.working();
    kill_process(manager.pid(), Signal::STOP).unwrap();
    until("the guard starts Live", || p.called("start"));
    p.remove("hold-work");
    kill_process(manager.pid(), Signal::CONT).unwrap();
    sleep(ms(700)); // longer than for a frozen guard: this one says that it is at work
    assert_eq!(p.calls().len(), 2, "{:?}", p.calls());
    p.remove("hold-start");
    p.back(1);
    manager.ends();
}

/// A word of ours ends no silence: it is counted from the last script. And no script, no silence.
#[test]
fn silence_begins_with_a_script() {
    let p = Made::with(&["silence 700"]);
    let mut stack = p.stack();
    stack.protect().unwrap();
    sleep(ms(1200));
    assert_eq!(p.guards().len(), 1);
    p.remove("live");
    let guard = stack.link.as_mut().unwrap();
    assert!(matches!(
        guard.tell(Action::Stop, 4_000_000, ms(5000)),
        Told::Ok
    ));
    for _ in 0..8 {
        let _ = guard.to.write_all(b"hello\n"); // not from us
        sleep(ms(100));
    }
    assert!(matches!(
        guard.tell(Action::Start, 4_000_000, ms(5000)),
        Told::Mine
    ));
    guard.await_end(Duration::from_secs(20));
    p.back(1);
}

/// Push Manager dies before the first script: Live was not stopped, so it is left alone. It was off
/// since before: it is started.
#[test]
fn dies_before_stop() {
    for starts in [0, 1] {
        let p = Made::new();
        if starts == 1 {
            p.remove("live");
        }
        let mut stack = p.stack();
        stack.protect().unwrap();
        stack.link = None;
        p.back(starts);
        assert!(!p.has("killed") && p.calls().len() == starts);
    }
}

/// Push Manager dies before it hears the answer: writing that must not end the guard.
#[test]
fn guard_answers_nobody() {
    let p = Made::new();
    let mut stack = p.stack();
    stack.protect().unwrap();
    p.remove("live");
    let guard = stack.link.as_mut().unwrap();
    let null = File::open("/dev/null").unwrap();
    guard.from.from = ChildStdout::from(OwnedFd::from(null)); // closes the way back
    guard.to.write_all(b"stop 4000000\n").unwrap();
    sleep(ms(50));
    stack.link = None;
    p.back(1);
}

/// The next Push Manager waits for a guard that is still at work.
#[test]
fn guard_from_before() {
    let p = Made::with(&["hold-start"]);
    let mut manager = p.manager();
    until("start", || p.called("start"));
    manager.kill();
    let mut next = p.stack();
    let recovers = thread::spawn(move || next.recover(Duration::from_secs(3600)));
    sleep(ms(800)); // it would have started Live by now: settle and pause are 250
    assert!(!recovers.is_finished(), "does not wait");
    assert_eq!(p.calls(), ["stop", "start"]);
    p.remove("hold-start");
    recovers.join().unwrap();
    p.back(1);
}

/// The next Push Manager reads in the marker who was there: a Live that dies slowly is not "Live
/// runs". The one before died, and so did its guard.
#[test]
fn both_killed() {
    let p = Made::with(&["late-stop 1", "hold-stop"]);
    let mut manager = p.manager();
    until("stop", || p.called("stop"));
    kill_process(p.guards()[0], Signal::KILL).unwrap();
    manager.kill();
    p.remove("hold-stop");
    p.stack().recover(Duration::from_secs(3600));
    p.back(1);
}

/// Both die while the stop script hangs. It must not end Live after the next Push Manager has said that
/// all is well.
#[test]
fn both_killed_stop_hangs() {
    let p = Made::with(&["hold-stop"]);
    let mut manager = p.manager();
    until("stop", || p.called("stop"));
    kill_process(p.guards()[0], Signal::KILL).unwrap();
    manager.kill();
    p.stack().recover(Duration::from_secs(3600));
    p.remove("hold-stop");
    sleep(ms(500));
    assert!(p.has("live") && !p.marked());
    assert_eq!(p.calls(), ["stop"]);
}

/// A script hangs, or leaves a child that keeps the output open.
#[test]
fn stack_hangs() {
    let cases: &[(&str, &str, bool, &[&str])] = &[
        ("stop hangs", "hold-stop", false, &["stop", "start"]),
        (
            "start hangs once",
            "hold-start",
            true,
            &["stop", "start", "start"],
        ),
        ("child of stop", "child-stop", false, &["stop", "start"]),
        ("child of start", "child-start", false, &["stop", "start"]),
        (
            "start says no",
            "fail-start",
            false,
            &["stop", "start", "start"],
        ),
        ("nothing of it all", "nothing", false, &["stop", "start"]),
    ];
    thread::scope(|all| {
        for &(name, file, drops, calls) in cases {
            all.spawn(move || {
                let p = Made::with(&[file]);
                if file.starts_with("hold") {
                    p.put("limit", "3000");
                }
                let mut stack = p.stack();
                let begin = Instant::now();
                thread::scope(|both| {
                    if drops {
                        both.spawn(|| {
                            until("second start", || p.calls().len() >= 3);
                            p.remove(file);
                        });
                    }
                    stack.restart(|_, _| {});
                });
                if name.starts_with("child") {
                    // nobody waits for it
                    let took = begin.elapsed();
                    assert!(took < Duration::from_secs(15), "{name}: {took:?}");
                }
                p.back(calls.len() - 1);
                assert_eq!(p.calls(), calls, "{name}");
                assert_eq!(
                    (stack.step.as_str(), stack.trouble.as_str()),
                    ("", ""),
                    "{name}"
                );
            });
        }
    });
}

/// The start hangs, but Live runs, from its group: only the script is ended.
#[test]
fn a_start_that_hangs_keeps_live() {
    let p = Made::with(&["linger-start", "limit 3000"]);
    p.stack().restart(|_, _| {});
    p.back(1);
    let live: i32 = p.read("livepid").trim().parse().unwrap();
    // ends it too
    kill_process(Pid::from_raw(live).unwrap(), Signal::KILL)
        .expect("Live was ended with the script");
}

/// All starts hang: said, and the marker stays for the next start of ours.
#[test]
fn all_starts_hang() {
    let p = Made::with(&["hold-start", "limit 3000"]);
    let mut stack = p.stack();
    stack.restart(|_, _| {});
    let page = "Live could not be started again: push3 start: no end after 3 s";
    assert!(stack.trouble.starts_with(page), "{}", stack.trouble);
    assert_eq!((p.calls().len(), p.marked()), (4, true));
    until("no guard", || p.guards().is_empty());
}

/// Live must find what a boot gives, whoever starts it. Push Manager itself runs at nice 19 with SIGINT
/// ignored, as its service script starts it.
#[test]
fn same_surroundings() {
    let look = |kill: bool, more: &[(&str, &str)]| {
        let p = Made::with(&["look-start", "hold-work"]);
        let me = this_again("manager", &p.0.0, false);
        let mut command = Command::new("sh");
        let text = r#"trap "" INT; umask 077; ulimit -Sc 7; echo 300 >/proc/self/oom_score_adj; exec nice -n 19 "$0" "$@""#;
        command
            .args(["-c", text])
            .arg(std::env::current_exe().unwrap());
        command
            .args(me.get_args())
            .env_clear()
            .envs(me.get_envs().filter_map(|(k, v)| Some((k, v?))))
            .env("PATH", std::env::var("PATH").unwrap())
            .env("TMPDIR", std::env::temp_dir())
            .env("HOME", "/root")
            .env("SSH_TTY", "x")
            .envs(more.iter().copied())
            .stdout(Stdio::null());
        let mut manager = Manager(command.process_group(0).spawn().unwrap());
        until("work", || p.has("working"));
        let nice = rustix::process::getpriority_process(Some(manager.pid())).unwrap();
        assert_eq!(nice, 19);
        if kill {
            manager.kill();
        }
        p.remove("hold-work");
        p.back(1);
        for line in p.read("open-start").lines() {
            // the emulator adds programs of its own. 3: the shell reads this list there. 9: only the
            // guard of these tests has that
            let (n, to) = line.split_once(' ').unwrap();
            let fine = match n {
                "0" => to.starts_with("pipe:"),
                "1" | "2" => to.starts_with("/memfd:push3 "),
                "3" | "9" => true,
                _ => !to.starts_with("pipe:") && !to.contains("live-stopped"),
            };
            assert!(fine, "Live has this of ours: {line}");
        }
        p.read("look-start").replace(p.0.0.to_str().unwrap(), "DIR")
    };
    let (ours, guards) = (look(false, &[]), look(true, &[]));
    assert_eq!(ours, guards);
    let init = fs::read_to_string("/proc/1/limits").unwrap();
    // the size of files: a test run may have a hard limit
    for line in init.lines().filter(|l| !l.starts_with("Max file size")) {
        assert!(ours.contains(line), "init has {line:?}, not {ours}");
    }
    for line in [
        "HOME=/",
        "TERM=linux",
        "folder /",
        "umask 0022",
        "own group",
        "nice 0",
        "oom 0",
    ] {
        assert!(ours.lines().any(|l| l == line), "no {line:?} in {ours}");
    }
    for line in ours.lines() {
        // 34: Docker itself ignores it. 33, 32: of a C library
        if let Some(mask) = line.strip_prefix("SigIgn:") {
            let mask = u64::from_str_radix(mask.trim(), 16).unwrap();
            assert_eq!(mask & !(7 << 31), 0, "{line}");
        }
    }
    assert!(!ours.contains("SSH_TTY"), "environment of a login: {ours}");
    let boot = look(false, &[("RUNLEVEL", "5"), ("LANG", "x")]);
    assert!(
        boot.contains("LANG=x\n") && boot.contains("RUNLEVEL=5\n"),
        "{boot}"
    );
}
