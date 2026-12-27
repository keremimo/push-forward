use super::*;
use crate::tests::go::{Folder, until};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::thread::sleep;

// all as root, in a container

fn helper(limit: Duration) -> Run {
    let mut run = Run::helper(limit);
    run.user = Some(User {
        name: "ableton".into(),
        uid: 1000,
        gid: 100,
        home: "/home/ableton".into(),
    });
    run
}

fn sh(run: &Run, text: &str) -> Result<String, RunError> {
    let out = run.go(&["sh".as_ref(), "-c".as_ref(), text.as_ref()])?;
    Ok(String::from_utf8(out).unwrap())
}

/// Other tests run beside us and can hold us up: once in 5 times is enough.
#[track_caller]
fn within(limit: u64, mut f: impl FnMut() -> Duration) {
    let took: Vec<_> = (0..5)
        .map(|_| f())
        .take_while(|took| took.as_millis() >= limit.into())
        .collect();
    assert!(took.len() < 5, "{took:?}");
}

const LONG: Duration = Duration::from_secs(20);

#[test]
fn a_helper_gets_nothing_of_ours() {
    let run = helper(LONG);
    let env = run.go(&["env".as_ref()]).unwrap();
    let env = String::from_utf8(env).unwrap();
    let mut env: Vec<_> = env.lines().collect();
    env.sort();
    let want = [
        "HOME=/home/ableton",
        "LOGNAME=ableton",
        "PATH=/usr/local/bin:/usr/bin:/bin",
        "PUSH_HACK_LIMIT=30",
        "USER=ableton",
    ];
    assert_eq!(env, want);
    let text = sh(
        &run,
        "nice; pwd; readlink /proc/self/fd/0; grep -E '^(Uid|Gid|Groups)' /proc/self/status",
    )
    .unwrap();
    let text = text.replace(['\t', ' '], "");
    assert_eq!(
        text,
        "19\n/\n/dev/null\nUid:1000100010001000\nGid:100100100100\nGroups:\n"
    );
    // no other descriptor
    let open = sh(&run, "ls -l /proc/$$/fd").unwrap();
    // on an emulated processor the programs themselves are open too
    let open = open
        .lines()
        .filter(|l| l.contains(" -> ") && !l.contains(" -> /"));
    assert_eq!(open.count(), 2);
}

#[test]
fn a_helper_can_have_more() {
    let mut run = helper(LONG);
    run.environment = vec![("WINEPREFIX".into(), "/w".into())];
    run.nice = 5;
    assert_eq!(sh(&run, "echo $WINEPREFIX; nice").unwrap(), "/w\n5\n");
    let us = thread::spawn(|| rustix::process::getpriority_process(None).unwrap());
    assert_eq!(
        us.join().unwrap(),
        rustix::process::getpriority_process(None).unwrap()
    );
}

/// Seconds for `sleep` that nobody else has: not another test, not a second run beside this one.
fn long(n: u32) -> String {
    format!("41.{n}{:07}", std::process::id())
}

/// A program with this text in its command line.
fn runs(text: &str) -> bool {
    fs::read_dir("/proc").unwrap().flatten().any(|e| {
        let line = fs::read(e.path().join("cmdline")).unwrap_or_default();
        line.split(|b| *b == 0).any(|word| word == text.as_bytes())
    })
}

#[test]
fn after_the_limit_the_whole_group_goes() {
    let long = long(1);
    within(1500, || {
        let start = Instant::now();
        let e = sh(
            &helper(Duration::from_secs(1)),
            &format!("sleep {long} & sleep {long}"),
        )
        .unwrap_err();
        let took = start.elapsed();
        assert_eq!(e.to_string(), "timeout after 1s");
        until("gone", || !runs(&long));
        took
    });
}

#[test]
fn what_a_helper_leaves_behind_goes_too() {
    let long = long(2);
    within(1000, || {
        let start = Instant::now();
        let out = sh(&helper(LONG), &format!("sleep {long} & echo done")).unwrap();
        let took = start.elapsed();
        assert_eq!(out, "done\n");
        until("gone", || !runs(&long));
        took
    });
}

#[test]
fn stopped_from_another_thread() {
    let mut run = helper(LONG);
    within(200, || {
        run = helper(LONG);
        let stop = run.stop.clone();
        let stopper = thread::spawn(move || {
            until("runs", || runs(&long(3)));
            let start = Instant::now();
            stop.stop();
            start
        });
        let out = sh(&run, &format!("sleep {0} & sleep {0}", long(3)));
        assert!(matches!(out, Err(RunError::Stopped)));
        let took = stopper.join().unwrap().elapsed();
        until("gone", || !runs(&long(3)));
        took
    });
    // and nothing begins any more
    let t = Folder::new();
    fs::set_permissions(&t.0, fs::Permissions::from_mode(0o777)).unwrap();
    let file = t.0.join("ran");
    assert!(matches!(
        sh(&run, &format!("touch {}", file.display())),
        Err(RunError::Stopped)
    ));
    assert!(!file.exists());
}

#[test]
fn a_stop_runs_each_function_once_or_not_at_all() {
    let (stop, all) = (Stop::default(), Arc::new(Mutex::new(Vec::new())));
    let put = |n: i32| {
        let all = all.clone();
        move || all.lock().unwrap().push(n)
    };
    drop(stop.on(put(1)));
    let _two = stop.on(put(2));
    stop.stop();
    stop.stop();
    let _three = stop.on(put(3));
    assert_eq!(*all.lock().unwrap(), [2, 3]);
}

#[test]
fn errors_as_from_go() {
    let run = helper(LONG);
    let Err(RunError::Failed { said, why }) = sh(&run, "echo out; echo ' bad ' >&2; exit 3") else {
        panic!("no error");
    };
    assert_eq!(
        (said.as_slice(), why.as_str()),
        (&b"out\n"[..], "exit status 3: bad")
    );
    let e = sh(&run, "kill -SEGV $$").unwrap_err().to_string();
    assert!(e.starts_with("signal: segmentation fault"), "{e}");
    // 300 bytes, and no letter is cut
    let e = sh(&run, "yes 'ä' | tr -d '\\n' | head -c 100000 >&2; exit 1").unwrap_err();
    assert_eq!(e.to_string(), format!("exit status 1: {}", "ä".repeat(150)));
    let e = sh(
        &run,
        "printf x >&2; yes 'ä' | tr -d '\\n' | head -c 1000 >&2; exit 1",
    )
    .unwrap_err();
    assert_eq!(
        e.to_string(),
        format!("exit status 1: x{}", "ä".repeat(149))
    );
    let e = run.go(&["no-such-program".as_ref()]).unwrap_err();
    assert!(matches!(e, RunError::Start(_)));
    assert_eq!(
        RunError::Late(Duration::from_secs(300)).to_string(),
        "timeout after 5m0s"
    );
}

fn peak() -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// Not a test: counts its own memory, so nothing else may run beside it.
#[test]
#[ignore = "another one starts it"]
fn much_output() {
    sh(&helper(LONG), "true").unwrap();
    let before = peak();
    let e = sh(&helper(LONG), "head -c 17825792 /dev/zero").unwrap_err();
    assert!(matches!(e, RunError::TooMuch), "{e}");
    let more = peak() - before;
    assert!(more < 18 << 10, "{more} KB more");
    assert_eq!(
        sh(&helper(LONG), "head -c 16777216 /dev/zero")
            .unwrap()
            .len(),
        16 << 20
    );
}

fn this_program(test: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test, "--ignored", "--nocapture"]);
    command
}

#[test]
fn much_output_is_an_error() {
    let out = this_program("run::tests::much_output").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

#[test]
fn finds_the_user() {
    let passwd = "root:x:0:0:root:/root:/bin/sh\nabletonx:x:7:7::/:\nableton:x:1000:100::/data:/bin/sh\nbad:x:a:1::/:\n";
    let user = User::read(passwd, "ableton").unwrap();
    assert_eq!(
        (user.uid, user.gid, user.home.as_path()),
        (1000, 100, Path::new("/data"))
    );
    assert_eq!(User::read(passwd, "bad"), None);
    assert_eq!(
        User::find("nobody-here").unwrap_err().to_string(),
        "user: unknown user nobody-here"
    );
}

// ── scripts ────────────────────────────────────────────────────────────────

fn script(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("push3");
    fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn boot(limit: Duration) -> Script {
    Script {
        environment: vec![
            "PATH=/usr/bin:/bin".into(),
            "RUNLEVEL=5".into(),
            "A=b=c".into(),
        ],
        limit,
    }
}

/// Not a test: we are nice 19, SIGINT and SIGQUIT are ignored, few files may be open.
#[test]
#[ignore = "another one starts it"]
fn from_a_bad_place() {
    let dir = PathBuf::from(std::env::var_os("DIR").unwrap());
    let has = "{ nice; umask; pwd; ulimit -n; cat /proc/$$/oom_score_adj; grep SigIgn /proc/$$/status; env | sort; readlink /proc/$$/fd/0; } >$DIR/$1";
    let path = script(&dir, &has.replace("$DIR", dir.to_str().unwrap()));
    let mut number = 0;
    let begin = |n: Pid| {
        number = n.as_raw_pid();
        true
    };
    assert!(
        boot(LONG)
            .go(&[path.as_ref(), "start".as_ref()], Late::Only, begin)
            .unwrap()
    );
    assert!(number > 1);
}

#[test]
fn a_script_gets_what_a_boot_gives() {
    let t = Folder::new();
    let bad = r#"trap "" INT QUIT; umask 077; ulimit -Sn 200; echo 500 >/proc/$$/oom_score_adj; exec nice -n 19 "$@""#;
    let test = this_program("run::tests::from_a_bad_place");
    let out = Command::new("sh")
        .args(["-c", bad, "sh"])
        .arg(test.get_program())
        .args(test.get_args())
        .env("DIR", &t.0)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    let got = fs::read_to_string(t.0.join("start")).unwrap();
    let init = fs::read_to_string("/proc/1/limits").unwrap();
    let files = init
        .lines()
        .find(|l| l.starts_with("Max open files"))
        .unwrap();
    let files = files.split_whitespace().nth(3).unwrap();
    assert_ne!(files, "200");
    let lines: Vec<_> = got.lines().collect();
    assert_eq!(lines[..5], ["0", "0022", "/", files, "0"]);
    let ignored = lines[5].split_whitespace().nth(1).unwrap();
    let ignored = u64::from_str_radix(ignored, 16).unwrap() & !(0b111 << 31); // 32 to 34: C library
    assert_eq!(ignored, 0, "{got}");
    // sh makes these itself
    let own = ["PWD=", "OLDPWD=", "SHLVL=", "_="];
    let env = lines[6..lines.len() - 1].iter();
    let env: Vec<_> = env
        .filter(|l| !own.iter().any(|o| l.starts_with(o)))
        .collect();
    assert_eq!(env, [&"A=b=c", &"PATH=/usr/bin:/bin", &"RUNLEVEL=5"]);
}

#[test]
fn a_script_waits_for_the_yes() {
    let t = Folder::new();
    let path = script(&t.0, &format!("echo $$ >{}/ran", t.0.display()));
    let ran = t.0.join("ran");
    let args: [&OsStr; 2] = [path.as_ref(), "stop".as_ref()];
    let mut number = 0;
    let mut answers = [false, true].into_iter();
    let mut begin = |n: Pid| {
        sleep(Duration::from_millis(100));
        assert!(!ran.exists());
        number = n.as_raw_pid();
        answers.next().unwrap()
    };
    assert!(!boot(LONG).go(&args, Late::Group, &mut begin).unwrap());
    assert!(!ran.exists());
    assert!(boot(LONG).go(&args, Late::Group, &mut begin).unwrap());
    assert_eq!(fs::read_to_string(&ran).unwrap().trim(), number.to_string());
}

#[test]
fn a_script_fails_with_the_end_of_its_text() {
    let t = Folder::new();
    let path = script(&t.0, "yes | head -c 5000; echo; echo why >&2; exit 4");
    let e = boot(LONG)
        .go(&[path.as_ref()], Late::Only, |_| true)
        .unwrap_err();
    let e = e.to_string();
    assert!(
        e.starts_with("exit status 4: ") && e.ends_with("\nwhy"),
        "{e}"
    );
    assert!(e.len() < 2100);
}

#[test]
fn a_child_of_a_script_holds_nobody() {
    let t = Folder::new();
    let path = script(&t.0, &format!("sleep {} & exit 0", long(4)));
    within(1000, || {
        let start = Instant::now();
        assert!(
            boot(LONG)
                .go(&[path.as_ref()], Late::Only, |_| true)
                .unwrap()
        );
        let took = start.elapsed();
        until("it is Live", || runs(&long(4)));
        let kill = Command::new("pkill").args(["-f", &long(4)]).status();
        assert!(kill.unwrap().success());
        took
    });
}

#[test]
fn a_late_script_goes_alone_or_with_its_group() {
    let t = Folder::new();
    for (late, child, stays) in [(Late::Only, long(5), true), (Late::Group, long(6), false)] {
        let path = script(&t.0, &format!("sleep {child} & sleep {child}9"));
        within(1500, || {
            let start = Instant::now();
            let e = boot(Duration::from_secs(1)).go(&[path.as_ref()], late, |_| true);
            let took = start.elapsed();
            assert!(e.unwrap_err().to_string().starts_with("no end after 1 s"));
            until("the script is gone", || !runs(path.to_str().unwrap()));
            if stays {
                assert!(runs(&child));
                let text = format!("sleep {child}");
                let _ = Command::new("pkill").args(["-f", &text]).status();
            }
            until("gone", || !runs(&child));
            took
        });
    }
    assert_eq!(fs::metadata(&t.0).unwrap().uid(), 0); // root, else this shows nothing
}

#[test]
fn reads_limits() {
    let text = "Limit                     Soft Limit           Hard Limit           Units     \n\
                Max cpu time              unlimited            unlimited            seconds   \n\
                Max open files            1024                 4096                 files     \n\
                Max nice priority         0                    0                    \n";
    let some = |current, maximum| Rlimit { current, maximum };
    let want = [
        (Resource::Cpu, some(None, None)),
        (Resource::Nofile, some(Some(1024), Some(4096))),
        (Resource::Nice, some(Some(0), Some(0))),
    ];
    assert_eq!(limits(text), want);
    assert_eq!(
        limits(&fs::read_to_string("/proc/1/limits").unwrap()).len(),
        16
    );
}

#[test]
fn a_script_that_dies_at_the_gate_leaves_nothing() {
    let t = Folder::new();
    let path = script(&t.0, "exit 0");
    // a child of another test can hold the gate open for a moment: then it is `Failed`, try again
    let at_the_gate = (0..20).any(|_| {
        let mut number = 0;
        let e = boot(LONG).go(&[path.as_ref()], Late::Only, |n| {
            number = n.as_raw_pid();
            kill_process(n, Signal::KILL).unwrap();
            let process = pidfd_open(n, PidfdFlags::empty()).unwrap();
            ends(&process, LONG).unwrap()
        });
        // also no dead one that nobody has waited for
        until("gone", || !Path::new(&format!("/proc/{number}")).exists());
        matches!(e.unwrap_err(), RunError::Start(_))
    });
    assert!(at_the_gate);
}

/// signals that come one after the other: the limit still ends, and is never asked for as a whole again
#[test]
fn signals_do_not_start_a_limit_again() {
    let (start, mut asked) = (Instant::now(), Vec::new());
    let done = limited(Duration::from_millis(300), |left| {
        asked.push(left);
        if left.is_zero() || asked.len() == 50 {
            return Ok(asked.len());
        }
        sleep(left.min(Duration::from_millis(100)));
        Err(Errno::INTR)
    });
    assert!(done.is_ok_and(|calls| calls < 10), "{asked:?}");
    assert!(asked.windows(2).all(|two| two[1] < two[0]), "{asked:?}");
    assert!(start.elapsed() < Duration::from_secs(2));
    // another error is told at once
    let bad = limited(Duration::from_secs(9), |_| Err::<(), _>(Errno::BADF));
    assert_eq!(bad, Err(Errno::BADF));
}
