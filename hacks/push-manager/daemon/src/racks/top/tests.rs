use super::*;
use crate::files::steps::tests::with_script;
use crate::tests::go::Folder as Temp;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::Command;

/// `top` with library and tmp in it. Syncs are watched, see `with_script`.
fn open(top: &Path) -> Top {
    let folder = |name: &str| {
        fs::create_dir_all(top.join(name)).unwrap();
        Folder::of(File::open(top.join(name)).unwrap()).unwrap()
    };
    let (library, tmp) = (folder("library"), folder("tmp"));
    let steps = Arc::new(with_script(&tmp, top.into()));
    let owner = library.owner().unwrap();
    let may: May = Arc::new(|| true);
    Top::new(steps, &may, library, owner, &tmp).unwrap()
}

fn write(top: &Top, many: usize, text: &str) {
    let hide = |n| top.hide(&format!("{n}.adg"), format!("{text}{n}").as_bytes());
    let new: Vec<_> = (0..many).map(|n| hide(n).unwrap()).collect();
    top.settle(new.iter()).unwrap();
    for one in new {
        one.place(|_: &[u8], _| true).unwrap();
    }
}

/// Each one, before the first has its place, and never the whole disk.
#[test]
fn only_our_own_files_are_synced() {
    let t = Temp::new();
    let script = r#"[ $1 = after ] || echo "$2 $4 $(ls library | wc -l)" >>seen"#;
    fs::write(t.0.join("on-sync"), script).unwrap();
    let top = open(&t.0);
    for many in [1, 2, GROUP, GROUP + 1] {
        for name in ["library", "seen"].map(|name| t.0.join(name)) {
            let _ = fs::remove_file(&name);
            for old in fs::read_dir(&name).into_iter().flatten() {
                fs::remove_file(old.unwrap().path()).unwrap();
            }
        }
        write(&top, many, "x");
        let mut want: Vec<_> = (0..many)
            .map(|n| fs::metadata(t.0.join(format!("library/{n}.adg"))).unwrap())
            .map(|m| format!("File {} 0", m.ino()))
            .collect();
        let seen = fs::read_to_string(t.0.join("seen")).unwrap();
        let mut seen: Vec<_> = seen.lines().map(String::from).collect();
        want.sort_unstable();
        seen.sort_unstable();
        assert_eq!(seen, want, "{many}");
    }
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

/// What another program wrote and did not sync still waits after we write racks: Live would wait for it.
/// A real `sync` does not leave it, so this test sees the difference.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_keep_what_others_left_waiting_beside_racks() {
    let (away, t) = (Temp::new(), Temp::new());
    let (image, top) = (away.0.join("img"), &t.0);
    sh(&format!(
        "truncate -s 100M {0}; mkfs.ext4 -q {0}; mount -t ext4 -o loop {0} {1}",
        image.display(),
        top.display()
    ));
    let _mounted = Mounted(top.clone());
    fs::write(top.join("on-sync"), "").unwrap();
    let racks = open(top);
    let mut turn = 0;
    let mut waits = |act: &dyn Fn(&str)| {
        turn += 1; // the image keeps the old ones
        let block = format!("theirs {turn:04} ").repeat(1024);
        let _ = fs::remove_file(top.join("theirs"));
        sh("sync");
        fs::write(top.join("theirs"), block.repeat(256)).unwrap();
        act(&format!("ours {turn:04} "));
        let all = fs::read(&image).unwrap();
        let has = |what: &[u8]| all.chunks(4096).any(|now| now.starts_with(what));
        assert!(has(format!("ours {turn:04} ").as_bytes()));
        !has(&block.as_bytes()[..4096])
    };
    let write = |text: &str| write(&racks, 2 * GROUP, text);
    // the kernel writes it too after a while, and for a `sync` in any other container: once more then
    assert!((0..10).any(|_| waits(&write)));
    let and_sync = |text: &str| {
        write(text);
        sh("sync");
    };
    assert!(!waits(&and_sync));
}
