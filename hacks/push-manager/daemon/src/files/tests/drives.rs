//! A stick that is pulled out: the image of a mounted drive is copied as it is on the disk, and read
//! like a new drive. The cases are those of Go's files_drive_test.go. Run: make test-rust (Docker)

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
        fs::create_dir(d.p.at("pulls")).unwrap();
        assert_eq!(d.p.upload("media/stick", &body).status, 200);
        let pulls = d.p.names("pulls");
        let pulls: Vec<_> = pulls.split(' ').collect();
        // one before all, one for each rename, two at the end
        assert_eq!(pulls.len(), 2 * (1 + renames + 2));
        let (mut news, mut broken) = (Vec::new(), 0);
        for (n, pull) in pulls.iter().enumerate() {
            let all = d.read(&format!("pulls/{pull}"));
            let count = |text: &str| {
                (0..8)
                    .filter(|i| all[&format!("old{i}")] == many(text))
                    .count()
            };
            let (old, new) = (count("o"), count("n"));
            // the sync of this file has not come yet
            let may_break = kind == "vfat" && n % 2 == 0 && (1..=renames).contains(&(n / 2));
            let bad = 8 - old - new;
            assert!(
                bad == 0 || bad == 1 && may_break,
                "{kind} {pull}: {old} old, {new} new"
            );
            broken += bad;
            news.push(new);
        }
        assert!(news[0] == 0 && news.is_sorted(), "{news:?}");
        assert!(
            !worst || broken > 0,
            "the test does not show the moment that it is about"
        );
        d.same("in the end");
    }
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

/// The disk of /data fails while two forms are on the way. Both hear of it, also the second.
#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_tell_an_error_to_all() {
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
    let p = Push::on(top, "");
    for name in ["a", "b", "c", "d"] {
        p.write(&format!("other/{name}"), "old");
    }
    run("sync");
    // only free blocks lose their place: the journal must go on, else ext4 refuses all after an error
    run(&format!("fstrim {}", p.top.0.display()));
    let begin = |one: &str, two: &str| {
        let data = vec![b'n'; 3 << 20];
        let body = form(&[file(one, &data), file(two, &data)]);
        let mut to = p.begin("/api/upload?path=TOP/other", BOUNDARY, body.len());
        to.write_all(&body[..body.len() - 9]).unwrap();
        (to, body[body.len() - 9..].to_vec())
    };
    // no place left under the image: what is written back fails
    let full = small.0.join("full");
    let mut all = File::create(&full).unwrap();
    while all.write(&[1; 4096]).is_ok_and(|n| n > 0) {}
    let (mut a, rest) = begin("a", "b");
    let (mut b, _) = begin("c", "d");
    let size = || {
        let all = fs::read_dir(p.at("config/files-tmp")).unwrap();
        all.map(|e| e.unwrap().metadata().unwrap().len())
            .sum::<u64>()
    };
    until("all is written", || size() == 4 * (3 << 20));
    b.write_all(&rest).unwrap();
    assert_ne!(answer(b).status, 200);
    fs::remove_file(&full).unwrap(); // the disk works again
    drop(all);
    a.write_all(&rest).unwrap();
    answer(a).want(507, "Not enough space: the disk is full."); // what the image says
    for name in ["a", "b", "c", "d"] {
        p.has(&format!("other/{name}"), "old");
    }
    drop(p);
    drop(mounted);
}
