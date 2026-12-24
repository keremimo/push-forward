//! A power cut right after a sync, on ext4 as on the Push. The disk is `disk.py`: it forgets all that no
//! flush has made safe.

use super::*;
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const SIZE: usize = 64 * MB;

fn sh(what: &str) {
    let done = Command::new("sh").args(["-ec", what]).status();
    assert!(done.unwrap().success(), "{what}");
}

struct Disk {
    process: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    device: String,
    at: PathBuf,
}

impl Disk {
    /// Mounted at `at`. The journal is as small as that of the Push.
    fn new(at: &Path) -> Disk {
        let there = |p: String| Path::new(&p).exists();
        let free =
            |n: &usize| there(format!("/dev/nbd{n}")) && !there(format!("/sys/block/nbd{n}/pid"));
        let device = format!("/dev/nbd{}", (0..16).rev().find(free).unwrap());
        let mut process = Command::new("python3")
            .args(["-c", include_str!("disk.py"), &device, &SIZE.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let to = process.stdin.take().unwrap();
        let from = BufReader::new(process.stdout.take().unwrap());
        let mut disk = Disk {
            process,
            to,
            from,
            device,
            at: at.into(),
        };
        assert_eq!(disk.hear(), "ready");
        let (device, at) = (&disk.device, at.display());
        sh(&format!(
            "mkfs.ext4 -q -J size=4 {device}; mkdir -p {at}; mount -t ext4 {device} {at}"
        ));
        disk
    }

    fn hear(&mut self) -> String {
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        line.trim().into()
    }

    /// How many flushes came.
    fn ask(&mut self, what: &str) -> usize {
        writeln!(self.to, "{what}").unwrap();
        self.hear().parse().unwrap()
    }

    /// Mounts what a cut would leave right now, and gives the names in tmp/set that have `data`.
    fn left(&mut self, away: &Path, data: &[u8]) -> Vec<OsString> {
        let (image, at) = (away.join("cut"), away.join("left"));
        self.ask(&format!("cut {}", image.display()));
        let (from, to) = (image.display(), at.display());
        sh(&format!("mkdir -p {to}; mount -t ext4 -o loop {from} {to}"));
        let all = fs::read_dir(at.join("tmp/set"))
            .into_iter()
            .flatten()
            .flatten();
        let good = all.filter(|e| fs::read(e.path()).is_ok_and(|now| now == data));
        let mut good: Vec<_> = good.map(|e| e.file_name()).collect();
        good.sort_unstable();
        sh(&format!("umount {to}"));
        good
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg(&self.at).status();
        let _ = writeln!(self.to, "end");
        let _ = self.process.wait();
    }
}

#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_have_a_whole_group_after_one_sync() {
    let t = Temp::new();
    let mut disk = Disk::new(&t.0.join("data"));
    let tmp = disk.at.join("tmp");
    fs::create_dir(&tmp).unwrap();
    sh("sync");
    let folder = Folder::of(File::open(&tmp).unwrap()).unwrap();
    let number = folder.stat().unwrap().st_dev;
    let steps = Steps::with(number, 0, Arc::new(really));
    assert!(steps.journal);
    // less than a block, a block, more than one part on its way, nothing
    for (turn, len) in [3500, 4096, 100_000, 1, 0].into_iter().enumerate() {
        let data: Vec<_> = (0..len).map(|n| (n * 7 + turn) as u8 | 1).collect();
        let (batch, mut made, mut names) = (steps.batch(), Made::default(), Vec::new());
        let set = tmp.join("set");
        fs::create_dir(&set).unwrap();
        for n in 100..100 + GROUP {
            let file = File::create(set.join(n.to_string())).unwrap();
            // some that nobody has started to write
            match n % 2 {
                0 => steps.write(&batch, name(), &file, &data).unwrap(),
                _ => (&file).write_all(&data).unwrap(),
            }
            made.file(format!("set/{n}"), file.metadata().unwrap().ino());
            names.push(OsString::from(n.to_string()));
            if n == 100 {
                file.sync_all().unwrap(); // the journal has closed its part already
            }
        }
        if turn % 2 == 1 {
            made.folder("set", fs::metadata(&set).unwrap().ino());
        }
        // the disk can forget: else this test sees nothing
        assert!(disk.left(&t.0, &data).len() < GROUP, "{len}");
        let before = disk.ask("count");
        steps.settle(&batch, &folder, New::Each(&made)).unwrap();
        let flushes = disk.ask("count") - before;
        assert_eq!(disk.left(&t.0, &data), names, "{len}");
        // the kernel closes the journal by itself too, every 5 s
        assert!(flushes <= 4, "{len}: {flushes}");
        fs::remove_dir_all(&set).unwrap();
    }
}
