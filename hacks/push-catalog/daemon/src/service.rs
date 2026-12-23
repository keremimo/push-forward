//! service of a hack: init script, start links, PID file.

use crate::file::{self, sync_folder};
use crate::places::{PidFiles, Places, service};
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// For one call of an init script. Its own stop needs 7 s at most.
pub const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });
/// Of what a script says, the rest is dropped.
const SAID: usize = 64 << 10;

/// Process group of an init script, and so of the hack that it starts.
pub enum Group {
    /// The daemon: at the limit all of the group is killed.
    Own,
    /// -repair, -suspend, -resume: Push Manager may kill that group, script must be in it. At the
    /// limit only the script is killed.
    Callers,
}

pub struct Outcome {
    pub ok: bool,
    pub text: String,
}

/// Runs the init script of a hack. Waits for the script only: a hack may keep its output open.
pub fn call(p: &Places, id: &str, action: &str, limit: Option<Duration>, group: Group) -> Outcome {
    let script = p.script(id);
    let mut command = Command::new(&script);
    command.arg(action).stdin(Stdio::null());
    if let Group::Own = group {
        command.process_group(0);
    }
    command.envs(p.env.iter().map(|(name, value)| (name, value)));
    if !matches!(p.pid_files, PidFiles::VarRun) {
        command.env("PIDF", p.pid_file(id));
    }
    let said = no_name().ok(); // none, as on a full disk: it still must run
    let output = || {
        let file = said.as_ref().and_then(|f| f.try_clone().ok());
        file.map_or_else(Stdio::null, Stdio::from)
    };
    command.stdout(output()).stderr(output());
    let mut child = match spawn(&mut command) {
        Ok(child) => child,
        Err(e) => {
            return Outcome {
                ok: false,
                text: format!("{}: {e}\n", script.display()),
            };
        }
    };
    let ended = wait(&mut child, limit);
    if ended.is_none() {
        if let Group::Own = group {
            let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
        }
        let _ = child.kill();
        wait(&mut child, Some(Duration::from_secs(2))); // stuck in the kernel: go on without it
    }
    let mut text = said.map_or(String::new(), |file| {
        let mut said = vec![0; SAID];
        let n = file.read_at(&mut said, 0).unwrap_or(0);
        String::from_utf8_lossy(&said[..n]).into_owned()
    });
    if let (None, Some(limit)) = (ended, limit) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let after = limit.as_secs();
        text += &format!("{} {action}: ended after {after} s\n", service(id));
    }
    Outcome {
        ok: ended.is_some_and(|status| status.success()),
        text,
    }
}

/// New file that has no name any more: gone with the last one who has it open.
fn no_name() -> io::Result<File> {
    static N: AtomicU32 = AtomicU32::new(0);
    let mut tries = 0;
    loop {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let name = format!("push-catalog-{}-{n}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // create_new: a prepared link there is not followed
        let mut open = OpenOptions::new();
        open.read(true).append(true).create_new(true).mode(0o600);
        match open.open(&path) {
            Ok(file) => {
                let _ = fs::remove_file(&path);
                return Ok(file);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) => return Err(e),
        }
    }
}

// a process that was just started can have a copy of the script's file open for a moment
fn spawn(command: &mut Command) -> io::Result<Child> {
    let start = Instant::now();
    loop {
        match command.spawn() {
            Err(e)
                if e.kind() == ErrorKind::ExecutableFileBusy
                    && start.elapsed() < Duration::from_secs(2) =>
            {
                sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

/// None: still runs at the limit.
fn wait(child: &mut Child, limit: Option<Duration>) -> Option<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if limit.is_none_or(|l| start.elapsed() < l) => {
                sleep(Duration::from_millis(10));
            }
            _ => return None,
        }
    }
}

/// Does the process in the PID file live? None: no PID file, nobody can tell.
pub fn alive(p: &Places, id: &str) -> Option<bool> {
    let text = file::read(&p.pid_file(id), 4096).ok()?;
    let pid = String::from_utf8_lossy(&text).trim().parse().ok();
    let pid = pid.filter(|n| *n > 0).and_then(Pid::from_raw);
    Some(pid.is_some_and(is_alive))
}

fn is_alive(pid: Pid) -> bool {
    match test_kill_process(pid) {
        Err(rustix::io::Errno::SRCH) => false,
        _ => {
            // Linux: a zombie takes signals too. Its state comes after the name, that is in ()
            let stat = fs::read(format!("/proc/{}/stat", pid.as_raw_nonzero()));
            let stat = stat.unwrap_or_default();
            let state = stat.rsplit(|b| *b == b')').next().unwrap_or_default();
            !matches!(state.trim_ascii_start().first(), Some(b'Z' | b'X'))
        }
    }
}

/// Writes the init script. Not on, not started. Whole new script or the old one, also after a
/// power cut.
pub fn make(p: &Places, id: &str, binary: &str) -> io::Result<()> {
    let script = p.script(id);
    let mode = match fs::symlink_metadata(&script) {
        Ok(old) if old.is_file() => old.permissions().mode() | 0o111,
        Ok(_) => return Err(io::Error::other("something else is there")),
        Err(_) => 0o711,
    };
    let text = include_str!("service.initd.in")
        .replace("@SVC@", &service(id))
        .replace("@ID@", id)
        .replace("@DIR@", &p.hack(id).to_string_lossy())
        .replace(
            "@LOG@",
            &p.logs().join(format!("{id}.log")).to_string_lossy(),
        )
        .replace("@BIN@", binary);
    replace(&script, text.as_bytes(), mode)
}

/// Whole new file or the old one, on disk when this returns.
pub fn replace(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".new");
    let new = PathBuf::from(name);
    let _ = fs::remove_file(&new); // of a run that was cut short
    let write = || {
        let mut open = OpenOptions::new();
        let mut file = open.write(true).create_new(true).mode(0o600).open(&new)?;
        file.write_all(data)?;
        file.set_permissions(Permissions::from_mode(mode))?; // not cut by the umask
        file.sync_all()?;
        fs::rename(&new, path)
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    sync_folder(path.parent().unwrap_or(Path::new("/")))
}

/// false: is not there, or was killed at the limit.
fn update_rc(p: &Places, args: &[&str]) -> bool {
    let program = p.update_rc.as_ref();
    program.is_some_and(|u| runs(Command::new(u).args(args), LIMIT))
}

/// Without its output. false: is not there, or was killed at the limit.
fn runs(command: &mut Command, limit: Duration) -> bool {
    command.stdin(Stdio::null());
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let ended = wait(&mut child, Some(limit)).is_some();
    if !ended {
        let _ = child.kill();
        wait(&mut child, Some(Duration::from_secs(2)));
    }
    ended
}

/// On at the next start of the Push. has_link says if it worked.
pub fn link(p: &Places, id: &str) {
    let script = p.script(id);
    let ours = !update_rc(p, &[&service(id), "defaults"]);
    for n in (2..=5).filter(|_| ours) {
        let dir = p.rc.join(format!("rc{n}.d"));
        // one per folder, whatever its number: two start the hack twice
        let mut there = starts(&dir, id);
        there.retain(|at| leads(at, &script));
        there.sort();
        for second in there.iter().skip(1) {
            let _ = fs::remove_file(second);
        }
        if there.is_empty() {
            let at = dir.join(format!("S99{}", service(id)));
            let _ = fs::remove_file(&at);
            let _ = symlink(&script, &at);
        }
    }
    let _ = sync_links(p); // it is on now, a later start of the Push is all that can suffer
}

pub fn unlink(p: &Places, id: &str) -> io::Result<()> {
    update_rc(p, &["-f", &service(id), "remove"]);
    let mut done = Ok(());
    for at in links(p, id) {
        if let Err(e) = fs::remove_file(&at) {
            let why = format!("{}: {e}", at.display());
            done = Err(io::Error::new(e.kind(), why));
        }
    }
    done.and(sync_links(p))
}

/// /etc is another partition than the list: without this a power cut can undo a change of links.
fn sync_links(p: &Places) -> io::Result<()> {
    let mut done = Ok(());
    for dir in rc_folders(p) {
        if let Err(e) = sync_folder(&dir) {
            let why = format!("{}: {e}", dir.display());
            done = Err(io::Error::new(e.kind(), why));
        }
    }
    done
}

/// On = has a start link. Not "runs now": push-display has no process of its own. update-rc.d
/// picks the number, so any will do.
pub fn has_link(p: &Places, id: &str) -> bool {
    !links(p, id).is_empty()
}

/// Also by a relative link, as update-rc.d makes them.
fn leads(link: &Path, script: &Path) -> bool {
    let real = |path| fs::canonicalize(path).ok();
    fs::read_link(link).is_ok_and(|to| to == script)
        || real(link).is_some_and(|to| real(script) == Some(to))
}

fn links(p: &Places, id: &str) -> Vec<PathBuf> {
    let folders = rc_folders(p);
    folders.iter().flat_map(|d| starts(d, id)).collect()
}

/// S<number>push-hack-<id>. Only a number: another hack can be named push-hack-<id>.
fn starts(dir: &Path, id: &str) -> Vec<PathBuf> {
    let service = service(id);
    names(dir, |name| {
        let rest = name
            .strip_prefix('S')
            .and_then(|n| n.strip_suffix(&service));
        rest.is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn rc_folders(p: &Places) -> Vec<PathBuf> {
    let mut all = names(&p.rc, |n| n.starts_with("rc") && n.ends_with(".d"));
    all.retain(|dir| dir.is_dir());
    all
}

/// What is in the folder with such a name.
fn names(dir: &Path, fits: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let all = fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter(|e| e.file_name().to_str().is_some_and(&fits))
        .map(|e| e.path())
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::file::tests::synced;
    use crate::lock::tests::{Folder, pipe, soon};
    use crate::places::tests::below;
    use std::fs;
    use std::io::Write;
    use std::path::Path;
    use std::process::Stdio;

    /// A file to run. Another process writes it: a process that a test beside this one starts
    /// could hold ours open for a moment, and then it cannot run.
    pub fn program(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut sh = Command::new("sh")
            .args(["-c", "cat >\"$0\" && chmod 755 \"$0\""])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success());
    }

    pub fn pid(p: &Places, id: &str) -> i32 {
        let text = fs::read_to_string(p.pid_file(id)).unwrap();
        text.trim().parse().unwrap()
    }

    pub fn lives(pid: i32) -> bool {
        is_alive(Pid::from_raw(pid).unwrap())
    }

    pub fn kill(pid: i32) {
        let _ = rustix::process::kill_process(Pid::from_raw(pid).unwrap(), Signal::KILL);
    }

    fn places(t: &Folder) -> Places {
        let p = below(&t.0);
        for dir in [&p.initd, &t.0.join("run"), &p.rc] {
            fs::create_dir_all(dir).unwrap();
        }
        p
    }

    fn call_free(p: &Places, action: &str) -> Outcome {
        call(p, "a", action, None, Group::Own)
    }

    // self-test 3b2
    #[test]
    fn stop_returns_only_once_the_hack_has_exited() {
        let t = Folder::new();
        let p = places(&t);
        let slow = "#!/bin/sh\ntrap 'sleep 1.5; exit 0' TERM\nwhile :; do sleep 0.1; done\n";
        program(&p.hack("a").join("slow hack"), slow);
        make(&p, "a", "slow hack").unwrap();
        let out = call_free(&p, "start");
        assert!(
            out.ok && out.text == "starting push-hack-a\n",
            "{}",
            out.text
        );
        sleep(Duration::from_millis(300));
        let hack = pid(&p, "a");
        assert!(lives(hack));
        assert_eq!(alive(&p, "a"), Some(true));
        assert!(call_free(&p, "stop").ok);
        assert!(!lives(hack));
        assert_eq!(alive(&p, "a"), None);
    }

    // self-test 3b2: a process that outlives kill -9 cannot be made, so a stand-in kill says
    // "still there"
    #[test]
    fn stop_fails_when_the_process_stays() {
        let t = Folder::new();
        let p = places(&t);
        make(&p, "a", "run").unwrap();
        let stuck = "kill() { return 0; }; sleep() { :; }; nice() { :; }; . \"$0\"";
        for action in ["stop", "restart"] {
            fs::write(p.pid_file("a"), "12345\n").unwrap();
            let out = Command::new("sh")
                .args(["-c", stuck])
                .arg(p.script("a"))
                .arg(action)
                .env("PIDF", p.pid_file("a"))
                .output()
                .unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            assert!(!out.status.success(), "{action}");
            assert_eq!(pid(&p, "a"), 12345);
            assert_eq!(
                said,
                "stopping push-hack-a\npush-hack-a still running (pid 12345)\n"
            );
        }
    }

    #[test]
    fn script_is_new_or_old_never_half() {
        use std::os::unix::fs::PermissionsExt;
        let t = Folder::new();
        let p = places(&t);
        let mode = || fs::metadata(p.script("a")).unwrap().permissions().mode() & 0o7777;
        make(&p, "a", "run").unwrap();
        assert_eq!(mode(), 0o711);
        let text = fs::read_to_string(p.script("a")).unwrap();
        assert!(!text.contains('@'), "{text}");
        assert!(text.contains(&format!("BIN=\"{}/run\"; CFG=", p.hack("a").display())));
        assert!(text.contains("PIDF=\"${PIDF:-/var/run/push-hack-a.pid}\"\n"));
        fs::write(p.script("a"), "old").unwrap();
        fs::set_permissions(p.script("a"), fs::Permissions::from_mode(0o644)).unwrap();
        make(&p, "a", "run").unwrap();
        assert_eq!(fs::read_to_string(p.script("a")).unwrap(), text);
        assert_eq!(mode(), 0o755);
        // what is no file stays
        fs::remove_file(p.script("a")).unwrap();
        symlink("/nowhere/a", p.script("a")).unwrap();
        assert!(make(&p, "a", "run").is_err());
        fs::remove_file(p.script("a")).unwrap();
        fs::create_dir(p.script("a")).unwrap();
        assert!(make(&p, "a", "run").is_err());
        assert_eq!(fs::read_dir(&p.initd).unwrap().count(), 1, "left a file");
    }

    // W10
    #[test]
    fn a_script_that_hangs_is_killed() {
        let t = Folder::new();
        let p = places(&t);
        let text = "#!/bin/sh\necho hangs\nsleep 30 &\necho $! >\"$PIDF\"\nwait\n";
        program(&p.script("a"), text);
        for (group, helper_lives) in [(Group::Own, false), (Group::Callers, true)] {
            let start = Instant::now();
            let out = call(&p, "a", "stop", Some(Duration::from_secs(1)), group);
            let took = start.elapsed();
            assert!(
                took >= Duration::from_secs(1) && took < Duration::from_secs(5),
                "{took:?}"
            );
            assert!(!out.ok);
            assert!(out.text.starts_with("hangs\n"), "{}", out.text);
            assert!(
                out.text.ends_with("push-hack-a stop: ended after 1 s\n"),
                "{}",
                out.text
            );
            sleep(Duration::from_millis(200));
            assert_eq!(alive(&p, "a"), Some(helper_lives));
            kill(pid(&p, "a"));
        }
    }

    // Push Manager kills the group of a -suspend that takes too long
    #[test]
    fn the_script_is_in_the_group_that_was_asked_for() {
        let t = Folder::new();
        let p = places(&t);
        program(&p.script("a"), "#!/bin/sh\nps -o pgid= -p $$\necho $$\n");
        let ours = rustix::process::getpgrp().as_raw_nonzero().to_string();
        let ids = |group| {
            let out = call(&p, "a", "stop", None, group);
            let mut ids = out.text.split_whitespace().map(String::from);
            (ids.next().unwrap(), ids.next().unwrap())
        };
        let (group, script) = ids(Group::Own);
        assert_eq!(group, script);
        assert_eq!(ids(Group::Callers).0, ours);
    }

    // W17
    #[test]
    fn output_that_stays_open_is_not_waited_for() {
        let t = Folder::new();
        let p = places(&t);
        let text = "#!/bin/sh\necho one\necho two >&2\nsleep 30 &\necho $! >\"$PIDF\"\nexit 3\n";
        program(&p.script("a"), text);
        let start = Instant::now();
        let out = call_free(&p, "restart");
        assert!(start.elapsed() < Duration::from_secs(5), "waited");
        assert_eq!((out.ok, out.text.as_str()), (false, "one\ntwo\n"));
        assert_eq!(alive(&p, "a"), Some(true));
        kill(pid(&p, "a"));
    }

    #[test]
    fn a_script_gets_the_environment() {
        let t = Folder::new();
        let mut p = places(&t);
        p.env = vec![("PUSH_CATALOG_VERSION", "1.2.3".into())];
        program(&p.script("a"), "#!/bin/sh\necho $PUSH_CATALOG_VERSION\n");
        assert_eq!(call_free(&p, "stop").text, "1.2.3\n");
    }

    #[test]
    fn a_script_that_cannot_run_or_says_too_much() {
        let t = Folder::new();
        let p = places(&t);
        let out = call_free(&p, "stop");
        assert!(!out.ok && out.text.contains("push-hack-a"), "{}", out.text);
        program(&p.script("a"), "#!/bin/sh\nhead -c 1000000 /dev/zero\n");
        let out = call_free(&p, "stop");
        assert!(out.ok && out.text.len() == SAID, "{}", out.text.len());
    }

    #[test]
    fn whom_a_pid_file_names() {
        let t = Folder::new();
        let p = places(&t);
        assert_eq!(alive(&p, "a"), None);
        let mut child = Command::new("true").spawn().unwrap();
        for (text, want) in [
            (std::process::id().to_string(), true),
            ("1\n".into(), true),
            ("".into(), false),
            ("0".into(), false),
            ("-1".into(), false),
            ("x".into(), false),
        ] {
            fs::write(p.pid_file("a"), &text).unwrap();
            assert_eq!(alive(&p, "a"), Some(want), "{text}");
        }
        fs::write(p.pid_file("a"), child.id().to_string()).unwrap();
        #[cfg(target_os = "linux")] // ended, nobody has asked for its end: a zombie
        {
            sleep(Duration::from_millis(300));
            assert!(rustix::process::test_kill_process(Pid::from_child(&child)).is_ok());
            assert_eq!(alive(&p, "a"), Some(false));
        }
        child.wait().unwrap();
        assert_eq!(alive(&p, "a"), Some(false));
        fs::remove_file(p.pid_file("a")).unwrap();
        fs::create_dir(p.pid_file("a")).unwrap();
        assert_eq!(alive(&p, "a"), None);
        fs::remove_dir(p.pid_file("a")).unwrap();
        pipe(&p.pid_file("a"));
        assert_eq!(soon(move || alive(&p, "a")), None);
    }

    #[test]
    fn update_rc_d_that_hangs_is_killed() {
        let start = Instant::now();
        assert!(!runs(Command::new("sleep").arg("10"), LIMIT / 10));
        assert!(start.elapsed() < Duration::from_secs(5), "waited");
        assert!(runs(&mut Command::new("false"), LIMIT));
        assert!(!runs(&mut Command::new("/nowhere/update-rc.d"), LIMIT));
    }

    // else a start of the Push starts the hack twice, and stop ends one
    #[test]
    fn never_two_links_in_one_folder() {
        let t = Folder::new();
        let p = places(&t);
        fs::write(p.script("a"), "").unwrap();
        fs::write(p.script("x-push-hack-a"), "").unwrap();
        let at = |name: &str| p.rc.join(name);
        for n in 2..=5 {
            fs::create_dir(at(&format!("rc{n}.d"))).unwrap();
        }
        symlink(p.script("a"), at("rc2.d/S20push-hack-a")).unwrap();
        symlink("../../initd/push-hack-a", at("rc3.d/S01push-hack-a")).unwrap();
        symlink(p.script("a"), at("rc3.d/S99push-hack-a")).unwrap(); // two already
        symlink("/nowhere", at("rc4.d/S20push-hack-a")).unwrap(); // starts nothing
        let other = at("rc5.d/S20push-hack-x-push-hack-a");
        symlink(p.script("x-push-hack-a"), &other).unwrap();
        for _ in 0..2 {
            link(&p, "a");
            for n in 2..=5 {
                let all = starts(&at(&format!("rc{n}.d")), "a");
                let ours = all.iter().filter_map(|l| fs::canonicalize(l).ok());
                let script = fs::canonicalize(p.script("a")).unwrap();
                assert_eq!(ours.filter(|to| *to == script).count(), 1, "rc{n}: {all:?}");
            }
        }
        assert!(at("rc2.d/S20push-hack-a").exists() && other.exists());
        assert!(!at("rc2.d/S99push-hack-a").exists());
    }

    #[test]
    fn links() {
        let t = Folder::new();
        let p = places(&t);
        link(&p, "a"); // no rc folders
        assert!(!has_link(&p, "a"));
        unlink(&p, "a").unwrap();
        for n in 0..=6 {
            fs::create_dir(p.rc.join(format!("rc{n}.d"))).unwrap();
        }
        link(&p, "a");
        link(&p, "a");
        for n in 0..=6 {
            let at = p.rc.join(format!("rc{n}.d/S99push-hack-a"));
            let want = (2..=5).contains(&n).then(|| p.script("a"));
            assert_eq!(fs::read_link(at).ok(), want);
        }
        assert!(has_link(&p, "a") && !has_link(&p, "b") && !has_link(&p, "-a"));
        let folders: Vec<_> = (0..=6).map(|n| p.rc.join(format!("rc{n}.d"))).collect();
        assert!(synced(&p.rc).into_iter().eq(folders.clone()));
        // update-rc.d takes another number. a link to nowhere is a link too
        symlink("/nowhere", p.rc.join("rc3.d/S20push-hack-b")).unwrap();
        assert!(has_link(&p, "b"));
        symlink("/nowhere", p.rc.join("rc0.d/K01push-hack-a")).unwrap();
        unlink(&p, "a").unwrap();
        assert!(!has_link(&p, "a") && has_link(&p, "b"));
        assert!(synced(&p.rc).into_iter().eq(folders));
        assert!(fs::symlink_metadata(p.rc.join("rc0.d/K01push-hack-a")).is_ok());
        fs::create_dir(p.rc.join("rc2.d/S99push-hack-a")).unwrap();
        assert!(unlink(&p, "a").is_err() && has_link(&p, "a"));
    }

    #[test]
    fn a_hack_whose_name_ends_the_same_is_another_one() {
        let t = Folder::new();
        let p = places(&t);
        fs::create_dir(p.rc.join("rc2.d")).unwrap();
        for name in ["push-hack-a", "x-a"] {
            symlink("/nowhere", p.rc.join(format!("rc2.d/S20{}", service(name)))).unwrap();
        }
        assert!(!has_link(&p, "a"));
        unlink(&p, "a").unwrap();
        assert!(has_link(&p, "push-hack-a") && has_link(&p, "x-a"));
        symlink("/nowhere", p.rc.join("rc2.d/Spush-hack-a")).unwrap();
        assert!(has_link(&p, "a"));
    }
}
