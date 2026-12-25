use super::*;
use crate::tests::go::Folder as Temp;
use std::os::unix::fs::{PermissionsExt, chown, symlink};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn sample(on: u8) -> Vec<u8> {
    let after = [4, 0, 0, 0, on, b'x', b'y', b'z'];
    [b"head-bytes", MARKER, &after].concat()
}

/// The two blocks of Live 12.4.17: the list of fields (AreSystemPathsEnabled first), and the values.
fn live_124(on: u8) -> Vec<u8> {
    let name = |s: &str| -> Vec<u8> {
        let mut b = vec![s.len() as u8, 0, 0, 0];
        b.extend(s.bytes().flat_map(|c| [c, 0]));
        b
    };
    [
        b"head",
        MARKER,
        &[3, 0, 0, 0],
        &name("AreSystemPathsEnabled"),
        &[0, 0x0e],
        b"RemoteableBool",
        &name("IsCustomPathEnabled"),
        b"mid-bytes",
        MARKER,
        &[3, 0, 0, 0, on, 0, 0, 0, 0, 0, 0, 0x15],
        b"TempoFollowerPrefData",
    ]
    .concat()
}

#[test]
fn vst3_flag() {
    for on in [0, 1] {
        assert_eq!(flag(&sample(on)).unwrap().1, on == 1);
        let data = live_124(on);
        let (at, got) = flag(&data).unwrap();
        assert_eq!((got, data[at]), (on == 1, on));
    }
    assert_eq!(with_flag(&live_124(0), true), Ok(live_124(1)));
}

#[test]
fn vst3_flag_live124_wrong_first_field() {
    let mut data = live_124(0);
    let at = data.windows(6).position(|w| w == b"A\0r\0e\0").unwrap();
    data[at] = b'X';
    assert_eq!(flag(&data), Err(No::Layout));
    let no_list = [MARKER, &[3, 0, 0, 0, 1]].concat();
    assert_eq!(flag(&no_list), Err(No::Layout));
}

#[test]
fn vst3_flag_bad_layout() {
    let after = |more: &[u8]| [MARKER, more].concat();
    for data in [
        b"nothing here".to_vec(),
        after(&[5, 0, 0, 0, 1]),
        after(&[4, 0, 0, 0, 7]),
        after(&[4, 0, 0, 0]),
        after(&[]),
        Vec::new(),
    ] {
        assert_eq!(flag(&data), Err(No::Layout), "{data:?}");
    }
}

#[test]
fn vst3_last_marker_wins() {
    let data = [sample(1), sample(0)].concat();
    assert!(!flag(&data).unwrap().1);
    let new = with_flag(&data, true).unwrap();
    assert_eq!(new, [sample(1), sample(1)].concat());
}

#[test]
fn vst3_first_byte_alone_is_no_marker() {
    let other = [&MARKER[..1], &[7; 40]].concat();
    let data = [&other, &live_124(1)[..], &other].concat();
    assert_eq!(flag(&data).map(|(_, on)| on), Ok(true));
}

#[test]
fn vst3_with_flag_changes_one_byte() {
    let data = sample(0);
    let new = with_flag(&data, true).unwrap();
    assert_eq!(data.len(), new.len());
    let changed = data.iter().zip(&new).filter(|(a, b)| a != b).count();
    assert_eq!(changed, 1);
}

#[test]
fn live_version_order() {
    let order = [
        "Live 12.3.1",
        "Live 12.4b7",
        "Live 12.4b17",
        "Live 12.4.5b1",
        "Live 12.4.5b11",
        "Live 12.4.15b7",
        "Live 12.4.25b1",
        "Live 12.4.25",
        "Live 13.0b1",
    ];
    for pair in order.windows(2) {
        assert!(
            version(pair[0]).unwrap() < version(pair[1]).unwrap(),
            "{pair:?}"
        );
    }
    for bad in [
        "Live",
        "Live x",
        "Crash",
        "Live 12",
        "Live 12.4.5b",
        "Live 12.4.5.6",
        "Live 12.",
        "Live 12.4 ",
        "Live 12.+4",
        "live 12.4",
    ] {
        assert_eq!(version(bad), None, "{bad}");
    }
}

/// Made-up settings, with a file for each Live.
fn made(t: &Temp, all: &[(&str, u8)]) -> Prefs {
    let configs = t.0.join("configs");
    fs::create_dir_all(&configs).unwrap();
    for (name, on) in all {
        fs::create_dir(configs.join(name)).unwrap();
        fs::write(configs.join(name).join(NAME), sample(*on)).unwrap();
    }
    Prefs::new(&configs, &t.0.join("backup/Preferences.cfg.bak"))
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

const LIVE: &str = "Live 12.4.25b1";

#[test]
fn vst3_prefs_path_highest_version() {
    let t = Temp::new();
    let prefs = made(
        &t,
        &[("Live 12.4.5b11", 0), (LIVE, 1), ("Live 12.4.15b7", 0)],
    );
    let found = prefs.find().unwrap();
    assert_eq!(found.path, prefs.configs.join(LIVE).join(NAME));
    // a newer one without the file, and one that is a link
    fs::create_dir(prefs.configs.join("Live 13.0")).unwrap();
    symlink(prefs.configs.join(LIVE), prefs.configs.join("Live 14.0")).unwrap();
    assert_eq!(prefs.find().unwrap().path, found.path);
    assert_eq!(made(&Temp::new(), &[]).find().err(), Some(No::File));
}

/// F45. Root must not follow what user ableton puts there.
#[test]
fn follows_no_link_and_opens_no_pipe() {
    let t = Temp::new();
    let prefs = made(&t, &[(LIVE, 0)]);
    let (file, other) = (prefs.find().unwrap().path, t.0.join("other"));
    fs::rename(&file, &other).unwrap();
    symlink(&other, &file).unwrap();
    assert!(matches!(prefs.prepare(true), Err(No::Else(_))));
    assert!(matches!(prefs.change(true, later()), Err(No::Else(_))));
    assert_eq!(fs::read(&other).unwrap(), sample(0));
    fs::remove_file(&file).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&file).status();
    assert!(made.unwrap().success());
    assert!(matches!(prefs.prepare(true), Err(No::Else(_)))); // and does not hang
    assert!(!prefs.backup.exists());
}

/// Both files must live through a power cut: data on the disk before the name.
#[test]
fn prefs_are_synced() {
    let t = Temp::new();
    let mut prefs = made(&t, &[(LIVE, 0)]);
    let file = prefs.find().unwrap().path;
    chown(&file, Some(1000), Some(100)).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    fs::create_dir(prefs.backup.parent().unwrap()).unwrap();
    fs::write(&prefs.backup, sample(1)).unwrap();
    let steps = Arc::new(Mutex::new(Vec::new()));
    let (say, both) = (steps.clone(), [file.clone(), prefs.backup.clone()]);
    prefs.before = Some(Box::new(move |step, name| {
        say.lock().unwrap().push((name == NAME, step));
        // at each moment both are whole
        for path in &both {
            let data = fs::read(path).unwrap();
            assert!(data == sample(0) || data == sample(1), "{step:?}");
        }
        Ok(())
    }));
    prefs.change(true, later()).unwrap();
    let all = [Step::Write, Step::Sync, Step::Rename, Step::SyncFolder];
    let want: Vec<_> = [false, true]
        .into_iter()
        .flat_map(|which| all.map(|step| (which, step)))
        .collect();
    assert_eq!(*steps.lock().unwrap(), want);
    assert_eq!(fs::read(&file).unwrap(), sample(1));
    assert_eq!(fs::read(&prefs.backup).unwrap(), sample(0));
    let about = fs::metadata(&file).unwrap();
    assert_eq!(
        (about.uid(), about.gid(), about.mode() & 0o777),
        (1000, 100, 0o640)
    );
}

/// A step that fails: the old file stays, and nothing is left behind.
#[test]
fn a_step_that_fails_changes_nothing() {
    for bad in [Step::Write, Step::Sync, Step::Rename, Step::SyncFolder] {
        let t = Temp::new();
        let mut prefs = made(&t, &[(LIVE, 0)]);
        let file = prefs.find().unwrap().path;
        prefs.before = Some(Box::new(move |step, name| {
            let fails = step == bad && name == NAME;
            if fails {
                Err(io::Error::other("made up"))
            } else {
                Ok(())
            }
        }));
        let late = bad == Step::SyncFolder; // it is in its place already
        assert_eq!(prefs.change(true, later()).is_ok(), late, "{bad:?}");
        assert_eq!(fs::read(&file).unwrap(), sample(late.into()));
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }
}

/// Not what we wrote: the old content goes back.
#[test]
fn checks_what_it_wrote() {
    let t = Temp::new();
    let mut prefs = made(&t, &[(LIVE, 0)]);
    let file = prefs.find().unwrap().path;
    let (path, first) = (file.clone(), Mutex::new(true));
    prefs.before = Some(Box::new(move |step, name| {
        if step == Step::SyncFolder && name == NAME && std::mem::take(&mut *first.lock().unwrap()) {
            fs::write(&path, "bad disk")?;
        }
        Ok(())
    }));
    let e = prefs.change(true, later()).unwrap_err();
    assert_eq!(e.to_string(), "flag check after write failed");
    assert_eq!(fs::read(&file).unwrap(), sample(0));
}

/// A file whose switch cannot be read never replaces a good backup.
#[test]
fn backup_only_of_good_file() {
    let t = Temp::new();
    let prefs = made(&t, &[(LIVE, 0)]);
    fs::create_dir(prefs.backup.parent().unwrap()).unwrap();
    fs::write(&prefs.backup, sample(1)).unwrap();
    fs::write(prefs.find().unwrap().path, "bad").unwrap();
    assert_eq!(prefs.prepare(true), Err(No::Layout));
    assert_eq!(fs::read(&prefs.backup).unwrap(), sample(1));
}

#[test]
fn no_change_when_the_time_is_over() {
    let t = Temp::new();
    let prefs = made(&t, &[(LIVE, 0)]);
    let e = prefs.change(true, Instant::now()).unwrap_err();
    assert_eq!(e.to_string(), "there was not enough time");
    assert_eq!(fs::read(prefs.find().unwrap().path).unwrap(), sample(0));
}

/// What a cut left goes, and nothing else.
#[test]
fn tidy_takes_only_our_new_files() {
    let t = Temp::new();
    let prefs = made(&t, &[(LIVE, 0)]);
    prefs.tidy(); // no backup yet
    let folder = prefs.find().unwrap().path.parent().unwrap().to_owned();
    let backup = prefs.backup.parent().unwrap().to_owned();
    fs::create_dir(&backup).unwrap();
    for folder in [&folder, &backup] {
        fs::write(folder.join(temporary()), "half").unwrap();
        fs::create_dir(folder.join(temporary())).unwrap();
        let mut longer = temporary();
        longer.push("x");
        fs::write(folder.join(longer), "of the user").unwrap();
    }
    let count = |folder: &Path| fs::read_dir(folder).unwrap().count();
    assert_eq!((count(&folder), count(&backup)), (4, 3));
    prefs.tidy();
    assert_eq!((count(&folder), count(&backup)), (3, 2));
    assert_eq!(fs::read(folder.join(NAME)).unwrap(), sample(0));
}
