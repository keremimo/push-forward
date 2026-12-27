//! A stick that is pulled out: the image of a mounted drive is copied as it is on the disk, and read
//! like a new drive. Run: make test-rust (Docker)

use super::*;
use std::collections::BTreeMap;
use std::sync::MutexGuard;

/// One at a time: loop devices are few.
static ONE: Mutex<()> = Mutex::new(());

const SIZE: u64 = 16 << 20;

fn run(what: &str) {
    let done = Command::new("sh").args(["-ec", what]).output().unwrap();
    assert!(
        done.status.success(),
        "{what}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
}

/// An empty FAT16 disk: its first sector, and two tables. The container has no mkfs.vfat.
fn fat(image: &Path) {
    let mut first = vec![0; 512];
    let mut put = |at: usize, data: &[u8]| first[at..at + data.len()].copy_from_slice(data);
    put(0, b"\xeb\x3c\x90MSDOS5.0");
    // 512 bytes, 4 in a cluster, 1 before the tables, 2 tables, 512 names, 32768 sectors
    put(
        11,
        &[0, 2, 4, 1, 0, 2, 0, 2, 0, 0x80, 0xf8, 32, 0, 32, 0, 64],
    );
    put(36, b"\x80\0\x29\x01\x02\x03\x04TEST       FAT16   ");
    put(510, &[0x55, 0xaa]);
    let mut all = vec![0; (1 + 2 * 32) * 512];
    all[..512].copy_from_slice(&first);
    for table in [1, 33] {
        all[table * 512..][..4].copy_from_slice(&[0xf8, 0xff, 0xff, 0xff]);
    }
    fs::write(image, all).unwrap();
}

struct Drive {
    p: Push,
    kind: &'static str,
    _one: MutexGuard<'static, ()>,
}

impl Drop for Drive {
    fn drop(&mut self) {
        let at = self.p.at("media/stick");
        let _ = Command::new("umount").arg("-d").arg(at).status();
    }
}

type Tree = BTreeMap<String, String>;

/// Each path with its text, or what is wrong with it.
fn tree(top: &Path) -> Tree {
    let mut all = Tree::new();
    let mut folders = vec![top.to_owned()];
    while let Some(folder) = folders.pop() {
        for e in fs::read_dir(&folder).into_iter().flatten() {
            let Ok(path) = e.map(|e| e.path()) else {
                all.insert(format!("{folder:?}"), "BROKEN".into());
                continue;
            };
            let name = path.strip_prefix(top).unwrap().to_str().unwrap().to_owned();
            if name == "lost+found" {
                continue;
            }
            let text = if path.is_dir() {
                folders.push(path);
                "folder".into()
            } else {
                fs::read_to_string(&path).unwrap_or("BROKEN".into())
            };
            all.insert(name, text);
        }
    }
    all
}

impl Drive {
    /// Empty, at media/stick. Its image is `img`.
    fn new(kind: &'static str, script: &str) -> Drive {
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let p = Push::watched(script, false, "");
        let image = p.at("img");
        File::create(&image).unwrap();
        match kind {
            "vfat" => fat(&image),
            _ => File::options()
                .write(true)
                .open(&image)
                .unwrap()
                .set_len(SIZE)
                .unwrap(),
        }
        File::options()
            .write(true)
            .open(&image)
            .unwrap()
            .set_len(SIZE)
            .unwrap();
        fs::create_dir_all(p.at("media/stick")).unwrap();
        let top = p.top.0.display();
        if kind == "ext4" {
            run(&format!("mkfs.ext4 -q -F {top}/img"));
        }
        run(&format!(
            "mount -t {kind} -o loop {top}/img {top}/media/stick"
        ));
        Drive { p, kind, _one: one }
    }

    /// What a new computer sees on a copy of the image.
    fn read(&self, image: &str) -> Tree {
        let top = self.p.top.0.display();
        fs::create_dir_all(self.p.at("pulled")).unwrap();
        run(&format!(
            "mount -t {} -o loop {top}/{image} {top}/pulled",
            self.kind
        ));
        let all = tree(&self.p.at("pulled"));
        run(&format!("umount -d {top}/pulled"));
        all
    }

    fn pull(&self) -> Tree {
        fs::copy(self.p.at("img"), self.p.at("pulled.img")).unwrap();
        self.read("pulled.img")
    }

    fn flush(&self) {
        let folder = File::open(self.p.at("media/stick")).unwrap();
        rustix::fs::syncfs(&folder).unwrap();
        folder.sync_all().unwrap();
    }

    fn fill(&self) {
        for i in 0..8 {
            self.p.write(&format!("media/stick/old{i}"), many("o"));
            self.p
                .write(&format!("media/stick/set/deep/{i}"), many("s"));
        }
        fs::create_dir(self.p.at("media/stick/old")).unwrap();
        self.flush();
    }

    /// Pulled now, it has what the mounted one shows.
    #[track_caller]
    fn same(&self, what: &str) {
        let short = |all: Tree| -> Tree {
            all.into_iter()
                .map(|(p, t)| (p, format!("{:.6} {}", t, t.len())))
                .collect()
        };
        let (want, got) = (tree(&self.p.at("media/stick")), self.pull());
        assert!(!want.is_empty());
        assert_eq!(short(got), short(want), "{} {what}", self.kind);
    }
}

fn many(s: &str) -> String {
    s.repeat(20_000)
}

const AFTER: [Act; 11] = [
    ("new", |p| {
        (0..8)
            .map(|i| {
                p.upload(
                    "media/stick",
                    &form(&[file(&format!("new{i}"), many("n").as_bytes())]),
                )
            })
            .reduce(|_, last| last)
            .unwrap()
    }),
    ("new folders", |p| {
        p.upload(
            "media/stick",
            &form(&[
                file("x", many("n").as_bytes()),
                field("relativePath", "one/two/x"),
            ]),
        )
    }),
    ("replaced", |p| {
        (0..8)
            .map(|i| {
                p.upload(
                    "media/stick",
                    &form(&[file(&format!("old{i}"), many("n").as_bytes())]),
                )
            })
            .reduce(|_, last| last)
            .unwrap()
    }),
    ("replaced in one form", |p| {
        p.upload("media/stick", &eight())
    }),
    ("copy file", |p| {
        p.json(
            "/api/copy",
            r#"{"src":"TOP/other/o","dst":"TOP/media/stick/a"}"#,
        )
    }),
    ("copy folder", |p| {
        p.json(
            "/api/copy",
            r#"{"src":"TOP/media/stick/set","dst":"TOP/media/stick/set2"}"#,
        )
    }),
    ("rename file", |p| {
        p.json(
            "/api/rename",
            r#"{"old":"TOP/media/stick/old3","new":"TOP/media/stick/a long new name.wav"}"#,
        )
    }),
    ("move file", |p| {
        p.json(
            "/api/rename",
            r#"{"old":"TOP/media/stick/old3","new":"TOP/media/stick/set/deep/moved"}"#,
        )
    }),
    ("rename folder", |p| {
        p.json(
            "/api/rename",
            r#"{"old":"TOP/media/stick/set","new":"TOP/media/stick/old/set"}"#,
        )
    }),
    ("delete file", |p| {
        p.get("/api/delete?path=TOP/media/stick/old3")
    }),
    ("delete folder", |p| {
        p.get("/api/delete?path=TOP/media/stick/set&recursive=true")
    }),
];

fn eight() -> Vec<u8> {
    let new = many("n");
    let all: Vec<_> = (0..8)
        .map(|i| file(&format!("old{i}"), new.as_bytes()))
        .collect();
    form(&all)
}

#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_pulled_after_the_answer() {
    for kind in ["vfat", "ext4"] {
        for (what, act) in AFTER {
            let d = Drive::new(kind, "");
            d.p.write("other/o", many("o"));
            d.fill();
            d.same("before"); // the test itself
            let a = act(&d.p);
            assert_eq!(
                a.status,
                200,
                "{kind} {what} {}",
                String::from_utf8_lossy(&a.body)
            );
            d.same(what);
        }
    }
}

/// Pulled at each sync of a request, before and after it: so also between two renames. Each name has
/// its old file or the new one, whole. On FAT one can be broken for a moment, never two: from its
/// rename to its sync it still has the place of the old data, and the kernel can write out at any time
/// that this place is free. `sync` of the device makes it do so each time.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_pulled_at_every_step() {
    let one = || form(&[file("old3", many("n").as_bytes())]);
    for (kind, body, renames, worst) in [
        ("vfat", eight(), 8, false),
        ("vfat", eight(), 8, true),
        ("ext4", eight(), 8, false),
        ("vfat", one(), 1, false),
    ] {
        // two copies that are the same: nothing was written while we read
        let script = "n=pulls/$(printf %03d $(ls pulls | wc -l))
[ -z \"$FLUSH\" ] || sync $(findmnt -no SOURCE media/stick)
cp img $n; until cmp -s img $n; do cp img $n; done";
        let flush = if worst { "FLUSH=1\n" } else { "" };
        let d = Drive::new(kind, &format!("{flush}{script}"));
        d.fill();
        let before = d.pull();
        fs::create_dir(d.p.at("pulls")).unwrap();
        assert_eq!(d.p.upload("media/stick", &body).status, 200);
        let pulls = d.p.names("pulls");
        let pulls: Vec<_> = pulls.split(' ').collect();
        // one before all, one for each rename, two at the end
        assert_eq!(pulls.len(), 2 * (1 + renames + 2));
        // in the order of their renames
        let names: Vec<_> = match renames {
            1 => vec!["old3".into()],
            _ => (0..renames).map(|i| format!("old{i}")).collect(),
        };
        let mut broken = 0;
        for (n, pull) in pulls.iter().enumerate() {
            let mut all = d.read(&format!("pulls/{pull}"));
            let what = format!("{kind} {pull}");
            // before the sync of a file that has its name just now
            let now = (n % 2 == 0).then(|| names.get((n / 2).wrapping_sub(1)));
            let now = now.flatten();
            let done = (n.saturating_sub(1) / 2).min(renames);
            let mut want = before.clone();
            for name in &names[..done] {
                want.insert(name.clone(), many("n"));
            }
            if let Some(name) = now {
                let text = &all[name];
                if *text != many("o") && *text != many("n") {
                    assert_eq!(kind, "vfat", "{what}: {name}");
                    broken += 1;
                }
                want.insert(name.clone(), text.clone());
            }
            let temporary = |name: &str| place::is_temporary(name.as_ref());
            let waits: Vec<_> = all.extract_if(.., |name, _| temporary(name)).collect();
            // before the first sync they can be anything. On FAT the name can stay after the rename
            if n > 0 {
                let least = renames - done - usize::from(now.is_some());
                assert!((least..=renames).contains(&waits.len()), "{what}");
                assert!(waits.iter().all(|(_, text)| *text == many("n")), "{what}");
            }
            let short = |all: Tree| -> Vec<_> {
                all.into_iter()
                    .map(|(p, t)| (p, t.len(), t.get(..1).map(String::from)))
                    .collect()
            };
            assert!(
                all == want,
                "{what}: {:?} not {:?}",
                short(all),
                short(want)
            );
        }
        assert!(
            !worst || broken > 0,
            "the test does not show the moment that it is about"
        );
        d.same("in the end");
    }
}

/// Pulled in the middle of a save, back after two days, and then an upload to the same folder. On FAT
/// the temporary name still leads to the data of the file that has its place already: it stays.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_with_something_left_by_a_pull() {
    for kind in ["vfat", "ext4"] {
        let script = "n=pulls/$(printf %03d $(ls pulls | wc -l))
cp img $n; until cmp -s img $n; do cp img $n; done";
        let d = Drive::new(kind, script);
        d.fill();
        let mut want = d.pull();
        fs::create_dir(d.p.at("pulls")).unwrap();
        assert_eq!(d.p.upload("media/stick", &eight()).status, 200);
        // after the first rename and its sync
        let top = d.p.top.0.display();
        run(&format!(
            "umount -d {top}/media/stick; cp {top}/pulls/003 {top}/img
mount -t {kind} -o loop {top}/img {top}/media/stick
touch -d '2 days ago' {top}/media/stick/.push-upload-*"
        ));
        let left = hidden(&d.p.at("media/stick"));
        // else it does not show what it is about
        assert_eq!(left, if kind == "vfat" { 8 } else { 7 });
        std::thread::sleep(Duration::from_millis(1100)); // it looks at a folder again after 1 s
        let status =
            d.p.upload("media/stick", &form(&[file("next", b"x")]))
                .status;
        want.insert("old0".into(), many("n"));
        want.insert("next".into(), "x".into());
        let mut all = d.pull();
        let stays = all.extract_if(.., |name, _| place::is_temporary(name.as_ref()));
        let stays = stays.count();
        let bad: Vec<_> = want
            .iter()
            .filter(|(p, t)| all.get(*p) != Some(t))
            .collect();
        let bad: Vec<_> = bad.into_iter().map(|(p, _)| p).collect();
        assert!(all == want, "{kind}: {status}, not whole: {bad:?}");
        assert_eq!(status, 200);
        assert_eq!(stays, if kind == "vfat" { left } else { 0 }, "{kind}");
    }
}

/// While it is there nothing can change the stick.
struct Frozen(PathBuf);

impl Frozen {
    fn new(at: PathBuf) -> Frozen {
        run(&format!("fsfreeze -f {}", at.display()));
        Frozen(at)
    }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        let _ = Command::new("fsfreeze").arg("-u").arg(&self.0).status();
    }
}

/// Uploads that end wrongly remove what they have written: on a stick that hangs only one of them
/// has a thread for it.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_that_hang_while_uploads_clear_up() {
    let d = Drive::new("ext4", "");
    d.fill();
    let stick = d.p.at("media/stick");
    let begins = file("x", &vec![1; 100_000]);
    let ends = field("a name with \x01", "x");
    let open = || {
        let length = begins.len() + ends.len();
        let mut to =
            d.p.begin("/api/upload?path=TOP/media/stick", BOUNDARY, length);
        to.write_all(&begins).unwrap();
        to
    };
    // more than there are threads
    let mut all: Vec<_> = (0..30).map(|_| open()).collect();
    until("all have data on it", || {
        let files = fs::read_dir(&stick).unwrap().map(|e| e.unwrap());
        let files = files.filter(|e| place::is_temporary(&e.file_name()));
        files.filter(|e| e.metadata().unwrap().len() > 0).count() == 30
    });
    let frozen = Frozen::new(stick.clone());
    all.iter_mut().for_each(|to| to.write_all(&ends).unwrap());
    std::thread::sleep(A_WHILE);
    let start = Instant::now();
    assert_eq!(d.p.get("/api/list?path=TOP/other").status, 200);
    assert_eq!(d.p.upload("other", &two("1", "1")).status, 200);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(hidden(&stick), 30);
    drop(frozen);
    for to in all {
        assert_eq!(answer(to).status, 400);
    }
    assert_eq!(hidden(&stick), 0);
    d.flush(); // after an error nothing has to be on the disk
    d.same("in the end");
}

/// The clients of ZIPs go. Nothing else is open on this drive but their folders, and it is unmounted
/// already: so to close them ends it, and waits for its driver. That must not happen on the one
/// thread of the server.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_that_hang_in_close_of_a_folder() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let p = Push::new();
    // noise: a ZIP of it does not get small, and waits for its client with the file open
    let mut noise = vec![0; 5 << 20];
    let from = File::open("/dev/urandom").unwrap();
    (&from).read_exact(&mut noise).unwrap();
    p.write("data/music/big", noise);
    let image = p.at("img");
    File::create(&image).unwrap().set_len(1 << 20).unwrap();
    let device = Command::new("losetup")
        .args(["-f", "--show"])
        .arg(&image)
        .output();
    let device = String::from_utf8(device.unwrap().stdout).unwrap();
    let device = device.trim();
    let drive = fuse::Drive::on(device, p.at("media/a"), p.at("data/music/big"));
    let open = || {
        let all = fs::read_dir(format!("/proc/{}/fd", p.worker.child.id())).unwrap();
        all.count()
    };
    let before = open();
    let zips = crowd(&p, 3, &["/api/download?path=TOP/media/a"]);
    assert_eq!(open(), before + 3 * 3); // connection, folder, file
    drive.detach();
    drive.freeze(true);
    let slowest = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_secs(3)); // else we would wait for ever
            drive.freeze(false);
        });
        drop(zips);
        let pings = (0..20).map(|_| {
            std::thread::sleep(Duration::from_millis(50));
            let begin = Instant::now();
            // no disk in this answer: only the thread of the server
            p.get("/api/download").want(400, "path required");
            begin.elapsed()
        });
        pings.max().unwrap()
    });
    // and it lets go of all in the end
    until("closed", || open() == before);
    drop(drive);
    run(&format!("losetup -d {device}"));
    assert!(slowest < Duration::from_millis(100), "{slowest:?}");
}

/// Moved to another folder, many times: after the answer it has its new name only.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_pulled_after_a_move() {
    for kind in ["vfat", "ext4"] {
        let d = Drive::new(kind, "");
        d.fill();
        for n in 0..if kind == "ext4" { 60 } else { 10 } {
            let (from, to) = [("old3", "set/deep/moved"), ("set/deep/moved", "old3")][n % 2];
            let body =
                format!(r#"{{"old":"TOP/media/stick/{from}","new":"TOP/media/stick/{to}"}}"#);
            assert_eq!(d.p.json("/api/rename", &body).status, 200);
            d.same(&format!("move {n}"));
        }
    }
}

/// Names that are one file there: the other would be lost. The disk says it, not we.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_with_two_names_for_a_file() {
    let d = Drive::new("vfat", "");
    let p = &d.p;
    p.write("media/stick/there", "old");
    d.flush();
    let two = |a: &str, b: &str| {
        form(&[
            file("new", b"0"),
            file("there", b"0"),
            file(a, b"1"),
            file(b, b"2"),
        ])
    };
    let pairs = [
        ("A.wav", "a.wav"),
        ("a.wav", "a.wav."),
        ("longfilename.wav", "LONGFI~1.WAV"),
    ];
    for (a, b) in pairs {
        let text = "something with this name has come just now, or it is the same name as another one of the upload on this disk. Nothing was saved.";
        let e = p.upload("media/stick", &two(a, b));
        assert_eq!(e.status, 409, "{a} {b}");
        assert!(String::from_utf8_lossy(&e.body).contains(text));
        assert_eq!(p.names("media/stick"), "there", "{a} {b}");
        p.has("media/stick/there", "old");
        d.same("refused");
        // it is there already
        p.write(&format!("media/stick/{a}"), "old");
        assert_eq!(p.upload("media/stick", &two(a, b)).status, 409, "{a} {b}");
        p.has(&format!("media/stick/{a}"), "old");
        fs::remove_file(p.at("media/stick").join(a)).unwrap();
        d.flush();
        assert_eq!(p.names("media/stick"), "there");
    }
    // the long one comes later: the disk gives it another short name
    let other = two("LONGFI~1.WAV", "longfilename.wav");
    assert_eq!(p.upload("media/stick", &other).status, 200);
    p.has("media/stick/LONGFI~1.WAV", "1");
    p.has("media/stick/longfilename.wav", "2");
    let both = form(&[file("A.wav", b"1"), file("a.wav", b"2")]);
    assert_eq!(p.upload("other", &both).status, 200);
    assert_eq!(p.names("other"), "A.wav a.wav");
    let same = form(&[file("a.wav", b"1"), file("a.wav", b"2")]);
    assert_eq!(p.upload("media/stick", &same).status, 200);
    p.has("media/stick/a.wav", "2");
    d.same("the one that came first is not left on it");
}

/// The disk of /data is an image on /small. When that is full, what is written back fails.
struct Failing {
    p: Push,
    _mounted: Mounted,
    small: Temp,
    _small: steps::tests::Small,
    _one: MutexGuard<'static, ()>,
}

impl Failing {
    /// `more`: folders that are allowed too.
    fn new(more: &[&Path]) -> Failing {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(one) = steps::tests::small() else {
            panic!("no /small")
        };
        let small = Temp(one.path().join(place::temporary()));
        fs::create_dir(&small.0).unwrap();
        let image = small.0.join("img");
        File::create(&image).unwrap().set_len(48 << 20).unwrap();
        let top = Temp::new();
        run(&format!(
            "mkfs.ext4 -q -F -E nodiscard,lazy_itable_init=0,lazy_journal_init=0 {}",
            image.display()
        ));
        let all = fs::read(&image).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&image)
            .unwrap()
            .write_all(&all)
            .unwrap(); // no holes
        drop(all);
        run(&format!(
            "mount -o loop {} {}",
            image.display(),
            top.0.display()
        ));
        let mounted = Mounted(top.0.clone());
        fs::write(top.0.join("on-sync"), "").unwrap();
        let mut roots = vec![top.0.join("other")];
        roots.extend(more.iter().map(|m| m.to_path_buf()));
        let roots = serde_json::json!({ "roots": roots }).to_string();
        let p = Push::on(top, if more.is_empty() { "" } else { &roots });
        for name in ["a", "b", "c", "d"] {
            p.write(&format!("other/{name}"), "old");
        }
        run("sync");
        // only free blocks lose their place: the journal must go on, else ext4 refuses all after an error
        run(&format!("fstrim {}", p.top.0.display()));
        Failing {
            p,
            _mounted: mounted,
            small,
            _small: one,
            _one,
        }
    }

    /// No place left under the image: what is written back fails.
    fn fail(&self) {
        let mut all = File::create(self.small.0.join("full")).unwrap();
        while all.write(&[1; 4096]).is_ok_and(|n| n > 0) {}
    }

    fn works(&self) {
        fs::remove_file(self.small.0.join("full")).unwrap();
    }

    /// Bytes of temporary files.
    fn written(&self) -> u64 {
        let all = fs::read_dir(self.p.at("config/files-tmp")).unwrap();
        all.map(|e| e.unwrap().metadata().unwrap().len()).sum()
    }
}

/// The disk of /data fails while two forms are on the way. Both hear of it, also the second.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_tell_an_error_to_all() {
    let f = Failing::new(&[]);
    let p = &f.p;
    let begin = |one: &str, two: &str| {
        let data = vec![b'n'; 3 << 20];
        let body = form(&[file(one, &data), file(two, &data)]);
        let mut to = p.begin("/api/upload?path=TOP/other", BOUNDARY, body.len());
        to.write_all(&body[..body.len() - 9]).unwrap();
        (to, body[body.len() - 9..].to_vec())
    };
    f.fail();
    let (mut a, rest) = begin("a", "b");
    let (mut b, _) = begin("c", "d");
    until("all is written", || f.written() == 4 * (3 << 20));
    b.write_all(&rest).unwrap();
    assert_ne!(answer(b).status, 200);
    f.works();
    a.write_all(&rest).unwrap();
    answer(a).want(507, "Not enough space: the disk is full."); // what the image says
    for name in ["a", "b", "c", "d"] {
        p.has(&format!("other/{name}"), "old");
    }
}

/// 4 seconds for the kernel to write, with the upload open. A body that stands still for 1 second is
/// ended in a test build (`STALL` in front.rs): so a byte each half second. Waits them all, also after an error.
fn slowly(to: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
    let mut sent = Ok(());
    for byte in bytes {
        std::thread::sleep(Duration::from_millis(500));
        sent = sent.and_then(|()| to.write_all(std::slice::from_ref(byte)));
    }
    sent
}

/// The kernel tells it once for an opened file, and we hear it when we wait for a part. The disk works
/// again, and fsync in the end says ok: the user must hear it all the same.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_tell_an_error_that_fsync_does_not() {
    let f = Failing::new(&[]);
    let p = &f.p;
    let data = |mb: usize| vec![b'n'; mb << 20];
    let cases = [
        ("between two parts", form(&[file("a", &data(13))])),
        ("in the end", form(&[file("a", &data(6))])),
        // no sync there
        ("new", form(&[file("new", &data(6))])),
        // the first one is whole, so somebody waits for it meanwhile
        ("two", form(&[file("new", &data(3)), file("more", b"x")])),
    ];
    for (what, body) in cases {
        f.fail();
        let mut to = p.begin("/api/upload?path=TOP/other", BOUNDARY, body.len());
        let (most, end) = body.split_at(body.len() - 9);
        let sent = to.write_all(most); // it may answer in the middle
        let sent = sent.and(slowly(&mut to, &end[..8]));
        f.works();
        let _ = sent.and_then(|()| to.write_all(&end[8..]));
        let a = answer(to);
        let text = String::from_utf8_lossy(&a.body);
        assert_eq!(a.status, 507, "{what}: {text}");
        assert!(text.contains("the disk is full"), "{what}: {text}");
        until("it is removed", || f.written() == 0);
        p.has("other/a", "old");
        assert_eq!(p.names("other"), "a b c d", "{what}");
    }
    // all at once: nobody has waited for its last part yet
    f.fail();
    p.upload("other", &form(&[file("new", &data(6))]))
        .want(507, "Not enough space: the disk is full.");
    f.works();
    assert_eq!(p.names("other"), "a b c d");
}

/// They lie on the disk of /data first, and a link leads to another one: known only when all is there.
/// What /data did not take would be zeros now, and the other disk takes those.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_tell_an_error_before_it_moves_to_another() {
    let away = Temp::new();
    let f = Failing::new(&[&away.0]);
    let p = &f.p;
    symlink(&away.0, p.at("other/away")).unwrap();
    let data = vec![b'n'; 6 << 20];
    let body = form(&[file("x", &data), field("relativePath", "away/x")]);
    for old in [false, true] {
        if old {
            fs::write(away.0.join("x"), "old").unwrap();
        }
        f.fail();
        let mut to = p.begin("/api/upload?path=TOP/other", BOUNDARY, body.len());
        let (most, end) = body.split_at(body.len() - 9);
        to.write_all(most).unwrap();
        slowly(&mut to, &end[..8]).unwrap();
        for e in fs::read_dir(p.at("config/files-tmp")).unwrap() {
            let file = File::open(e.unwrap().path()).unwrap();
            // memory is needed for something else
            rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed).unwrap();
        }
        f.works();
        to.write_all(&end[8..]).unwrap();
        answer(to).want(507, "Not enough space: the disk is full.");
        until("it is removed", || f.written() == 0);
        let all = tree(&away.0).into_iter().collect::<Vec<_>>();
        let want = [("x".to_string(), "old".to_string())];
        assert_eq!(all, want[..usize::from(old)]);
    }
    p.upload("other", &body)
        .want(200, r#"{"uploaded":["x"],"count":1}"#);
    assert!(fs::read(away.0.join("x")).unwrap() == data);
}

impl Failing {
    /// The power goes now: what a new start finds. No copy while the kernel writes to it.
    fn cut(&self) -> Tree {
        let away = Temp::new();
        let (image, top) = (self.small.0.join("img"), away.0.display());
        let image = image.display();
        run(&format!(
            "cd {top}; mkdir on; cp {image} now; until cmp -s {image} now; do cp {image} now; done
            mount -t ext4 -o loop now on"
        ));
        let _mounted = Mounted(away.0.join("on"));
        tree(&away.0.join("on"))
    }
}

/// What is below `top`, with paths from there.
fn part(all: &Tree, top: &str) -> Tree {
    let below = |(p, text): (&String, &String)| {
        let p = p.strip_prefix(top)?.strip_prefix('/')?;
        Some((p.to_owned(), text.clone()))
    };
    all.iter().filter_map(below).collect()
}

/// Folders in folders, small files and one of two parts.
fn fill_tree(p: &Push) {
    for name in ["1", "in/2", "in/deep/3", "in/deep/4", "more/5"] {
        p.write(&format!("other/tree/{name}"), name.repeat(3000));
    }
    p.write("other/tree/in/big", "b".repeat(5 << 20));
    fs::create_dir(p.at("other/tree/empty")).unwrap();
    run("sync");
}

/// Before a copied folder gets its name it is whole on the disk, with all names in it. After that the name
/// is not there or it is whole.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_lose_power_after_a_copy() {
    let f = Failing::new(&[]);
    let p = &f.p;
    fill_tree(p);
    let pulls = Temp::new();
    // the last one shows it before the rename
    let script = format!(
        "[ $1 = after ] || exit 0
        i={}; n={}/last; cp $i $n; until cmp -s $i $n; do cp $i $n; done",
        f.small.0.join("img").display(),
        pulls.0.display()
    );
    fs::write(p.at("on-sync"), script).unwrap();
    run("sync");
    let want = part(&tree(&p.top.0), "other/tree");
    assert_eq!(want.len(), 10);
    assert_eq!(CHANGES[1].1(p).status, 200);
    let after = f.cut();
    fs::create_dir(pulls.0.join("on")).unwrap();
    run(&format!(
        "cd {}; mount -t ext4 -o loop last on",
        pulls.0.display()
    ));
    let _mounted = Mounted(pulls.0.join("on"));
    let before = tree(&pulls.0.join("on"));
    assert!(!before.contains_key("other/tree2"));
    let shelf = part(&before, "config/files-tmp");
    let hidden = shelf.keys().find(|k| !k.contains('/')).unwrap();
    assert!(part(&shelf, hidden) == want, "{:?}", shelf.keys());
    let whole = |all: &Tree| part(all, "other/tree2") == want;
    assert!(whole(&after) || !after.contains_key("other/tree2"));
    until("the journal has the name", || whole(&f.cut()));
}

/// What another program wrote and did not sync still waits after ours: Live would wait for it. A
/// real `sync` does not, so this test sees the difference.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_leave_what_others_wrote() {
    let f = Failing::new(&[]);
    let p = &f.p;
    fill_tree(p);
    let theirs = "t".repeat(4 << 20);
    let acts: [(Act, bool); 5] = [
        (CHANGES[1], true),
        (
            ("one", |p| p.upload("other", &form(&[file("a", b"new")]))),
            true,
        ),
        (
            ("some", |p| p.upload("other", &two("newer", "newer"))),
            true,
        ),
        (
            ("many", |p| {
                let all: Vec<_> = (0..100).map(|i| file(&i.to_string(), b"x")).collect();
                p.upload("other", &form(&all));
                p.upload("other", &form(&all))
            }),
            true,
        ),
        (
            ("sync", |p| {
                run("sync");
                p.get("/api/list?path=TOP/other")
            }),
            false,
        ),
    ];
    for ((what, act), waits) in acts {
        let left = || {
            let _ = fs::remove_file(p.at("other/theirs"));
            let _ = fs::remove_dir_all(p.at("other/tree2"));
            run("sync");
            p.write("other/theirs", &theirs);
            assert_eq!(act(p).status, 200, "{what}");
            let all = f.cut();
            all.get("other/theirs").map_or(0, String::len) == 0
        };
        // the kernel writes it too after a while, and for a `sync` in any other container: once more then
        let tries = if waits { 10 } else { 1 };
        assert_eq!((0..tries).any(|_| left()), waits, "{what}");
    }
}

/// The wait between two parts is a real one: it knows if the disk took it.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_are_waited_for() {
    let f = Failing::new(&[]);
    let data = vec![b'n'; 2 << 20];
    for (name, good) in [("good", true), ("bad", false)] {
        let mut file = File::create(f.p.at("other").join(name)).unwrap();
        file.write_all(&data).unwrap();
        if !good {
            f.fail();
        }
        let done = steps::tests::write_out(&file, data.len() as u64);
        assert_eq!(done.is_ok(), good, "{done:?}");
    }
    f.works();
}
