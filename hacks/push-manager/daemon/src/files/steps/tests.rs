use super::*;
use crate::tests::go::Folder as Temp;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::thread;

/// Without the reserve, and `sync` sees each sync.
pub fn watched(
    sync: impl Fn(BorrowedFd, Sync) -> Result<(), Errno> + Send + std::marker::Sync + 'static,
) -> Steps {
    Steps::with(0, 0, Arc::new(sync))
}

/// The same for the disk of /data: `on` is on it.
fn watched_data(
    on: impl AsFd,
    sync: impl Fn(BorrowedFd, Sync) -> Result<(), Errno> + Send + std::marker::Sync + 'static,
) -> Steps {
    Steps::with(fstat(on).unwrap().st_dev, 0, Arc::new(sync))
}

/// Runs `top`/on-sync before and after each sync, with: before or after, what, number of the disk,
/// number of the file or folder.
/// It fails: the sync does. With a file `top`/drives also the disk of /data is a drive.
/// `top`/on-range, if it is there: the same for parts of files, with: before or after, Start or Wait, "",
/// from, length.
pub fn with_script(ours: impl AsFd, top: std::path::PathBuf) -> Steps {
    let ours = match top.join("drives").exists() {
        true => 0,
        false => fstat(ours).unwrap().st_dev,
    };
    Steps {
        ours,
        ..watched(move |on, what| {
            let (script, what_args) = match what {
                Sync::Start(from, len) => ("on-range", format!("Start  {from} {len}")),
                Sync::Wait(from, len) => ("on-range", format!("Wait  {from} {len}")),
                what => {
                    let s = fstat(on).unwrap();
                    ("on-sync", format!("{what:?} {} {}", s.st_dev, s.st_ino))
                }
            };
            if script == "on-range" && !top.join(script).exists() {
                return really(on, what);
            }
            let run = |when: &str| {
                let done = std::process::Command::new("sh")
                    .args([script, when])
                    .args(what_args.split(' '))
                    .current_dir(&top)
                    .status();
                done.unwrap().success().then_some(()).ok_or(Errno::IO)
            };
            run("before")?;
            really(on, what)?;
            run("after")
        })
    }
}

fn name() -> &'static OsStr {
    OsStr::new("x")
}

const MB: usize = 1 << 20;

/// `/small` has 64 MB (scripts/rust-program.sh). None: not in that container.
pub fn small() -> Option<Small> {
    static ONE: Mutex<()> = Mutex::new(());
    let there = fs::metadata("/small").is_ok_and(|m| m.dev() != fs::metadata("/").unwrap().dev());
    there.then(|| Small(ONE.lock().unwrap_or_else(|e| e.into_inner())))
}

/// For one test at a time: some fill it.
pub struct Small(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Small {
    pub fn path(&self) -> &'static std::path::Path {
        std::path::Path::new("/small")
    }
}

#[test]
fn never_more_than_16_mib_wait() {
    let t = Temp::new();
    let written = Arc::new(AtomicU64::new(0));
    let (sees, most) = (written.clone(), Arc::new(AtomicU64::new(0)));
    let kinds = Arc::new(Mutex::new(Vec::new()));
    let (top, seen) = (most.clone(), kinds.clone());
    let steps = watched(move |_, what| {
        top.fetch_max(sees.swap(0, SeqCst), SeqCst);
        seen.lock().unwrap().push(what);
        Ok(())
    });
    thread::scope(|s| {
        for n in 0..4 {
            let (steps, written, t) = (&steps, &written, &t);
            s.spawn(move || {
                let file = File::create(t.0.join(n.to_string())).unwrap();
                for _ in 0..100 {
                    let piece = vec![n as u8; 300_000];
                    // counted before it is there: never too few
                    let before = fs::metadata(t.0.join(n.to_string())).unwrap().len();
                    steps.write(&steps.batch(), name(), &file, &piece).unwrap();
                    let after = fs::metadata(t.0.join(n.to_string())).unwrap().len();
                    written.fetch_add(after - before, SeqCst);
                }
            });
        }
    });
    let syncs = kinds.lock().unwrap().len() as u64;
    assert_eq!(syncs, 4 * 100 * 300_000 / WAITS);
    // a piece can be written and not counted here yet, one for each writer
    assert!(most.load(SeqCst) <= WAITS + 4 * 300_000);
    // one alone for a moment: its file is enough
    assert!(kinds.lock().unwrap().contains(&Sync::Disk));
    for n in 0..4 {
        let data = fs::read(t.0.join(n.to_string())).unwrap();
        assert!(data.len() == 30_000_000 && data.iter().all(|b| *b == n as u8));
    }
}

#[test]
fn a_big_file_is_synced_alone_small_ones_together() {
    let t = Temp::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let steps = watched(move |on, what| {
        let at = fstat(on).unwrap();
        seen.lock().unwrap().push((what, at.st_size as usize / MB));
        Ok(())
    });
    let new = |n: &str| File::create(t.0.join(n)).unwrap();
    let big = new("big");
    steps
        .write(&steps.batch(), name(), &big, &vec![1; 40 * MB])
        .unwrap();
    let want = [(Sync::Data, 16), (Sync::Data, 32)];
    assert_eq!(std::mem::take(&mut *log.lock().unwrap()), want);
    // 8 MB of the big one wait still: the next needs a sync of all
    let next = new("next");
    let copied = steps.copy(
        &steps.batch(),
        name(),
        &File::open(t.0.join("big")).unwrap(),
        &next,
        u64::MAX,
    );
    assert_eq!(copied.unwrap(), 40 << 20);
    let want = [(Sync::Disk, 8), (Sync::Data, 24), (Sync::Data, 40)];
    assert_eq!(std::mem::take(&mut *log.lock().unwrap()), want);
    assert!(fs::read(t.0.join("next")).unwrap() == vec![1; 40 * MB]);
    for _ in 0..4096 {
        steps.one_more(name(), File::open(&t.0).unwrap()).unwrap();
    }
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[test]
fn a_sync_that_fails_is_an_error() {
    let t = Temp::new();
    let steps = watched(|_, _| Err(Errno::IO));
    let file = File::create(t.0.join("f")).unwrap();
    let e = steps
        .write(&steps.batch(), name(), &file, &vec![0; 17 * MB])
        .unwrap_err();
    assert_eq!(
        (e.status.as_u16(), &*e.text),
        (500, "x: Input/output error")
    );
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    assert!(
        steps
            .settle(&steps.batch(), &folder, New::One(&file))
            .is_err()
    );
    assert!(steps.settle(&steps.batch(), &folder, New::All).is_err());
}

/// It fails that request, and no other one.
#[test]
fn a_panic_does_not_stop_the_next_one() {
    let t = Temp::new();
    let steps = watched(|_, _| Ok(()));
    let file = File::create(t.0.join("f")).unwrap();
    let broken = thread::scope(|s| {
        s.spawn(|| steps.step(&steps.batch(), name(), &file, |_| panic!("test")))
            .join()
    });
    assert!(broken.is_err());
    steps
        .write(&steps.batch(), name(), &file, &vec![0; 17 * MB])
        .unwrap();
    let broken = thread::scope(|s| {
        let all = || {
            let _all = steps.waits.lock().unwrap();
            panic!("test");
        };
        s.spawn(all).join()
    });
    assert!(broken.is_err());
    steps.write(&steps.batch(), name(), &file, b"x").unwrap();
    assert_eq!(file.metadata().unwrap().len(), 17 * MB as u64 + 1);
}

/// What came before it was not counted: the next byte syncs, and all of the disk.
#[test]
fn after_a_panic_the_count_is_not_trusted() {
    let t = Temp::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let steps = watched(move |_, what| {
        seen.lock().unwrap().push(what);
        Ok(())
    });
    let file = File::create(t.0.join("f")).unwrap();
    let broken = thread::scope(|s| {
        s.spawn(|| {
            steps.step(&steps.batch(), name(), &file, |_| {
                (&file).write_all(&vec![1; 8 * MB]).unwrap();
                panic!("test")
            })
        })
        .join()
    });
    assert!(broken.is_err());
    assert_eq!(*log.lock().unwrap(), []);
    steps.write(&steps.batch(), name(), &file, b"x").unwrap();
    assert_eq!(*log.lock().unwrap(), [Sync::Disk]);
}

#[test]
fn space_is_kept_free() {
    let t = Temp::new();
    let here = File::open(&t.0).unwrap();
    let mut steps = Steps::new(&here);
    steps.room(&here, 0).unwrap();
    steps.reserve = u64::MAX >> 20 << 20;
    let e = steps.room(&here, 0).unwrap_err();
    assert_eq!(e.status.as_u16(), 507);
    assert!(
        e.text
            .starts_with("Not enough space: 17592186044415 MB must be free, ")
    );
    // seen after 16 MiB too
    let file = File::create(t.0.join("f")).unwrap();
    steps
        .write(&steps.batch(), name(), &file, &vec![0; 15 * MB])
        .unwrap();
    assert_eq!(
        steps
            .write(&steps.batch(), name(), &file, &vec![0; 2 * MB])
            .unwrap_err()
            .status
            .as_u16(),
        507
    );
    let Some(small) = small() else { return };
    // another disk: only its own limit
    let drive = File::open(small.path()).unwrap();
    steps.room(&drive, 0).unwrap();
    assert_eq!(
        steps.room(&drive, 65 << 20).unwrap_err().status.as_u16(),
        507
    );
}

#[test]
fn a_full_disk_is_507() {
    let Some(small) = small() else { return };
    let path = small.path().join(super::super::place::temporary());
    let steps = watched(|_, _| Ok(()));
    let file = File::create(&path).unwrap();
    let e = steps
        .write(&steps.batch(), name(), &file, &vec![0; 70 * MB])
        .map(|_| ());
    fs::remove_file(&path).unwrap();
    let e = e.unwrap_err();
    assert_eq!(e.status.as_u16(), 507);
    assert_eq!(e.text, "Not enough space: 16 MB must be free, 0 MB are.");
}

/// What the disk of /data would see: parts on their way, by file. The size of the files tells the rest.
#[derive(Default)]
struct Seen {
    out: Vec<(u64, u64, u64)>,
    /// Bytes that were waited for.
    there: HashMap<u64, u64>,
    most: u64,
    syncs: Vec<Sync>,
    /// When a sync began: parts on their way.
    late: usize,
}

impl Seen {
    fn see(&mut self, on: BorrowedFd, what: Sync) {
        let file = fstat(on).unwrap().st_ino;
        match what {
            Sync::Start(from, len) => {
                assert!(len > 0 && len <= way::PART);
                self.out.push((file, from, len));
                let now = self.out.iter().map(|p| p.2).sum();
                self.most = self.most.max(now);
            }
            Sync::Wait(from, len) => {
                let at = self.out.iter().position(|p| *p == (file, from, len));
                self.out.remove(at.expect("it was started"));
                *self.there.entry(file).or_default() += len;
            }
            what => {
                self.syncs.push(what);
                self.late += self.out.len();
            }
        }
    }
}

fn data_disk(t: &Temp) -> (Steps, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let sees = seen.clone();
    let steps = watched_data(File::open(&t.0).unwrap(), move |on, what| {
        super::super::lock(&sees).see(on, what);
        Ok(())
    });
    (steps, seen)
}

/// The journal would wait for it, and Live for the journal. Also for what another request writes.
#[test]
fn nothing_of_ours_is_on_its_way_when_a_sync_begins() {
    let t = Temp::new();
    let (steps, seen) = data_disk(&t);
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    let new = |n: &str| File::create(t.0.join(n)).unwrap();
    let there = |file: &File| {
        let number = file.metadata().unwrap().ino();
        let seen = seen.lock().unwrap();
        seen.there.get(&number).copied().unwrap_or(0)
    };
    // another request, in the middle of its file: a part on its way, and a piece that is none yet
    let (other, open) = (steps.batch(), new("other"));
    let data = vec![1; 5 * MB + 7];
    steps.write(&other, name(), &open, &data).unwrap();
    assert_eq!(seen.lock().unwrap().out.len(), 1);
    let batch = steps.batch();
    let small: Vec<_> = (0..50).map(|n| new(&n.to_string())).collect();
    for file in &small {
        steps.write(&batch, name(), file, &[2; 20_000]).unwrap();
        steps.whole(&batch, name(), file).unwrap();
    }
    assert!(seen.lock().unwrap().out.len() > 1);
    steps.settle(&batch, &folder, New::All).unwrap();
    assert!(small.iter().all(|f| there(f) == 20_000));
    assert_eq!(there(&open), data.len() as u64);
    // one file, and it was never said that it is whole
    let one = new("one");
    steps.write(&batch, name(), &one, &data).unwrap();
    steps.settle(&batch, &folder, New::One(&one)).unwrap();
    assert_eq!(there(&one), data.len() as u64);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.syncs, [Sync::Disk, Sync::File]);
    assert_eq!(seen.late, 0);
}

/// Each one, the newest file first, and folders after what is in them. One that is not ours any more: all
/// of the disk.
#[test]
fn new_things_are_synced_one_by_one() {
    let t = Temp::new();
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let steps = watched_data(File::open(&t.0).unwrap(), move |on, what| {
        seen.lock().unwrap().push((what, fstat(on).unwrap().st_ino));
        Ok(())
    });
    let number = |p: &str| fs::symlink_metadata(t.0.join(p)).unwrap().ino();
    let settle = |all: &[(&str, u64)]| {
        let mut made = Made::default();
        for (p, number) in all {
            match t.0.join(p).is_dir() {
                true => made.folder(p, *number),
                false => made.file(p, *number),
            }
        }
        let batch = steps.batch();
        steps.settle(&batch, &folder, New::Each(&made)).unwrap();
        std::mem::take(&mut *log.lock().unwrap())
    };
    fs::create_dir_all(t.0.join("set/in")).unwrap();
    for x in ["x", "y"] {
        fs::write(t.0.join("set/in").join(x), x).unwrap();
    }
    let tree = ["set/in/x", "set/in/y", "set/in", "set"].map(|p| (p, number(p)));
    let want = [1, 0, 2, 3].map(|n| (Sync::File, tree[n].1));
    assert_eq!(settle(&tree), want);
    let all = [(Sync::Disk, number("."))];
    // another file has the name, a link leads there, it is gone
    fs::write(t.0.join("other"), "y").unwrap();
    assert_eq!(settle(&[("set/in/x", number("other"))]), all);
    std::os::unix::fs::symlink("set", t.0.join("link")).unwrap();
    assert_eq!(settle(&[("link/in", number("set/in"))]), all);
    std::os::unix::fs::symlink("other", t.0.join("link2")).unwrap();
    assert_eq!(settle(&[("link2", number("other"))]), all);
    assert_eq!(settle(&[("gone", 1)]), all);
}

/// ext4: the data of each, the newest file first, then only one sync, of the last one. It changed before.
#[test]
fn a_group_needs_one_sync_if_there_is_a_journal() {
    let t = Temp::new();
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let mut steps = watched_data(File::open(&t.0).unwrap(), move |on, what| {
        let s = fstat(on).unwrap();
        let changed = (s.st_ctime, s.st_ctime_nsec);
        seen.lock().unwrap().push((what, s.st_ino, changed));
        Ok(())
    });
    steps.journal = true;
    let about = |p: &str| fs::symlink_metadata(t.0.join(p)).unwrap();
    let settle = |files: &[&str], folders: &[&str]| {
        let mut made = Made::default();
        files.iter().for_each(|p| made.file(p, about(p).ino()));
        folders.iter().for_each(|p| made.folder(p, about(p).ino()));
        let last = about(folders.last().or(files.first()).unwrap());
        thread::sleep(std::time::Duration::from_millis(20));
        let batch = steps.batch();
        steps.settle(&batch, &folder, New::Each(&made)).unwrap();
        let mut seen = std::mem::take(&mut *log.lock().unwrap());
        let end = seen.pop().unwrap();
        assert_eq!((end.0, end.1), (Sync::File, last.ino()));
        assert_ne!(end.2, (last.ctime(), last.ctime_nsec() as _), "no change");
        let now = about(folders.last().or(files.first()).unwrap());
        assert_eq!(
            (now.modified().unwrap(), now.mode()),
            (last.modified().unwrap(), last.mode())
        );
        seen.into_iter()
            .map(|(what, n, _)| (what, n))
            .collect::<Vec<_>>()
    };
    fs::create_dir_all(t.0.join("set/in")).unwrap();
    for (name, text) in [("set/x", "x"), ("set/in/y", "yyy")] {
        fs::write(t.0.join(name), text).unwrap();
    }
    let (x, y) = (about("set/x").ino(), about("set/in/y").ino());
    let want = [(Sync::Wait(0, 3), y), (Sync::Wait(0, 1), x)];
    let files = ["set/x", "set/in/y"];
    assert_eq!(settle(&files, &["set/in", "set"]), want);
    assert_eq!(settle(&files, &[]), want);
    assert_eq!(settle(&[], &["set"]), []);
}

mod power;

/// Big files and small ones, of four requests at once.
#[test]
fn no_sync_between_the_steps_on_data_and_little_on_its_way() {
    let t = Temp::new();
    let (steps, seen) = data_disk(&t);
    thread::scope(|s| {
        for n in 0..6 {
            let (steps, t) = (&steps, &t);
            s.spawn(move || {
                let batch = steps.batch();
                let new = |i: usize| File::create(t.0.join(format!("{n}-{i}"))).unwrap();
                let look = || {
                    let (bytes, open) = steps.way.all();
                    assert!(bytes <= WAITS && open <= 256 + 6, "{bytes} {open}");
                };
                if n % 2 == 0 {
                    let file = new(0);
                    for _ in 0..100 {
                        let piece = vec![n as u8; 300_000];
                        steps.write(&batch, name(), &file, &piece).unwrap();
                        look();
                    }
                    let copy = new(1);
                    let from = File::open(t.0.join(format!("{n}-0"))).unwrap();
                    let n = steps.copy(&batch, name(), &from, &copy, u64::MAX);
                    assert_eq!(n.unwrap(), 30_000_000);
                    look();
                } else {
                    for i in 0..700 {
                        let file = new(i);
                        steps.one_more(name(), File::open(&t.0).unwrap()).unwrap();
                        steps
                            .write(&batch, name(), &file, &[n as u8; 9000])
                            .unwrap();
                        steps.whole(&batch, name(), &file).unwrap();
                        look();
                    }
                }
            });
        }
    });
    let seen = seen.lock().unwrap();
    assert_eq!(seen.syncs, []);
    assert!(seen.most <= WAITS && seen.most > way::PART);
    for n in [0, 2, 4] {
        for i in [0, 1] {
            let data = fs::read(t.0.join(format!("{n}-{i}"))).unwrap();
            assert!(data.len() == 30_000_000 && data.iter().all(|b| *b == n as u8));
        }
    }
}

/// Of one file: before more comes, the part before is there.
#[test]
fn one_file_has_one_part_on_its_way() {
    let t = Temp::new();
    let (steps, seen) = data_disk(&t);
    let file = File::create(t.0.join("f")).unwrap();
    for _ in 0..40 {
        steps
            .write(&steps.batch(), name(), &file, &vec![0; MB])
            .unwrap();
        assert!(seen.lock().unwrap().out.len() <= 1);
    }
    assert_eq!(seen.lock().unwrap().most, 2 * way::PART);
}

/// It comes when another request waits. That one goes on, and the one it belongs to hears of it, though
/// all syncs after it say ok.
#[test]
fn an_error_is_told_to_the_request_it_belongs_to() {
    let t = Temp::new();
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    let bad = File::create(t.0.join("bad")).unwrap();
    let number = bad.metadata().unwrap().ino();
    let steps = watched_data(&bad, move |on, what| match what {
        Sync::Wait(..) if fstat(on).unwrap().st_ino == number => Err(Errno::IO),
        _ => Ok(()),
    });
    let (a, b) = (steps.batch(), steps.batch());
    steps.write(&a, name(), &bad, b"x").unwrap();
    steps.whole(&a, name(), &bad).unwrap();
    a.good().unwrap(); // not known yet
    let good = File::create(t.0.join("good")).unwrap();
    steps.write(&b, name(), &good, b"x").unwrap();
    steps.settle(&b, &folder, New::One(&good)).unwrap();
    let text = |e: Refused| (e.status.as_u16(), e.text);
    let want = (500, "disk: Input/output error".to_string());
    assert_eq!(text(a.good().unwrap_err()), want);
    let mut made = Made::default();
    made.file("bad", number);
    for new in [New::All, New::One(&bad), New::Each(&made)] {
        assert_eq!(text(steps.settle(&a, &folder, new).unwrap_err()), want);
    }
    assert_eq!(text(steps.write(&a, name(), &bad, b"x").unwrap_err()), want);
}

/// So their space is free, and when nobody writes no file stays open.
#[test]
fn files_are_closed_soon() {
    let t = Temp::new();
    let (steps, _) = data_disk(&t);
    let (gone, stays) = (steps.batch(), steps.batch());
    for (batch, n) in [(&gone, "gone"), (&gone, "placed"), (&stays, "stays")] {
        let file = File::create(t.0.join(n)).unwrap();
        steps.write(batch, name(), &file, b"x").unwrap();
        steps.whole(batch, name(), &file).unwrap();
    }
    let half = File::create(t.0.join("half")).unwrap();
    steps.write(&gone, name(), &half, b"x").unwrap();
    assert_eq!(steps.way.all(), (4, 4));
    for n in ["gone", "half", "stays"] {
        fs::remove_file(t.0.join(n)).unwrap();
    }
    gone.forget();
    assert_eq!(steps.way.all(), (2, 2)); // each request only its own
    for _ in 0..100 {
        if steps.way.all() == (0, 0) {
            return;
        }
        thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("still open");
}

#[test]
fn after_a_panic_all_is_still_waited_for() {
    let t = Temp::new();
    let (steps, seen) = data_disk(&t);
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    let (batch, file) = (steps.batch(), File::create(t.0.join("f")).unwrap());
    let broken = thread::scope(|s| {
        let write = || {
            steps.step(&batch, name(), &file, |_| {
                (&file).write_all(&vec![1; 3 * MB]).unwrap();
                panic!("test")
            })
        };
        s.spawn(write).join()
    });
    assert!(broken.is_err());
    steps.write(&batch, name(), &file, b"x").unwrap();
    steps.settle(&batch, &folder, New::All).unwrap();
    let there: u64 = seen.lock().unwrap().there.values().sum();
    assert_eq!(there, 3 * MB as u64 + 1);
}

/// The kernel can say it when it begins to write, and never again.
#[test]
fn an_error_at_the_start_is_told_too() {
    let t = Temp::new();
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    let steps = watched_data(File::open(&t.0).unwrap(), |_, what| match what {
        Sync::Start(..) => Err(Errno::IO),
        _ => Ok(()),
    });
    let file = File::create(t.0.join("f")).unwrap();
    let (small, big) = (steps.batch(), steps.batch());
    steps.write(&small, name(), &file, b"x").unwrap();
    steps.whole(&small, name(), &file).unwrap();
    assert!(small.good().is_err());
    assert!(steps.settle(&small, &folder, New::All).is_err());
    let data = vec![0; 5 * MB];
    assert!(steps.write(&big, name(), &file, &data).is_err());
}

/// To read it back, or when it is a big one: all of this request, and nothing of another.
#[test]
fn a_request_waits_for_its_own() {
    let t = Temp::new();
    let (steps, seen) = data_disk(&t);
    let new = |n: &str| File::create(t.0.join(n)).unwrap();
    let (other, small, big) = (steps.batch(), steps.batch(), steps.batch());
    steps.write(&other, name(), &new("other"), b"x").unwrap();
    for (batch, size) in [(&small, 9), (&big, 5 * MB)] {
        let file = new(&size.to_string());
        steps.write(batch, name(), &file, &vec![0; size]).unwrap();
        steps.whole(batch, name(), &file).unwrap();
    }
    // the part of the big one, its rest, the small one
    assert_eq!(seen.lock().unwrap().out.len(), 3);
    small.good_if_big().unwrap();
    assert_eq!(seen.lock().unwrap().out.len(), 3);
    big.good_if_big().unwrap();
    assert_eq!(seen.lock().unwrap().out.len(), 1);
    let half = new("half");
    steps.write(&small, name(), &half, b"x").unwrap();
    small.written().unwrap(); // also what is not whole
    let seen = seen.lock().unwrap();
    assert_eq!((seen.out.len(), seen.syncs.len()), (0, 0));
    assert_eq!(seen.there.values().sum::<u64>(), 5 * MB as u64 + 10);
    assert_eq!(steps.way.all(), (1, 2)); // `other`, and the empty place of `half`
}

/// A request that wrote to a drive only has nothing to do with a slow disk of /data.
#[test]
fn who_has_nothing_there_does_not_wait() {
    let t = Temp::new();
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    let (hangs, begun) = std::sync::mpsc::channel();
    let (go, waits) = std::sync::mpsc::channel::<()>();
    let waits = Mutex::new(waits);
    let steps = watched_data(File::open(&t.0).unwrap(), move |_, what| {
        if what == Sync::Disk {
            hangs.send(()).unwrap();
            let _ = waits.lock().unwrap().recv();
        }
        Ok(())
    });
    thread::scope(|s| {
        s.spawn(|| steps.settle(&steps.batch(), &folder, New::All).unwrap());
        begun.recv().unwrap();
        let (done, hears) = std::sync::mpsc::channel();
        let batch = steps.batch();
        s.spawn(move || {
            batch.forget();
            batch.written().unwrap();
            done.send(()).unwrap();
        });
        let done = hears.recv_timeout(std::time::Duration::from_secs(5));
        go.send(()).unwrap();
        done.expect("it waited for the disk");
    });
}

/// Writes that and waits, as between two parts of a file.
pub fn write_out(file: &File, len: u64) -> Result<(), Errno> {
    really(file.as_fd(), Sync::Wait(0, len))
}
