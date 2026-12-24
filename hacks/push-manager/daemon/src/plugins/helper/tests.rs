use super::super::job::run;
use super::super::job::tests::{Bench, PRESET1, as_me};
use super::super::state::Pack;
use super::super::store::tests::shop::{ONE, SURGE, Shop, VITAL, tree, want_err};
use super::*;
use crate::files::steps::tests::with_script;
use crate::tests::go::until;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

impl Bench {
    /// `f` with a job that works.
    #[track_caller]
    fn work(&self, f: impl FnOnce(&mut Work)) {
        let done = run(self.order(&Stop::default()), None, |work| {
            f(work);
            Ok(())
        });
        done.unwrap();
    }
}

#[test]
fn convert_asks_helper() {
    let mut sh = Bench::new();
    let digest = "ab".repeat(32);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (says, asked) = (digest.clone(), calls.clone());
    sh.helps = Arc::new(move |args| {
        let args: Vec<String> = args.iter().map(|a| a.to_str().unwrap().into()).collect();
        asked.lock().unwrap().push(args.clone());
        if args[0] == "digests" {
            let said = format!(r#"{{"digests": {{"{says}": "/x", "junk": "/y"}}}}"#);
            return Some(Ok(said.into()));
        }
        let known = args.last().unwrap().strip_prefix("--known=").unwrap();
        assert_eq!(fs::read_to_string(known).unwrap(), format!("{says}\n"));
        let out = &args[2];
        let said = format!(
            r#"{{"made": [{{"file": "{out}/{VITAL}/a", "class_id": "{VITAL}"}},
                {{"file": "{out}/{VITAL}/b", "class_id": "{VITAL}"}}], "same": 3,
                "same_ids": {{"{VITAL}": 1, "{SURGE}": 2}}, "known": {{"{SURGE}": ["{says}", "no"]}},
                "bad": [{{"file": "x", "why": "y"}}]}}"#
        );
        Some(Ok(said.into()))
    });
    sh.work(|work| {
        let out = work.job.path(&work.job.work, "out");
        let have = work.digests().unwrap();
        let done = work.convert("/src".as_ref(), "a/**", &out, &have);
        let vital = Converted {
            dir: out.join(VITAL),
            files: 2,
            same: 1,
            ..Converted::default()
        };
        let surge = Converted {
            same: 2,
            shares: vec!["/x".into()],
            ..Converted::default()
        };
        let unread = Converted {
            bad: 1,
            ..Converted::default()
        };
        let want = [
            (VITAL.into(), vital),
            (SURGE.into(), surge),
            (String::new(), unread),
        ];
        assert_eq!(done.unwrap(), (want.into(), vec!["x".into()]));
        assert_eq!(tree(&work.job.dir), ["work"]);
        let calls = calls.lock().unwrap();
        let library = sh.top.join("library");
        assert_eq!(calls[0], ["digests", library.to_str().unwrap()]);
        let out = out.to_str().unwrap();
        assert_eq!(calls[1][..4], ["convert", "/src", out, "--glob=a/**"]);
    });
}

#[test]
fn convert_trusts_nobody() {
    let mut sh = Bench::new();
    for bad in [
        "x".into(),
        format!(r#"{{"made": [{{"file": "/etc/a", "class_id": "{VITAL}"}}]}}"#),
        r#"{"made": [{"file": "/etc/a", "class_id": "../.."}]}"#.into(),
        r#"{"same_ids": {"x": 1}}"#.into(),
        r#"{"bad": {}}"#.into(),
    ] {
        sh.helps = Arc::new(move |_| Some(Ok(bad.clone().into_bytes())));
        sh.work(|work| {
            let out = work.job.path(&work.job.work, "out");
            let done = work.convert("/src".as_ref(), "", &out, &HashMap::new());
            want_err(done, "bad helper output: ");
            assert_eq!(tree(&work.job.dir), ["work"]);
        });
    }
}

#[test]
fn try_deletes_bad() {
    let mut sh = Bench::new();
    let keep = sh.put(sh.dir("tmp/keep"), "x");
    let says = Arc::new(Mutex::new(
        r#"{"ok": 2, "bad": [{"file": "B.vstpreset", "why": "crash"}]}"#,
    ));
    let (said, calls) = (says.clone(), Arc::new(AtomicUsize::new(0)));
    let count = calls.clone();
    sh.helps = Arc::new(move |args| {
        assert_eq!(args[..3], ["try", "/b.vst3", VITAL]);
        count.fetch_add(1, Ordering::Relaxed);
        Some(Ok((*said.lock().unwrap()).into()))
    });
    sh.work(|work| {
        let files = ["A.vstpreset", "B.vstpreset", "C.vstpreset"];
        let dir = sh.files(&work.job, &files.map(|name| (name, "x")));
        let mut c = Converted {
            dir: dir.clone(),
            files: 3,
            bad: 1,
            ..Converted::default()
        };
        work.try_in("/b.vst3".as_ref(), VITAL, &mut c).unwrap();
        assert_eq!((c.files, c.bad), (2, 2));
        assert_eq!(tree(&dir), [files[0], files[2]]);
        *says.lock().unwrap() = r#"{"bad": [{"file": "../../../keep"}]}"#;
        let done = work.try_in("/b.vst3".as_ref(), VITAL, &mut c);
        want_err(done, "bad helper output: ");
        assert!(keep.exists());
        // no files: the plugin is not started
        let mut same = Converted {
            same: 2,
            ..Converted::default()
        };
        work.try_in("/b.vst3".as_ref(), VITAL, &mut same).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    });
}

#[test]
fn same_content_skipped() {
    let sh = Bench::new();
    let from = sh.top.join("in");
    sh.put(from.join("One.vital"), PRESET1);
    let convert = |work: &mut Work| {
        let have = work.digests().unwrap();
        let out = work.job.path(&work.job.work, "out");
        let (mut all, _) = work.convert(&from, "", &out, &have).unwrap();
        assert_eq!(all.len(), 1);
        all.remove(VITAL).unwrap()
    };
    let add = |work: &mut Work, same: u64, c: &Converted| -> Pack {
        let mine = Pack {
            plugin: "Vital".into(),
            class_id: VITAL.into(),
            name: "Mine".into(),
            source: "user".into(),
            same,
            ..Pack::default()
        };
        let (p, undo) = sh.add_pack(&work.job, mine, &c.dir).unwrap();
        work.undos.push(undo);
        p
    };
    sh.work(|work| {
        let c = convert(work);
        assert_eq!((c.files, c.same), (1, 0));
        let first = add(work, 0, &c);
        sh.want_presets(&["Vital", "Vital/Mine", "Vital/Mine/Bass - One.vstpreset"]);
        // anywhere in the User Library, any name
        let moved = sh.top.join("library/x.vstpreset");
        fs::rename(sh.preset("Vital/Mine").join(ONE), &moved).unwrap();
        let c = convert(work);
        let want = Converted {
            same: 1,
            shares: vec![moved.to_str().unwrap().into()],
            ..Converted::default()
        };
        assert_eq!(c, want);
        assert_eq!(add(work, 1, &c), first);
    });
}

fn python(sh: &Bench, stop: &Stop) -> Python {
    let mut run = Run::helper(Duration::from_secs(60));
    (run.user, run.stop) = (Some(as_me()), stop.clone());
    let dir = sh.dir("");
    Python { dir, run }
}

#[test]
fn helper_error() {
    let sh = Bench::new();
    let python = python(&sh, &Stop::default());
    let e = python.run(&["scan".as_ref(), "/no/such/folder".as_ref()]);
    assert_eq!(e.unwrap_err(), "There is no folder /no/such/folder.");
    // plugin_info.py is beside it: the plugin fails, not the import
    let file = sh.put(sh.top.join("t/a.vstpreset"), "x");
    let dir = file.parent().unwrap().as_ref();
    let args = ["try".as_ref(), "/no.vst3".as_ref(), VITAL.as_ref(), dir];
    let e = python.run(&args).unwrap_err();
    assert!(
        e.contains("did not load") && !e.contains("plugin_info"),
        "{e}"
    );
}

/// Our scripts, as `end_left_over` looks for them.
fn runs(sh: &Bench) -> usize {
    let script = sh.dir("helper").join(PLUGIN_JOB);
    left_over(&[script.as_os_str().as_bytes().to_vec()]).len()
}

/// A real helper in the middle of its work is gone at once.
#[test]
fn stop_ends_the_helper() {
    let sh = Bench::new();
    let (fifo, out) = (sh.top.join("fifo"), sh.top.join("out"));
    let made = Command::new("mkfifo").arg(&fifo).status(); // nobody writes
    assert!(made.unwrap().success());
    let stop = Stop::default();
    let python = python(&sh, &stop);
    let helper = thread::spawn(move || {
        let done = python.run(&["unpack".as_ref(), fifo.as_ref(), out.as_ref()]);
        (done, Instant::now())
    });
    until("it runs", || runs(&sh) == 1);
    thread::sleep(Duration::from_millis(200));
    assert!(!helper.is_finished());
    let start = Instant::now();
    stop.stop();
    let (done, end) = helper.join().unwrap();
    assert_eq!(done.unwrap_err(), "stopped");
    assert!(end - start < Duration::from_secs(1));
    assert_eq!(runs(&sh), 0);
}

/// Of a Push Manager that died, in a group of its own. Another program stays, also our script without
/// the limit, which is no helper.
#[test]
fn left_over_helpers_end() {
    let sh = Bench::new();
    let sleeps = "import time; time.sleep(60)";
    let script = sh.put(sh.dir("helper").join(PLUGIN_JOB), sleeps);
    let other = sh.put(sh.top.join("other.py"), sleeps);
    let start = |script: &Path, limit: bool| {
        let mut command = Command::new("python3");
        command.arg("-I").arg(script).process_group(0).env_clear();
        if limit {
            command.env("PUSH_HACK_LIMIT", "60");
        }
        command.env("PATH", "/usr/bin:/bin").spawn().unwrap()
    };
    let mut left = start(&script, true);
    let mut stay = [start(&other, true), start(&script, false)];
    until("it runs", || runs(&sh) == 1);
    let began = Instant::now();
    end_left_over(&sh.paths());
    assert!(began.elapsed() < Duration::from_secs(1));
    assert_eq!(runs(&sh), 0);
    assert!(!left.wait().unwrap().success());
    for child in &mut stay {
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// It loaded a Windows plugin: the rest of its group can be Wine, and Live uses that.
#[test]
fn left_over_with_wine_ends_alone() {
    let sh = Bench::new();
    let sleeps = "import subprocess, time\nsubprocess.Popen(['sleep', '61.5'])\ntime.sleep(60)";
    let script = sh.put(sh.dir("helper").join(PLUGIN_JOB), sleeps);
    let mut left = Command::new("python3")
        .arg("-I")
        .arg(script)
        .process_group(0)
        .env("PUSH_HACK_LIMIT", "60")
        .env(JOB, "job-left")
        .spawn()
        .unwrap();
    let sleeper = || {
        let done = Command::new("pgrep").args(["-f", "^sleep 61.5"]).output();
        String::from_utf8(done.unwrap().stdout).unwrap()
    };
    until("it runs", || !sleeper().is_empty());
    end_left_over(&sh.paths());
    assert!(!left.wait().unwrap().success());
    let number = sleeper();
    assert!(!number.is_empty());
    let _ = Command::new("kill").arg(number.trim()).status();
}

fn sh(what: &str) {
    let done = Command::new("sh").args(["-ec", what]).status();
    assert!(done.unwrap().success(), "{what}");
}

struct Mounted(PathBuf);

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg("-ld").arg(&self.0).status();
    }
}

/// What another program wrote and did not sync still waits after we unpack and install: Live would wait
/// for it. A real `sync` does not leave it, so this test sees the difference.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_keep_what_others_left_waiting() {
    let mut shop = Shop::new();
    let away = crate::tests::go::Folder::new();
    let (image, top) = (away.0.join("img"), shop.top.clone());
    sh(&format!(
        "cd {}; truncate -s 200M img; mkfs.ext4 -q img; mount -t ext4 -o loop img {}
        mkdir -p A.vst3/more; head -c 20000000 /dev/urandom >A.vst3/big
        for i in $(seq 100); do echo $i >A.vst3/more/$i; done; tar -czf a.tgz A.vst3",
        away.0.display(),
        top.display()
    ));
    let _mounted = Mounted(top.clone());
    for name in ["vst3", "library", "p/tmp"] {
        fs::create_dir_all(top.join(name)).unwrap();
    }
    fs::write(top.join("on-sync"), "").unwrap();
    let on = fs::File::open(&top).unwrap();
    shop.open_with(Arc::new(with_script(on, top.clone())));
    let mut run = Run::helper(Duration::from_secs(60));
    run.user = Some(as_me());
    let dir = shop.dir("");
    let python = Python { dir, run };
    let archive = away.0.join("a.tgz");
    let out = top.join("p/tmp/out");
    let unpack = || {
        let _ = fs::remove_dir_all(&out);
        let args = ["unpack".as_ref(), archive.as_ref(), out.as_ref()];
        python.run(&args).unwrap();
    };
    let install = || {
        let job = shop.new_job();
        let new = shop.vital("1", &[("A.vst3", "")]);
        let undo = shop.place(&job, new, &[out.join("A.vst3")]).unwrap();
        undo.run().unwrap();
        shop.drop_folder(&job.dir);
    };
    let presets = || {
        let names: Vec<_> = (0..100).map(|i| i.to_string()).collect();
        let names: Vec<_> = names.iter().map(|n| &n[..]).collect();
        shop.add("Vital", "Many", &names);
    };
    let sync = || sh("sync");
    let mut turn = 0;
    let mut waits = |act: &dyn Fn()| {
        turn += 1; // the image keeps the old ones
        let block = format!("theirs {turn:04} ").repeat(1024);
        let _ = fs::remove_file(top.join("theirs"));
        sh("sync");
        fs::write(top.join("theirs"), block.repeat(256)).unwrap();
        act();
        let all = fs::read(&image).unwrap();
        !all.chunks(4096).any(|now| now == &block.as_bytes()[..4096])
    };
    let acts: [(&str, &dyn Fn(), bool); 4] = [
        ("unpack", &unpack, true),
        ("install", &install, true),
        ("presets", &presets, true),
        ("sync", &sync, false),
    ];
    for (what, act, want) in acts {
        // the kernel writes it too after a while, and for a `sync` in any other container: once more then
        let tries = if want { 10 } else { 1 };
        assert_eq!((0..tries).any(|_| waits(act)), want, "{what}");
    }
}
