use super::sound::tests::Random;
use super::*;
use crate::tests::go::Folder as Temp;
use std::fs::{self, File};
use std::io::{Seek, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

fn folder(path: &Path) -> Folder {
    OwnedFd::from(File::open(path).unwrap()).into()
}

fn roots(at: &Path) -> Roots {
    Roots::for_tests(&[at])
}

/// Writes the ZIP of `from` to a file.
fn zip(from: &Path, to: &Path) -> Result<(), Refused> {
    let roots = roots(from);
    let mut zip = Zip::new(folder(from), from.into())?;
    let mut file = File::create(to).unwrap();
    loop {
        let piece = zip.next(&roots, 512 << 10)?.data.clone();
        if piece.is_empty() {
            return Ok(());
        }
        let list = piece.ends_with(&[0, 0]); // is in one
        assert!(list || piece.len() < 1100 << 10, "{}", piece.len());
        file.write_all(&piece).unwrap();
    }
}

/// What Python sees: each name with its size, and all sums are right.
#[track_caller]
fn python(zip: &Path) -> String {
    let code = "import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    bad = z.testzip()
    all = z.infolist()
    print(bad, len(all), sum(i.file_size for i in all))
    for i in all[:20]: print(ascii(i.filename), i.file_size)";
    let out = Command::new("python3")
        .args(["-I", "-c", code])
        .arg(zip)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[track_caller]
fn unzip(zip: &Path) {
    let out = Command::new("unzip").arg("-tqq").arg(zip).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn a_folder() {
    let t = Temp::new();
    let set = t.0.join("set");
    fs::create_dir_all(set.join("a/b")).unwrap();
    fs::create_dir_all(set.join("nothing/in it")).unwrap();
    let noise: Vec<u8> = (0..1_000_000u32)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    fs::write(set.join("a/b/noise"), &noise).unwrap();
    fs::write(set.join("a/zeros"), vec![0; 3_000_000]).unwrap();
    fs::write(set.join("empty"), "").unwrap();
    fs::write(set.join("ä.wav"), "umlaut").unwrap();
    fs::write(set.join(OsStr::from_bytes(b"\xff.wav")), "no text").unwrap();
    symlink("empty", set.join("link")).unwrap();
    symlink("a", set.join("to-folder")).unwrap();
    symlink("none", set.join("broken")).unwrap();
    symlink("/etc/passwd", set.join("out")).unwrap();
    symlink("loop", set.join("loop")).unwrap();
    symlink("empty/x", set.join("no-folder")).unwrap();
    symlink("x".repeat(300), set.join("too-long")).unwrap();
    let to = t.0.join("x.zip");
    zip(&set, &to).unwrap();
    let want = "None 6 4000013\n'a/b/noise' 1000000\n'a/zeros' 3000000\n'empty' 0\n'link' 0\n'\\xe4.wav' 6\n'\\xa0.wav' 7\n";
    assert_eq!(python(&to), want);
    unzip(&to);
    assert!(fs::metadata(&to).unwrap().len() < 1_100_000);
    let code = "import sys, zipfile
sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read('a/b/noise'))";
    let out = Command::new("python3")
        .args(["-I", "-c", code])
        .arg(&to)
        .output()
        .unwrap();
    assert!(out.stdout == noise);
}

/// The test above again, as a program: what it leaves out is in the log.
#[test]
fn what_is_left_out_is_in_the_log() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "files::zip::tests::a_folder", "--nocapture"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let log = String::from_utf8(out.stderr).unwrap();
    for (name, why) in [
        ("broken", "not found"),
        ("loop", "loop: Too many levels of symbolic links"),
        ("no-folder", "no-folder: Not a directory"),
        ("out", LINK_OUT),
        ("to-folder", NOT_PLAIN),
        ("too-long", "too-long: File name too long"),
    ] {
        let line = format!("ZIP: left out {name}: {why}\n");
        assert!(log.contains(&line), "{line}{log}");
    }
    assert_eq!(log.matches("left out").count(), 6, "{log}");
}

/// A link to a file that is there and cannot be opened: no ZIP without it.
#[test]
fn a_good_link_is_never_left_out() {
    // plain files that nobody can read, not even root
    let all = ["vm/compact_memory", "net/ipv4/route/flush"];
    let file = all.map(|f| Path::new("/proc/sys").join(f));
    let file = file.iter().find(|f| f.exists()).unwrap();
    let t = Temp::new();
    let set = t.0.join("set");
    fs::create_dir(&set).unwrap();
    fs::write(set.join("a"), "a").unwrap();
    symlink(file, set.join("link")).unwrap();
    let roots = Roots::for_tests(&[&set, Path::new("/proc/sys")]);
    let mut zip = Zip::new(folder(&set), set).unwrap();
    let e = zip.next(&roots, 1000).err().unwrap();
    assert_eq!((e.status.as_u16(), &*e.text), (403, "forbidden"));

    let name = OsStr::new("x");
    for e in [Errno::IO, Errno::MFILE, Errno::ACCESS, Errno::NOMEM] {
        assert!(!means_nothing(name, &fault(name, e)), "{e}");
    }
    assert!(!means_nothing(name, &super::super::place::changed()));
}

/// Noise is not packed, and the silence in it is.
#[test]
fn noise_goes_in_as_it_is() {
    let t = Temp::new();
    fs::create_dir(t.0.join("set")).unwrap();
    let mut n = 1u64;
    let mut noise = |size: usize| {
        let mut next = || {
            n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (n >> 40) as u8
        };
        (0..size).map(|_| next()).collect::<Vec<u8>>()
    };
    let all = [
        noise(3_000_001),
        vec![0; 19_000_000],
        noise(70_000),
        vec![5; 200_000],
    ]
    .concat();
    fs::write(t.0.join("set/x"), &all).unwrap();
    fs::write(t.0.join("set/y"), noise(65_536)).unwrap();
    let to = t.0.join("x.zip");
    zip(&t.0.join("set"), &to).unwrap();
    assert_eq!(python(&to), "None 2 22335537\n'x' 22270001\n'y' 65536\n");
    unzip(&to);
    let size = fs::metadata(&to).unwrap().len();
    assert!((3_130_000..3_300_000).contains(&size), "{size}");
}

/// 16 bits, two channels: tones that get quieter, a little noise, then silence.
fn sound(seconds: usize, r: &mut Random) -> Vec<u8> {
    let mut out = Vec::new();
    for n in 0..seconds * 48_000 {
        let at = (n % 48_000) as f32 / 48_000.0;
        let wave = |tone: f32| (at * tone).sin() * (-6.0 * at).exp() * 9000.0;
        let noise = (r.next() >> 40) as i16 % 20;
        for tone in [700.0, 1130.0] {
            let now = (wave(tone) + wave(tone * 2.7)) as i16 + noise;
            out.extend((if at < 0.8 { now } else { 0 }).to_le_bytes());
        }
    }
    out
}

fn text(size: usize, r: &mut Random) -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < size {
        out.extend(format!("<Clip Id=\"{}\" Name=\"Kick\" />\n", r.next() % 5000).as_bytes());
    }
    out.truncate(size);
    out
}

fn noise(size: usize, r: &mut Random) -> Vec<u8> {
    (0..size).map(|_| (r.next() >> 20) as u8).collect()
}

/// Each kind of block goes its own way.
#[test]
fn ways() {
    let r = &mut Random(4);
    let mut look = Look::new();
    let mut way = |data: &[u8]| {
        look.blocks = 0;
        look.at(&data[..BLOCK.min(data.len())])
    };
    assert_eq!(way(&sound(3, r)), Way::Sound);
    assert_eq!(way(&text(BLOCK, r)), Way::Search);
    assert_eq!(way(&noise(BLOCK, r)), Way::Plain);
    assert_eq!(way(&vec![0; BLOCK]), Way::Sound);
    assert_eq!(way(&noise(1000, r)), Way::Search);
    let mut half = noise(BLOCK, r);
    half[BLOCK / 2..].fill(0);
    assert_ne!(way(&half), Way::Plain);
}

/// All ways after each other in one file, with ends at and beside the end of a block.
#[test]
fn ways_one_after_the_other() {
    let t = Temp::new();
    let set = t.0.join("set");
    fs::create_dir(&set).unwrap();
    let r = &mut Random(5);
    let (sound, text, noise) = (sound(8, r), text(3 * BLOCK, r), noise(3 * BLOCK, r));
    let zeros = vec![0; 2 * BLOCK];
    fs::write(set.join("0.wav"), &sound).unwrap();
    let mut all = sound.len();
    for n in 1..60 {
        let mut data = Vec::new();
        for _ in 0..=r.next() % 6 {
            // the look tries each fourth block only: so also the wrong way comes
            let from = [&sound, &text, &noise, &zeros][r.next() as usize % 4];
            let near = [0, 1, BLOCK - 1, r.next() as usize % BLOCK][r.next() as usize % 4];
            data.extend(&from[..BLOCK + near]);
        }
        all += data.len();
        fs::write(set.join(format!("{n}.wav")), &data).unwrap();
    }
    let to = t.0.join("x.zip");
    zip(&set, &to).unwrap();
    assert!(python(&to).starts_with(&format!("None 60 {all}\n")));
    unzip(&to);
    let code = "import sys, zipfile, pathlib
z = zipfile.ZipFile(sys.argv[1])
print(all(z.read(n) == pathlib.Path(sys.argv[2], n).read_bytes() for n in z.namelist()))";
    let mut same = Command::new("python3");
    let same = same.args(["-I", "-c", code]).arg(&to).arg(&set).output();
    assert_eq!(same.unwrap().stdout, b"True\n");
}

/// Smaller than what a search for repeats at level 1 does.
#[test]
fn sound_gets_small() {
    let t = Temp::new();
    fs::create_dir(t.0.join("set")).unwrap();
    let data = sound(20, &mut Random(6));
    fs::write(t.0.join("set/kick.wav"), &data).unwrap();
    let to = t.0.join("x.zip");
    zip(&t.0.join("set"), &to).unwrap();
    unzip(&to);
    assert_eq!(python(&to), "None 1 3840000\n'kick.wav' 3840000\n");
    let size = fs::metadata(&to).unwrap().len() as usize;
    let mut fast = Vec::with_capacity(data.len() * 2);
    let mut packer = Compress::new(Compression::fast(), false);
    packer
        .compress_vec(&data, &mut fast, FlushCompress::Finish)
        .unwrap();
    assert!(
        size < data.len() * 3 / 4 && size < fast.len() * 103 / 100,
        "{size} {}",
        fast.len()
    );
}

#[test]
fn nothing_in_it() {
    let t = Temp::new();
    fs::create_dir(t.0.join("set")).unwrap();
    zip(&t.0.join("set"), &t.0.join("x.zip")).unwrap();
    assert_eq!(python(&t.0.join("x.zip")), "None 0 0\n");
}

/// Over 65,535 files.
#[test]
fn long_numbers() {
    let t = Temp::new();
    let set = t.0.join("set");
    for n in 0..66 {
        fs::create_dir_all(set.join(n.to_string())).unwrap();
        for m in 0..1000 {
            File::create(set.join(format!("{n}/{m}"))).unwrap();
        }
    }
    zip(&set, &t.0.join("x.zip")).unwrap();
    assert!(python(&t.0.join("x.zip")).starts_with("None 66000 0\n"));
    unzip(&t.0.join("x.zip"));
}

/// A file with a hole over 4 GB between small ones. All 4 GB go through the packer, which takes
/// minutes in a test build. `numbers_of_a_file` and `far_behind` check the long numbers each time,
/// without the bytes.
#[test]
#[ignore = "4 GB: make test-rust-long, before a release"]
fn slow_long_numbers_of_a_big_file() {
    let t = Temp::new();
    let big = t.0.join("big");
    fs::create_dir(&big).unwrap();
    fs::write(big.join("a"), "a").unwrap();
    let mut hole = File::create(big.join("b")).unwrap();
    hole.seek(io::SeekFrom::Start((4 << 30) + 5)).unwrap();
    hole.write_all(b"end").unwrap();
    fs::write(big.join("c"), "c").unwrap();
    zip(&big, &t.0.join("y.zip")).unwrap();
    let want = "None 3 4294967306\n'a' 1\n'b' 4294967304\n'c' 1\n";
    assert_eq!(python(&t.0.join("y.zip")), want);
    unzip(&t.0.join("y.zip"));
}

/// 65,535 is the number that says: look at the long one.
#[test]
fn how_many_files_need_long_numbers() {
    for (n, long) in [(65_534, false), (65_535, true)] {
        let (mut writer, mut out) = (Writer::new(), Vec::new());
        for i in 0..n {
            writer.file(format!("{i}").into(), 0, &mut out);
            writer.end(&mut out).unwrap();
        }
        writer.finish(&mut out);
        let end = &out[out.len() - 98..];
        assert_eq!(end.windows(4).any(|w| w == b"PK\x06\x06"), long, "{n}");
        let t = Temp::new();
        fs::write(t.0.join("x.zip"), &out).unwrap();
        assert!(python(&t.0.join("x.zip")).starts_with(&format!("None {n} 0\n")));
    }
}

/// Names have 16 bits for their length. Refused before the first byte. Here the limit is 1000.
#[test]
fn a_name_that_is_too_long() {
    let t = Temp::new();
    let deep = |last: usize| [&vec!["x".repeat(200); 4].join("/"), "/", &"y".repeat(last)].concat();
    let set = t.0.join("set");
    fs::create_dir_all(set.join(deep(196)).parent().unwrap()).unwrap();
    fs::write(set.join(deep(196)), "").unwrap();
    zip(&set, &t.0.join("x.zip")).unwrap();
    fs::write(set.join(deep(197)), "").unwrap();
    let e = Zip::new(folder(&set), set.clone()).err().unwrap();
    assert_eq!(e.status.as_u16(), 409);
    assert!(
        e.text.ends_with("make its name too long for a ZIP."),
        "{}",
        e.text
    );
}

/// A file that begins after 4 GB of the ZIP, and the list too. Python only: the numbers are right.
#[test]
fn far_behind() {
    let t = Temp::new();
    let mut writer = Writer::new();
    let mut out = Vec::new();
    let mut file = File::create(t.0.join("x.zip")).unwrap();
    writer.file(b"first".into(), 5, &mut out);
    writer.data(b"first", &mut out).unwrap();
    writer.end(&mut out).unwrap();
    file.write_all(&out).unwrap();
    // as if much had come between them
    let far = 5 << 30;
    file.seek(io::SeekFrom::Start(far)).unwrap();
    writer.at = far;
    out.clear();
    writer.file(b"last".into(), 4, &mut out);
    writer.data(b"last", &mut out).unwrap();
    writer.end(&mut out).unwrap();
    writer.finish(&mut out);
    file.write_all(&out).unwrap();
    assert_eq!(
        python(&t.0.join("x.zip")),
        "None 2 9\n'first' 5\n'last' 4\n"
    );
}

fn number(from: &[u8], at: usize, bytes: usize) -> u64 {
    let part = from[at..at + bytes].iter().rev();
    part.fold(0, |n, b| n << 8 | u64::from(*b))
}

/// The numbers after the data and in the list, read by hand: most programs look only at the list.
#[test]
fn numbers_of_a_file() {
    let data = b"abcabcabcabcabcabcabcabcabcabcabc";
    let mut sum = Crc::new();
    sum.update(data);
    let sum = u64::from(sum.sum());
    for (size, at, long) in [
        (0, 0, false),
        (LONG - 1, 0, false),
        (LONG, 0, true),
        (0, LARGE - 1, false),
        (0, LARGE, true),
    ] {
        let mut writer = Writer::new();
        writer.at = at;
        let mut out = Vec::new();
        writer.file(b"x".into(), size, &mut out);
        let long_file = size >= LONG;
        assert_eq!(number(&out, 4, 2), if long_file { 45 } else { 20 });
        let begin = out.len();
        writer.data(data, &mut out).unwrap();
        writer.end(&mut out).unwrap();
        let wide = if long_file { 8 } else { 4 };
        let after = out.len() - 8 - 2 * wide;
        let packed = (after - begin) as u64;
        assert_eq!(&out[after..after + 4], b"PK\x07\x08");
        let got = [(4, 4), (8, wide), (8 + wide, wide)].map(|(i, n)| number(&out, after + i, n));
        assert_eq!(got, [sum, packed, 33]);

        let list = &writer.list;
        assert_eq!(list.len(), if long { 75 } else { 47 }, "{size} {at}");
        assert_eq!(number(list, 4, 2), 3 << 8 | if long { 45 } else { 20 });
        assert_eq!(number(list, 38, 4), 0o100_644 << 16);
        let places = [
            [(16, 4), (20, 4), (24, 4), (42, 4)],
            [(16, 4), (59, 8), (51, 8), (67, 8)],
        ];
        let got = places[usize::from(long)].map(|(i, n)| number(list, i, n));
        assert_eq!(got, [sum, packed, 33, at]);
        if long {
            assert_eq!([20, 24, 42].map(|i| number(list, i, 4)), [LARGE; 3]);
        }
    }
}

/// The packer fills all the room that it gets. Nothing may stay in it, also when the data ends just
/// then: it takes 4096 bytes at once, so it can only be at such a length.
#[test]
fn a_full_room() {
    let r = &mut Random(7);
    let all = (4096..=BLOCK).step_by(4096);
    for size in all.chain([3 * BLOCK - 997]) {
        let mut data = noise(size, r);
        data.iter_mut().for_each(|b| *b &= 127);
        let mut writer = Writer::new();
        writer.file(b"x".into(), 0, &mut Vec::new());
        let mut all = Vec::new();
        for block in data.chunks(BLOCK) {
            (writer.look.blocks, writer.look.last) = (1, Way::Search);
            let mut out = Vec::new(); // with no more room than asked for
            writer.data(block, &mut out).unwrap();
            assert!(writer.packs);
            all.extend(out);
        }
        let mut out = Vec::new();
        writer.pause(&mut out).unwrap();
        all.extend(out);
        all.extend([3, 0]);
        let mut back = Vec::new();
        let mut from = flate2::read::DeflateDecoder::new(&all[..]);
        from.read_to_end(&mut back).unwrap();
        assert!(back == data, "{} of {size}", back.len());
    }
}

/// `a` after the first piece: what is allowed, and what breaks off.
#[test]
fn a_file_that_is_written_to() {
    const SIZE: usize = 8 << 20;
    type Change = (&'static str, bool, fn(&Path));
    let changes: [Change; 8] = [
        ("nothing", true, |_| {}),
        ("a recording goes on", true, |a| {
            let mut a = File::options().append(true).open(a).unwrap();
            a.write_all(&[7; 5000]).unwrap();
        }),
        ("another name", true, |a| {
            fs::rename(a, a.with_extension("old")).unwrap()
        }),
        ("another mode", true, |a| {
            fs::set_permissions(a, fs::Permissions::from_mode(0o600)).unwrap()
        }),
        ("deleted", true, |a| fs::remove_file(a).unwrap()),
        ("other bytes, same size", false, |a| {
            fs::write(a, vec![9; SIZE]).unwrap()
        }),
        ("one byte", false, |a| {
            let mut a = File::options().write(true).open(a).unwrap();
            a.write_all(&[9]).unwrap();
        }),
        ("shorter, after it was read", false, |a| {
            fs::write(a, "").unwrap()
        }),
    ];
    for (what, good, change) in changes {
        let t = Temp::new();
        let set = t.0.join("set");
        fs::create_dir(&set).unwrap();
        fs::write(set.join("a"), vec![7; SIZE]).unwrap();
        // the clock of the kernel has steps
        std::thread::sleep(std::time::Duration::from_millis(30));
        let roots = roots(&set);
        let mut zip = Zip::new(folder(&set), set.clone()).unwrap();
        let mut out = zip.next(&roots, 1000).unwrap().data.clone();
        while what.starts_with("shorter") && zip.file.as_ref().is_some_and(|f| f.left > 0) {
            zip.next(&roots, 1).unwrap();
        }
        change(&set.join("a"));
        let end = loop {
            match zip.next(&roots, 512 << 10) {
                Ok(piece) if piece.data.is_empty() => break true,
                Ok(piece) => out.extend(&piece.data),
                Err(e) => {
                    assert_eq!(e.status.as_u16(), 409, "{what}");
                    assert_eq!(e.text, "a: This file was changed while we read it.");
                    break false;
                }
            }
        };
        assert_eq!(end, good, "{what}");
        if good {
            fs::write(t.0.join("x.zip"), &out).unwrap();
            assert_eq!(
                python(&t.0.join("x.zip")),
                format!("None 1 {SIZE}\n'a' {SIZE}\n")
            );
        }
    }
}

/// `unzip` writes names with accents right, and files that one can read.
#[test]
fn unzip_makes_the_files() {
    let t = Temp::new();
    let set = t.0.join("set");
    fs::create_dir_all(set.join("Größe")).unwrap();
    let names = ["Größe/é ñ 日本 🎹.wav", "plain.wav"];
    for name in names {
        fs::write(set.join(name), name).unwrap();
    }
    zip(&set, &t.0.join("x.zip")).unwrap();
    let out = Command::new("unzip")
        .args(["-q", "x.zip", "-d", "back"])
        .current_dir(&t.0)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for name in names {
        let path = t.0.join("back").join(name);
        assert_eq!(fs::read_to_string(&path).unwrap(), name);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o644);
    }
}

/// F3: not whole must not look whole.
#[test]
fn an_error_in_the_middle_is_one() {
    let t = Temp::new();
    type Change = (&'static str, fn(&Path));
    let change: [Change; 4] = [
        ("shorter", |set| {
            File::options()
                .write(true)
                .open(set.join("a"))
                .unwrap()
                .set_len(1000)
                .unwrap()
        }),
        ("file gone", |set| fs::remove_file(set.join("z")).unwrap()),
        ("folder gone", |set| {
            fs::remove_dir_all(set.join("m")).unwrap()
        }),
        ("file is a folder", |set| {
            fs::remove_file(set.join("z")).unwrap();
            fs::create_dir(set.join("z")).unwrap();
        }),
    ];
    for (what, change) in change {
        let set = t.0.join(what);
        fs::create_dir_all(set.join("m")).unwrap();
        fs::write(set.join("a"), vec![7; 40 << 20]).unwrap();
        fs::write(set.join("m/x"), "x").unwrap();
        fs::write(set.join("z"), "z").unwrap();
        let roots = roots(&set);
        let mut zip = Zip::new(folder(&set), set.clone()).unwrap();
        zip.next(&roots, 1000).unwrap();
        change(&set);
        let mut n = 0;
        let end = loop {
            n += 1;
            match zip.next(&roots, 256 << 10) {
                Ok(piece) if piece.data.is_empty() => break Ok(()),
                Ok(_) => assert!(n < 1000),
                Err(e) => break Err(e),
            }
        };
        assert!(end.is_err(), "{what}");
    }
}
