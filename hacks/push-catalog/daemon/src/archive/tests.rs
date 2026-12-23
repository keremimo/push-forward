use super::*;
use crate::lock::tests::{Folder, pipe, soon};
use flate2::Compression;
use flate2::write::GzEncoder;
use std::cell::RefCell;
use std::io::Write;
use std::os::unix::fs::MetadataExt;

/// One entry of a test archive: name, kind, data or target of a link, mode.
pub struct Entry(Vec<u8>, u8, Vec<u8>, u32);

pub fn file(name: &str, data: &str) -> Entry {
    Entry(name.into(), b'0', data.into(), 0o644)
}

pub fn dir(name: &str) -> Entry {
    Entry(name.into(), b'5', Vec::new(), 0o755)
}

fn link(name: &str, to: &str) -> Entry {
    Entry(name.into(), b'2', to.into(), 0o777)
}

pub fn hard(name: &str, to: &str) -> Entry {
    Entry(name.into(), b'1', to.into(), 0o644)
}

fn other(name: &str, kind: u8, data: &[u8]) -> Entry {
    Entry(name.into(), kind, data.into(), 0o644)
}

impl Entry {
    pub fn mode(mut self, mode: u32) -> Entry {
        self.3 = mode;
        self
    }
}

const TIME: u64 = 1_750_000_000;

fn block(name: &[u8], kind: u8, size: usize, target: &[u8], mode: u32) -> [u8; 512] {
    let mut header = tar::Header::new_gnu();
    let old = header.as_old_mut();
    old.name[..name.len()].copy_from_slice(name);
    old.linkname[..target.len()].copy_from_slice(target);
    header.set_entry_type(EntryType::new(kind));
    header.set_size(size as u64);
    header.set_mode(mode);
    header.set_mtime(TIME);
    header.set_uid(501);
    header.set_gid(20);
    header.set_cksum();
    *header.as_bytes()
}

fn tar(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    let add = |out: &mut Vec<u8>, head: [u8; 512], data: &[u8]| {
        out.extend(head);
        out.extend(data);
        out.resize(out.len().next_multiple_of(512), 0);
    };
    for Entry(name, kind, data, mode) in entries {
        let is_link = matches!(kind, b'1' | b'2');
        let (data, target): (&[u8], &[u8]) = if is_link { (b"", data) } else { (data, b"") };
        let mut name = &name[..];
        if name.len() > 100 {
            add(
                &mut out,
                block(b"././@LongLink", b'L', name.len(), b"", 0o644),
                name,
            );
            name = &name[..100];
        }
        add(
            &mut out,
            block(name, *kind, data.len(), target, *mode),
            data,
        );
    }
    out.resize(out.len() + 1024, 0);
    out
}

fn gzip(data: &[u8], level: u32) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::new(level));
    gz.write_all(data).unwrap();
    gz.finish().unwrap()
}

pub fn archive(entries: &[Entry]) -> Vec<u8> {
    gzip(&tar(entries), 6)
}

const LIMITS: Limits = Limits {
    bytes: 1 << 20,
    entries: 100,
};

const DISK: Disk = asks(&|| Ok(()));

const fn asks(room: &dyn Fn() -> io::Result<()>) -> Disk<'_> {
    Disk {
        room,
        sync: &|_| Ok(()),
    }
}

const STEPS: Steps = Steps {
    step: &|| (),
    sync: &|_, _| Ok(()),
};

fn try_unpack(entries: &[Entry]) -> (Folder, Result<Unpacked, String>) {
    let t = Folder::new();
    let into = t.0.join("into");
    fs::create_dir(&into).unwrap();
    fs::write(t.0.join("outside"), "mine").unwrap();
    let done = unpack(&archive(entries)[..], "a", &into, LIMITS, DISK);
    assert_eq!(
        all(&t.0).iter().filter(|p| !p.starts_with("into")).count(),
        1,
        "something outside"
    );
    assert_eq!(fs::read(t.0.join("outside")).unwrap(), b"mine");
    (t, done)
}

/// Every path below, relative.
fn all(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() {
            out.extend(all(&entry.path()).iter().map(|p| format!("{name}/{p}")));
        }
        out.push(name);
    }
    out.sort();
    out
}

fn good() -> Vec<Entry> {
    vec![
        dir("a"),
        file("a/hack.json", "{}"),
        file("a/run", "run").mode(0o755),
    ]
}

fn and(more: Vec<Entry>) -> Vec<Entry> {
    good().into_iter().chain(more).collect()
}

#[test]
fn a_good_one() {
    let (t, done) = try_unpack(&and(vec![
        dir("a/bin/"),
        file("a/bin/deep/x", "x"),
        link("a/link", "run"),
        link("a/bin/up", "../run"),
        link("a/bin/deep/up", ".././../bin//deep/x"),
        hard("a/hard", "./a/run"),
        file("a/two words\n\"'", "x"),
        file(&format!("a/{}", "n".repeat(200)), "long"),
    ]));
    assert_eq!(done.unwrap().skipped, 0);
    let a = t.0.join("into/a");
    assert_eq!(fs::read(a.join("bin/deep/up")).unwrap(), b"x");
    assert_eq!(fs::read(a.join("bin/up")).unwrap(), b"run");
    assert_eq!(fs::read(a.join("n".repeat(200))).unwrap(), b"long");
    assert_eq!(all(&a).len(), 11);
}

// file names on a Mac are UTF-8
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_no_text() {
    let name = Entry(b"a/\xff\xfe".to_vec(), b'0', b"x".to_vec(), 0o644);
    let (t, done) = try_unpack(&and(vec![name]));
    done.unwrap();
    let at = t.0.join("into/a").join(OsStr::from_bytes(b"\xff\xfe"));
    assert_eq!(fs::read(at).unwrap(), b"x");
}

#[test]
fn modes_times_and_names() {
    let (t, done) = try_unpack(&[
        dir("./"),
        dir("./a").mode(0o2750),
        file("./a/run", "run").mode(0o6755),
        file("././a//sub/x", "x").mode(0o1600),
        dir("a/ro").mode(0o555),
        file("a/ro/x", "x").mode(0o444),
        hard("a/hard", "./a/run"),
        other("a/old/", b'\0', b""),
        file("a/twice", "first"),
        file("a/twice", "second"),
        link("a/was", "run"),
        file("a/was", "a file"),
        dir("a/empty"),
        file("a/empty", "now a file"),
        file("a/now", "a file"),
        dir("a/now"),
    ]);
    assert_eq!(done.unwrap().skipped, 0);
    let a = t.0.join("into/a");
    let meta = |name: &str| fs::symlink_metadata(a.join(name)).unwrap();
    for (name, mode) in [
        ("", 0o750),
        ("run", 0o755),
        ("sub", 0o755),
        ("sub/x", 0o600),
        ("ro", 0o555),
        ("ro/x", 0o444),
        ("old", 0o644),
    ] {
        assert_eq!(meta(name).mode() & 0o7777, mode, "{name}");
    }
    for name in ["", "run", "ro", "ro/x", "twice"] {
        assert_eq!(meta(name).mtime(), TIME as i64, "{name}");
    }
    assert_eq!(meta("hard").ino(), meta("run").ino());
    assert_eq!(fs::read(a.join("twice")).unwrap(), b"second");
    assert_eq!(fs::read(a.join("run")).unwrap(), b"run"); // not written through the link
    assert!(meta("was").is_file() && meta("empty").is_file() && meta("now").is_dir());
    fs::set_permissions(a.join("ro"), Permissions::from_mode(0o755)).unwrap(); // so it can be deleted
    fs::set_permissions(a.join("old"), Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn what_is_beside_the_hack_is_left_out() {
    let (t, done) = try_unpack(&and(vec![
        dir("b"),
        file("b/run", "bad"),
        file("push-manager/push-manager", "bad"),
        file("./._a", "from a Mac"),
        link("latest", "/etc"),
        other("pax_global_header", b'g', b"19 comment=whatever\n"),
        file("a/last", "x"),
    ]));
    assert_eq!(done.unwrap().skipped, 5);
    assert_eq!(
        all(&t.0.join("into")),
        ["a", "a/hack.json", "a/last", "a/run"]
    );
}

// W3
#[test]
fn bad_ones_are_refused_with_the_name() {
    let no = "a hard link to something that is no earlier file of the archive";
    let out = "a link to outside";
    for (name, why, bad) in [
        ("/a/x", "starts with /", vec![file("/a/x", "x")]),
        ("/data/up", "starts with /", vec![file("/data/up", "x")]),
        ("a/../../up", "has a ..", vec![file("a/../../up", "x")]),
        ("b/../a/x", "has a ..", vec![file("b/../a/x", "x")]),
        ("a/..", "has a ..", vec![dir("a/..")]),
        ("a/l", out, vec![link("a/l", "/etc/passwd")]),
        ("a/l", out, vec![link("a/l", "..")]),
        ("a/l", out, vec![link("a/l", "../b/hack.json")]),
        ("a/l", out, vec![link("a/l", "./.././a")]),
        ("a/d/l", out, vec![link("a/d/l", "../../x")]),
        ("a/l", out, vec![link("a/l", "")]),
        // d leads to a, so d/.. is outside
        (
            "a/b/l",
            out,
            vec![link("a/b/d", ".."), link("a/b/l", "d/../x")],
        ),
        (
            "a/l/up",
            "its path goes through a link",
            vec![link("a/l", "run"), file("a/l/up", "x")],
        ),
        (
            "a/l/x",
            "its path goes through a link",
            vec![dir("a/d"), link("a/l", "d"), file("a/l/x", "x")],
        ),
        (
            "a/run/x",
            "its path goes through a file",
            vec![file("a/run/x", "x")],
        ),
        ("a/h", no, vec![hard("a/h", "b/run")]),
        ("a/h", no, vec![hard("a/h", "/etc/passwd")]),
        ("a/h", no, vec![hard("a/h", "a/../b/run")]),
        (
            "a/h",
            no,
            vec![hard("a/h", "a/later"), file("a/later", "x")],
        ),
        ("a/h", no, vec![dir("a/d"), hard("a/h", "a/d")]),
        ("a/h", no, vec![link("a/l", "run"), hard("a/h", "a/l")]),
        (
            "a/h",
            no,
            vec![
                dir("a/d"),
                file("a/d/x", "x"),
                link("a/l", "d"),
                hard("a/h", "a/l/x"),
            ],
        ),
        (
            "a/null",
            "not a file, folder or link",
            vec![other("a/null", b'3', b"")],
        ),
        (
            "a/disk",
            "not a file, folder or link",
            vec![other("a/disk", b'4', b"")],
        ),
        (
            "a/pipe",
            "not a file, folder or link",
            vec![other("a/pipe", b'6', b"")],
        ),
        (
            "b/pipe",
            "not a file, folder or link",
            vec![other("b/pipe", b'6', b"")],
        ),
        (
            "a/x",
            "not a file, folder or link",
            vec![other("a/x", b'V', b"")],
        ),
        ("a", "not a folder", vec![file("a", "x")]),
        ("a", "not a folder", vec![link("a", "a")]),
        (
            "a/d",
            "comes twice, first as a folder with something in it",
            vec![file("a/d/x", "x"), file("a/d", "x")],
        ),
        ("a/\\n", "a link to outside", vec![link("a/\n", "/")]),
    ] {
        let (_t, done) = try_unpack(&and(bad));
        assert_eq!(done, Err(format!("{name}: {why}")));
    }
    let deep = format!("a/{}x", "d/".repeat(DEEP));
    let (_t, done) = try_unpack(&and(vec![file(&deep, "x")]));
    assert!(done.unwrap_err().ends_with(": more than 40 folders deep"));
}

#[test]
fn limits() {
    let into = Folder::new();
    let with = |data: &[u8], limits| {
        let t = Folder::new();
        unpack(data, "a", &t.0, limits, DISK)
    };
    // zeros: small file, big content
    let bomb = [file("a/x", &"\0".repeat(2 << 20))];
    let why = with(&archive(&bomb), LIMITS).unwrap_err();
    assert!(why.contains("it unpacks to too much"), "{why}");
    // after the end of the archive
    let mut more = tar(&good());
    more.resize(2 << 20, 0);
    let why = with(&gzip(&more, 6), LIMITS).unwrap_err();
    assert!(why.contains("it unpacks to too much"), "{why}");
    // a name that would fill the memory
    let big = Limits {
        bytes: 1 << 40,
        entries: 100,
    };
    for kind in [b'L', b'K', b'x'] {
        let name = [other("name", kind, &vec![b'n'; 3 << 20])];
        let why = with(&archive(&name), Limits { ..big }).unwrap_err();
        assert!(why.contains("a header is too big"), "{why}");
    }
    let many: Vec<_> = (0..101).map(|n| file(&format!("b/{n}"), "")).collect();
    let why = with(&archive(&many), LIMITS).unwrap_err();
    assert_eq!(why, "it has more than 100 entries");
    assert!(with(&archive(&many[1..]), LIMITS).is_ok());
    drop(into);
}

/// 512 bytes in the archive, `size` when it is read. pax: the newer kinds, a header before a file.
fn holes(name: &str, size: u64, pax: bool) -> Vec<u8> {
    let mut header = tar::Header::new_gnu();
    header.set_path(name).unwrap();
    header.set_size(512);
    header.set_mode(0o644);
    let mut out = Vec::new();
    if pax {
        let line = " GNU.sparse.realsize=512\n";
        let line = format!("{}{line}", line.len() + 2);
        out.extend(block(b"pax", b'x', line.len(), b"", 0o644));
        out.extend(line.as_bytes());
        out.resize(1024, 0);
    } else {
        header.set_entry_type(EntryType::GNUSparse);
        let gnu = header.as_gnu_mut().unwrap();
        gnu.set_real_size(size);
        gnu.sparse[0].set_offset(0);
        gnu.sparse[0].set_length(512);
        gnu.sparse[1].set_offset(size);
        gnu.sparse[1].set_length(0);
    }
    header.set_cksum();
    out.extend(header.as_bytes());
    out.extend([b'x'; 512]);
    out
}

// W3
#[test]
fn a_file_with_holes_is_refused() {
    for name in ["a/holes", "b/holes"] {
        for (size, pax) in [(4096, false), (1 << 62, false), (0, true)] {
            let data = [tar(&good()), holes(name, size, pax), vec![0; 1024]];
            let mut data = data.concat();
            let end = tar(&good()).len() - 1024; // the end comes later
            data.drain(end..end + 1024);
            let data = gzip(&data, 6);
            let done = soon(move || unpack(&data[..], "a", &Folder::new().0, LIMITS, DISK));
            let why = format!("{name}: a file with holes");
            assert_eq!(done, Err(why), "{size} {pax}");
        }
    }
}

#[test]
fn a_big_file_is_no_big_header() {
    let data = archive(&[file("a/x", &"\0".repeat(3 * HEADERS as usize))]);
    let big = Limits {
        bytes: 1 << 24,
        entries: 9,
    };
    let done = unpack(&data[..], "a", &Folder::new().0, big, DISK).unwrap();
    assert_eq!(done.bytes, 3 * HEADERS);
}

// W22
#[test]
fn it_asks_for_space_again_and_again() {
    let big = Limits {
        bytes: 1 << 30,
        entries: 2000,
    };
    let part = "\0".repeat(ROOM_BYTES as usize / 4 + 1);
    let small: Vec<_> = (0..9).map(|n| file(&format!("a/{n}"), &part)).collect();
    let many: Vec<_> = (0..1025).map(|n| file(&format!("a/{n}"), "")).collect();
    for (what, entries, times) in [
        ("one big file", vec![file("a/x", &part.repeat(17))], 4),
        ("small ones", small, 2),
        ("empty ones", many, 4),
        ("beside", vec![file("b/x", &part.repeat(9))], 2),
    ] {
        let data = archive(&entries);
        let asked = Cell::new(0);
        let room = || {
            asked.set(asked.get() + 1);
            Ok(())
        };
        let t = Folder::new();
        unpack(&data[..], "a", &t.0, big, asks(&room)).unwrap();
        assert_eq!(asked.get(), times, "{what}");
        let t = Folder::new();
        let full = || Err(io::Error::other("full"));
        let why = unpack(&data[..], "a", &t.0, big, asks(&full)).unwrap_err();
        assert!(why.contains("full") && !why.contains("broken"), "{why}");
    }
}

/// Else Live's own writes wait.
#[test]
fn little_waits_for_the_disk() {
    let many = Limits {
        bytes: 1 << 30,
        entries: 20_000,
    };
    let mib = "\0".repeat(1 << 20);
    let each = |n: usize, text: &str| -> Vec<_> {
        (0..n).map(|n| file(&format!("a/{n}"), text)).collect()
    };
    let (one, all) = (true, false); // file, or whole disk
    let mut small_first = each(9, &mib);
    small_first.push(file("a/x", &mib.repeat(24)));
    for (what, entries, want) in [
        ("little", each(15, &mib), vec![]),
        (
            "one big file",
            vec![file("a/x", &mib.repeat(40))],
            vec![all, one],
        ),
        ("many of 1 MiB", each(40, &mib), vec![all, all]),
        ("empty ones", each(9000, ""), vec![all, all]),
        ("small ones, then a big one", small_first, vec![all, one]),
        ("beside", vec![file("b/x", &mib.repeat(40))], vec![]),
    ] {
        let (t, synced) = (Folder::new(), RefCell::new(Vec::new()));
        let disk = Disk {
            room: &|| Ok(()),
            sync: &|file| {
                synced.borrow_mut().push(file.is_some());
                Ok(())
            },
        };
        unpack(&archive(&entries)[..], "a", &t.0, many, disk).unwrap();
        assert_eq!(synced.into_inner(), want, "{what}");
    }
    let disk = Disk {
        sync: &|_| Err(io::Error::other("no disk")),
        ..DISK
    };
    let big = archive(&each(16, &mib));
    let why = unpack(&big[..], "a", &Folder::new().0, many, disk).unwrap_err();
    assert!(why.ends_with("no disk"), "{why}");
}

/// A folder counts too, also one that only the name of a file asks for.
#[test]
fn folders_that_no_entry_names() {
    let deep = |n| file(&format!("a/{n}/{}x", "d/".repeat(8)), "");
    for (files, fits) in [(10, true), (11, false)] {
        // each: 9 folders and itself. The first one makes "a" too
        let entries: Vec<_> = (0..files).map(deep).collect();
        let most = Limits {
            entries: 101,
            ..LIMITS
        };
        let (t, asked) = (Folder::new(), Cell::new(0));
        let room = || {
            asked.set(asked.get() + 1);
            Ok(())
        };
        let done = unpack(&archive(&entries)[..], "a", &t.0, most, asks(&room));
        match fits {
            true => assert_eq!(all(&t.0).len(), 101),
            false => assert!(done.unwrap_err().ends_with("it has more than 101 entries")),
        }
    }
    let entries: Vec<_> = (0..60).map(deep).collect();
    let many = Limits {
        entries: 1000,
        ..LIMITS
    };
    let full = || Err(io::Error::other("full"));
    let why = unpack(
        &archive(&entries)[..],
        "a",
        &Folder::new().0,
        many,
        asks(&full),
    )
    .unwrap_err();
    assert!(why.ends_with("full"), "{why}");
}

#[test]
fn a_folder_that_comes_twice() {
    let t = Folder::new();
    let all = and(vec![
        dir("a/d").mode(0o700),
        dir("a/d/sub").mode(0o711),
        file("a/d/sub/x", "x"),
        dir("a/d").mode(0),
    ]);
    unpack(&archive(&all)[..], "a", &t.0, LIMITS, DISK).unwrap();
    let d = t.0.join("a/d");
    assert_eq!(fs::metadata(&d).unwrap().mode() & 0o777, 0);
    fs::set_permissions(&d, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fs::metadata(d.join("sub")).unwrap().mode() & 0o777, 0o711);
}

// swapped after we looked
#[test]
fn a_link_is_never_opened_as_a_folder() {
    let t = Folder::new();
    tree(&t.0, &[("a/b", "")]);
    symlink(t.0.join("a"), t.0.join("link")).unwrap();
    let dir = rustix::fs::open(&t.0, FOLDER, Mode::empty()).unwrap();
    assert!(folder(&dir, OsStr::new("a")).is_ok());
    assert!(folder(&dir, OsStr::new("link")).is_err());
}

#[test]
fn broken_files() {
    let whole = archive(&and(vec![file("a/noise", &"some text ".repeat(5000))]));
    let mut changed = whole.clone();
    let at = whole.len() - 6; // the check
    changed[at] ^= 1;
    let after = [&whole[..], b"more"].concat();
    for bad in [
        &whole[..whole.len() / 2],
        &whole[..whole.len() - 1],
        &changed,
        &after,
        b"",
        b"<html>",
    ] {
        let t = Folder::new();
        let why = unpack(bad, "a", &t.0, LIMITS, DISK).unwrap_err();
        assert!(
            why.starts_with("it is broken (") || why.starts_with("a/"),
            "{why}"
        );
    }
    let t = Folder::new();
    unpack(&whole[..], "a", &t.0, LIMITS, DISK).unwrap();
}

/// Each one gives an error or a tree that stays in its folder.
#[test]
fn ten_thousand_changed_ones() {
    std::thread::scope(|s| {
        for seed in 1..=8 {
            s.spawn(move || changed_ones(1250, seed));
        }
    });
}

fn changed_ones(count: usize, seed: u64) {
    let entries = [
        dir("a"),
        file("a/hack.json", "{}"),
        dir("a/d"),
        link("a/d/l", "../run"),
        file("a/run", "run"),
        hard("a/h", "a/run"),
        file(&format!("a/{}", "n".repeat(101)), "x"),
    ];
    let good = tar(&entries);
    let packed = gzip(&good, 0);
    let t = Folder::new();
    let (into, mut state) = (t.0.join("into"), 0x2026_1223_u64 * seed);
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    let mut fine = 0;
    for n in 0..count {
        let data = if n % 10 == 0 {
            let mut data = packed.clone();
            let at = random(data.len());
            data[at] = random(256) as u8;
            data
        } else {
            // in a header, with a right sum: else nothing looks at it
            let mut data = good.clone();
            for _ in 0..=random(3) {
                let heads: Vec<_> = (0..data.len() - 1024).step_by(512).collect();
                let head = heads[random(heads.len())];
                let place = [
                    random(100),
                    100 + random(8),
                    124 + random(12),
                    156,
                    157 + random(100),
                ];
                let to = *b"/./.a.\0l5210xLKgS7 \xff".get(random(20)).unwrap();
                data[head + place[random(5)]] = to;
                let mut sum = tar::Header::from_byte_slice(&data[head..head + 512]).clone();
                sum.set_cksum();
                data[head..head + 512].copy_from_slice(sum.as_bytes());
            }
            gzip(&data, 0)
        };
        fs::create_dir(&into).unwrap();
        fine += usize::from(unpack(&data[..], "a", &into, LIMITS, DISK).is_ok());
        assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1, "{n}");
        look(&into, &into);
        fs::remove_dir_all(&into).unwrap();
    }
    assert!(
        (count / 20..count * 19 / 20).contains(&fine),
        "{fine} were fine: the changes test nothing"
    );
}

/// No link that leads outside, nothing but files, folders and links.
fn look(dir: &Path, root: &Path) {
    let _ = fs::set_permissions(dir, Permissions::from_mode(0o755));
    let root = fs::canonicalize(root).unwrap();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let kind = entry.file_type().unwrap();
        assert!(kind.is_dir() || kind.is_file() || kind.is_symlink());
        if kind.is_symlink() {
            let to = fs::canonicalize(entry.path());
            assert!(
                to.is_err() || to.unwrap().starts_with(root.join("a")),
                "{entry:?}"
            );
        }
        if kind.is_dir() {
            look(&entry.path(), &root);
        }
    }
}

// --- place ---

fn tree(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let at = dir.join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }
}

fn text(at: PathBuf) -> String {
    fs::read_to_string(at).unwrap()
}

#[test]
fn over_the_old_version() {
    let t = Folder::new();
    let (new, old) = (t.0.join("new"), t.0.join("hacks/a"));
    tree(
        &new,
        &[
            ("hack.json", "2"),
            ("run", "2"),
            ("ui/page", "2"),
            ("lib/deep/x", "2"),
            ("was/x", "2"),
            ("fresh/x", "2"),
        ],
    );
    tree(
        &old,
        &[
            ("hack.json", "1"),
            ("run", "1"),
            ("ui/page", "1"),
            ("ui/mine", "1"),
            ("was", "1"),
            ("settings.json", "1"),
        ],
    );
    tree(&t.0, &[("victim/x", "mine")]);
    symlink(t.0.join("victim"), old.join("lib")).unwrap();
    fs::remove_file(old.join("run")).unwrap();
    symlink(t.0.join("victim/x"), old.join("run")).unwrap();
    fs::set_permissions(new.join("ui"), Permissions::from_mode(0o700)).unwrap();
    place(&new, &old, STEPS).unwrap();
    assert_eq!(text(old.join("hack.json")), "1");
    finish(&new, &old, STEPS).unwrap();
    for (name, want) in [
        ("hack.json", "2"),
        ("run", "2"),
        ("ui/page", "2"),
        ("ui/mine", "1"),
        ("lib/deep/x", "2"),
        ("was/x", "2"),
        ("fresh/x", "2"),
        ("settings.json", "1"),
    ] {
        assert_eq!(text(old.join(name)), want, "{name}");
    }
    assert!(fs::symlink_metadata(old.join("run")).unwrap().is_file());
    assert!(real_folder(&old.join("lib")));
    assert_eq!(fs::metadata(old.join("ui")).unwrap().mode() & 0o777, 0o700);
    assert_eq!(all(&t.0.join("victim")), ["x"]);
    assert_eq!(text(t.0.join("victim/x")), "mine");
}

/// Each changed folder, or the whole disk once. All files are there before, hack.json is not.
#[test]
fn many_changed_folders_are_one_sync() {
    for (n, want) in [
        (MANY - 1, vec![false; MANY]),
        (MANY, vec![true]),
        (4000, vec![true]),
    ] {
        let t = Folder::new();
        let (new, old) = (t.0.join("new"), t.0.join("a"));
        let names: Vec<_> = (0..n).map(|n| format!("{n}/x")).collect();
        for (dir, version) in [(&new, "2"), (&old, "1")] {
            let mut files: Vec<_> = names.iter().map(|n| (n.as_str(), version)).collect();
            files.push(("hack.json", version));
            tree(dir, &files);
        }
        let (synced, json) = (RefCell::new(Vec::new()), Cell::new("1"));
        let steps = Steps {
            sync: &|_, whole| {
                assert!(names.iter().all(|n| text(old.join(n)) == "2"));
                assert_eq!(text(old.join("hack.json")), json.get());
                synced.borrow_mut().push(whole);
                Ok(())
            },
            ..STEPS
        };
        place(&new, &old, steps).unwrap();
        assert_eq!(synced.take(), want, "{n}");
        json.set("2");
        finish(&new, &old, steps).unwrap();
        assert_eq!(synced.take(), [false]);
        let steps = Steps {
            sync: &|_, _| Err(io::Error::other("no disk")),
            ..STEPS
        };
        tree(&new, &[("0/x", "3")]);
        let not = place(&new, &old, steps).unwrap_err();
        assert!(not.changed && not.why.ends_with("no disk"), "{}", not.why);
    }
}

#[test]
fn a_first_version_and_one_that_is_a_link() {
    let t = Folder::new();
    let (new, to) = (t.0.join("new"), t.0.join("a"));
    tree(&new, &[("hack.json", "1")]);
    place(&new, &to, STEPS).unwrap();
    finish(&new, &to, STEPS).unwrap();
    assert_eq!(text(to.join("hack.json")), "1");
    assert!(!new.exists());
    let away = t.0.join("away");
    fs::rename(&to, &away).unwrap();
    symlink(&away, &to).unwrap();
    tree(&new, &[("hack.json", "2")]);
    place(&new, &to, STEPS).unwrap();
    finish(&new, &to, STEPS).unwrap();
    assert_eq!(
        (text(to.join("hack.json")), text(away.join("hack.json"))),
        ("2".into(), "1".into())
    );
}

#[test]
fn a_folder_in_the_way_changes_nothing() {
    let t = Folder::new();
    let (new, old) = (t.0.join("new"), t.0.join("a"));
    tree(&new, &[("hack.json", "2"), ("a", "2"), ("ui/lib", "2")]);
    tree(
        &old,
        &[("hack.json", "1"), ("a", "1"), ("ui/lib/mine", "1")],
    );
    let why = place(&new, &old, STEPS).unwrap_err();
    let want = "a/ui/lib is a folder, and a file in the new version. Nothing was changed";
    assert_eq!((why.why.as_str(), why.changed), (want, false));
    assert_eq!(text(old.join("a")), "1");
    assert_eq!(all(&new).len(), 4);
}

// root can write all the same
#[test]
fn an_error_says_if_something_is_new() {
    for (locked, changed) in [("a", false), ("x", true)] {
        let t = Folder::new();
        let (new, old) = (t.0.join("new"), t.0.join("old"));
        tree(&new, &[("hack.json", "2"), ("a/y", "2"), ("x/y", "2")]);
        tree(&old, &[("hack.json", "1"), ("a/y", "1"), ("x/y", "1")]);
        fs::set_permissions(old.join(locked), Permissions::from_mode(0o555)).unwrap();
        if let Err(not) = place(&new, &old, STEPS) {
            assert_eq!(not.changed, changed, "{locked}");
        }
        assert_eq!(text(old.join("hack.json")), "1");
        fs::set_permissions(old.join(locked), Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn give_follows_no_link() {
    let t = Folder::new();
    let me = fs::metadata(&t.0).unwrap();
    tree(&t.0, &[("a/b/c", ""), ("victim/x", "")]);
    symlink(t.0.join("victim"), t.0.join("a/link")).unwrap();
    symlink("/nowhere", t.0.join("a/b/nowhere")).unwrap();
    symlink("loop", t.0.join("a/loop")).unwrap(); // who follows it gets an error
    pipe(&t.0.join("a/pipe"));
    give(&t.0.join("a"), me.uid(), me.gid()).unwrap();
    give(&t.0.join("a/b/c"), me.uid(), me.gid()).unwrap();
    assert!(give(&t.0.join("gone"), me.uid(), me.gid()).is_err());
    if me.uid() == 0 {
        give(&t.0.join("a"), 1000, 100).unwrap();
        let owner = |name: &str| {
            let m = fs::symlink_metadata(t.0.join(name)).unwrap();
            (m.uid(), m.gid())
        };
        for name in ["a", "a/b", "a/b/c", "a/link", "a/b/nowhere", "a/pipe"] {
            assert_eq!(owner(name), (1000, 100), "{name}");
        }
        assert_eq!((owner("victim"), owner("victim/x")), ((0, 0), (0, 0)));
    }
}
