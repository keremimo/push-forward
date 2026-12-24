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
    Steps {
        ours: 0,
        reserve: 0,
        waits: Mutex::default(),
        sync: Box::new(sync),
    }
}

/// Runs `top`/on-sync before and after each sync, with: before or after, what, number of the disk.
/// It fails: the sync does. With a file `top`/drives also the disk of /data is a drive.
pub fn with_script(ours: impl AsFd, top: std::path::PathBuf) -> Steps {
    let ours = match top.join("drives").exists() {
        true => 0,
        false => fstat(ours).unwrap().st_dev,
    };
    Steps {
        ours,
        ..watched(move |on, what| {
            let run = |when: &str| {
                let done = std::process::Command::new("sh")
                    .args(["on-sync", when, &format!("{what:?}")])
                    .arg(fstat(on).unwrap().st_dev.to_string())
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
                    steps.write(name(), &file, &piece).unwrap();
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
    steps.write(name(), &big, &vec![1; 40 * MB]).unwrap();
    let want = [(Sync::Data, 16), (Sync::Data, 32)];
    assert_eq!(std::mem::take(&mut *log.lock().unwrap()), want);
    // 8 MB of the big one wait still: the next needs a sync of all
    let next = new("next");
    let copied = steps.copy(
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
    let e = steps.write(name(), &file, &vec![0; 17 * MB]).unwrap_err();
    assert_eq!(
        (e.status.as_u16(), &*e.text),
        (500, "x: Input/output error")
    );
    let folder = Folder::from(std::os::fd::OwnedFd::from(File::open(&t.0).unwrap()));
    assert!(steps.settle(&folder, Some(&file)).is_err());
    assert!(steps.settle(&folder, None).is_err());
}

/// It fails that request, and no other one.
#[test]
fn a_panic_does_not_stop_the_next_one() {
    let t = Temp::new();
    let steps = watched(|_, _| Ok(()));
    let file = File::create(t.0.join("f")).unwrap();
    let broken = thread::scope(|s| {
        s.spawn(|| steps.step(name(), &file, |_| panic!("test")))
            .join()
    });
    assert!(broken.is_err());
    steps.write(name(), &file, &vec![0; 17 * MB]).unwrap();
    let broken = thread::scope(|s| {
        let all = || {
            let _all = steps.waits.lock().unwrap();
            panic!("test");
        };
        s.spawn(all).join()
    });
    assert!(broken.is_err());
    steps.write(name(), &file, b"x").unwrap();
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
            steps.step(name(), &file, |_| {
                (&file).write_all(&vec![1; 8 * MB]).unwrap();
                panic!("test")
            })
        })
        .join()
    });
    assert!(broken.is_err());
    assert_eq!(*log.lock().unwrap(), []);
    steps.write(name(), &file, b"x").unwrap();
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
    steps.write(name(), &file, &vec![0; 15 * MB]).unwrap();
    assert_eq!(
        steps
            .write(name(), &file, &vec![0; 2 * MB])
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
    let e = steps.write(name(), &file, &vec![0; 70 * MB]).map(|_| ());
    fs::remove_file(&path).unwrap();
    let e = e.unwrap_err();
    assert_eq!(e.status.as_u16(), 507);
    assert_eq!(e.text, "Not enough space: 16 MB must be free, 0 MB are.");
}
