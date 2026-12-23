//! The Go tests of the shared files, and more: files that are cut, replaced and used at the same time.
//! Part of src/lib.rs, see Cargo.toml.

use crate::link::clock;
use crate::map::{fake, reserve};
use crate::mirror::from_wire;
use crate::{Filter, Mirror, NoHook, Pass, Screen};
use push_draw::{Frame, new_frame, to_wire};
use push_shm::*;
use rustix::io::Errno;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub const SCREEN: usize = 16 + TOTAL_BYTES;
pub const MIRRORED: usize = 16 + FRAME_BYTES;

/// A folder of its own, gone on drop.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        Self::in_dir(&std::env::temp_dir())
    }
    pub fn in_dir(dir: &Path) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Relaxed);
        let path = dir.join(format!("push-screen-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn frame(n: usize) -> Box<Frame> {
    let mut f = new_frame();
    for (i, b) in f.iter_mut().enumerate() {
        *b = (i * 11 + i / 256 + n * 5) as u8;
    }
    f
}

fn file(head: [u32; 4], size: usize) -> Vec<u8> {
    let mut f: Vec<u8> = head.iter().flat_map(|n| n.to_le_bytes()).collect();
    f.resize(size, 0);
    f
}
fn framebuf(mode: u32, seq: u32) -> Vec<u8> {
    file([SHM_MAGIC, SHM_VERSION, mode, seq], SCREEN)
}
fn mirror(raw: &Frame, seq: u32) -> Vec<u8> {
    let mut f = file([MIRROR_MAGIC, MIRROR_VERSION, seq, 0], 16);
    let mut wire = new_frame();
    to_wire(raw, &mut wire);
    f.extend(&wire[..]);
    f
}
fn midiflt() -> Vec<u8> {
    file([MIDI_FILT_MAGIC, 0, 0, 0], 16)
}

/// A new file with a new number, whole from the start.
fn put(path: &Path, bytes: &[u8]) {
    let new = path.with_extension("new");
    fs::write(&new, bytes).unwrap();
    fs::rename(new, path).unwrap();
}
fn cut(path: &Path, len: u64) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_len(len).unwrap();
}
fn later() {
    clock::wait(Duration::from_secs(5));
}

#[test]
fn a_short_framebuf_is_no_framebuf() {
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    let s = Screen::at(&path);
    let connects = || {
        later();
        s.ensure();
        s.connected()
    };
    assert!(!connects() && !path.exists(), "made it: the hook does");
    let whole = framebuf(MODE_BAR, 0);
    for n in [0, 1, 4096, SCREEN - 1] {
        fs::write(&path, &whole[..n]).unwrap();
        assert!(!connects(), "{n}");
        assert!(fs::read(&path).unwrap() == whole[..n], "{n}: changed");
    }
    fs::write(&path, &whole).unwrap(); // the hook has grown it
    assert!(connects() && s.mode() == MODE_BAR);
}

#[test]
fn mirror_gives_the_picture() {
    let dir = Folder::new();
    let path = dir.0.join("mirror");
    let raw = frame(3);
    put(&path, &mirror(&raw, 6));
    let m = Mirror::at(&path);
    m.ensure();
    let mut got = new_frame();
    assert_eq!(
        (m.connected(), m.read(&mut got), m.seq()),
        (true, Some(6), 6)
    );
    assert!(got == raw);
    // our XOR is the one of push-draw
    to_wire(&raw, &mut got);
    from_wire(&mut got);
    assert!(got == raw);

    put(&path, &mirror(&raw, 7)); // half a frame, for ever
    assert!(m.recheck());
    assert_eq!((m.read(&mut got), m.seq()), (None, 6));

    let none = Mirror::at(&dir.0.join("none"));
    none.ensure();
    assert_eq!(
        (none.connected(), none.read(&mut got), none.seq()),
        (false, None, 0)
    );
    assert!(!dir.0.join("none").exists());
}

// Push Display was installed anew: the folder is new, we have the deleted file.
#[test]
fn screen_follows_a_new_file() {
    let dir = Folder::new();
    let folder = dir.0.join("push-display");
    let path = folder.join("framebuf");
    let anew = |bytes: &[u8]| {
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        fs::write(&path, bytes).unwrap();
    };
    let s = Screen::at(&path);
    anew(&framebuf(0, 0));
    assert!(
        !s.recheck() && !s.connected(),
        "recheck connects: ensure does"
    );
    assert_eq!((s.ensure(), s.ensure()), (Some(0), None));
    assert!(!s.recheck());
    s.set_mode(MODE_TAKEOVER).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    let keeps_old = || !s.recheck() && s.connected() && s.mode() == MODE_TAKEOVER;
    assert!(keeps_old(), "missing");
    anew(&file([0; 4], SCREEN));
    assert!(keeps_old(), "no magic");
    anew(&framebuf(0, 0)[..SCREEN - 1]);
    assert!(keeps_old(), "short");
    anew(&framebuf(0, 0));
    assert!(s.recheck() && s.mode() == MODE_PASS && !s.recheck());
    assert_eq!(s.ensure(), None, "splash over an app");
    s.write(&frame(1)).unwrap();
    let got = fs::read(&path).unwrap();
    let (a, b) = got[16..].split_at(FRAME_BYTES);
    assert!(a == &frame(1)[..] && b == a && got[12] == 1);
}

#[test]
fn mirror_follows_a_new_file() {
    let dir = Folder::new();
    let path = dir.0.join("mirror");
    let m = Mirror::at(&path);
    put(&path, &mirror(&frame(0), 8));
    m.ensure();
    assert!(m.seq() == 8 && !m.recheck());
    fs::remove_file(&path).unwrap();
    assert!(!m.recheck() && m.seq() == 8);
    put(&path, &mirror(&frame(0), 2)[..MIRRORED - 1]);
    assert!(!m.recheck() && m.seq() == 8);
    put(&path, &mirror(&frame(0), 2));
    assert!(m.recheck() && m.seq() == 2);
}

// The start splash: takes the screen, gives it back only if nobody else took it since.
#[test]
fn splash_takes_nothing_from_others() {
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    put(&path, &framebuf(MODE_PASS, 0));
    let s = Screen::at(&path);
    assert_eq!(s.ensure(), Some(0));
    s.write(&frame(1)).unwrap();
    assert!(s.swap_mode(MODE_PASS, MODE_TAKEOVER));
    assert!(s.swap_mode(MODE_TAKEOVER, MODE_PASS) && s.mode() == MODE_PASS);
    s.set_mode(MODE_BAR).unwrap(); // somebody came
    assert!(!s.swap_mode(MODE_TAKEOVER, MODE_PASS) && s.mode() == MODE_BAR);
}

// We ended while we had screen and buttons. The next run gives them back.
#[test]
fn a_new_run_finds_what_the_last_one_left() {
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    put(&path, &framebuf(MODE_PASS, 0));
    let run = || {
        let (s, f) = (Screen::at(&path), Filter::at(&dir.0));
        s.ensure();
        assert!(f.ensure());
        (s, f)
    };
    let (s, f) = run();
    s.write(&frame(1)).unwrap();
    s.set_mode(MODE_TAKEOVER).unwrap();
    f.set_on(true);
    drop((s, f));
    let (s, f) = run();
    assert!(
        s.mode() == MODE_PASS && f.on(),
        "screen by itself, filter: caller sees it"
    );
    f.set_on(false);
    assert_eq!(fs::read(dir.0.join("midiflt")).unwrap(), midiflt());
}

// A touch behind the end of a file is SIGBUS: the whole program ends.
#[test]
fn a_file_cut_while_in_use() {
    let dir = Folder::new();
    let (fb, mi) = (dir.0.join("framebuf"), dir.0.join("mirror"));
    put(&fb, &framebuf(MODE_BAR, 5));
    put(&mi, &mirror(&frame(0), 8));
    let (s, m, f) = (Screen::at(&fb), Mirror::at(&mi), Filter::at(&dir.0));
    s.ensure();
    m.ensure();
    assert!(f.ensure());
    f.set_on(true);
    let mut out = new_frame();
    for n in [0, 10, 5000] {
        cut(&fb, n);
        cut(&mi, n);
        assert!(!s.connected() && !m.connected());
        assert_eq!(s.write(&out), Err(NoHook));
        assert_eq!(s.set_mode(2), Err(NoHook));
        assert!(!s.swap_mode(1, 2) && s.mode() == 0 && s.frame_seq() == 0);
        assert!(s.read(&mut out).is_none() && m.read(&mut out).is_none() && m.seq() == 0);
        assert!(!s.recheck() && !m.recheck());
    }
    // the hook makes it whole again: same file, same mapping
    fs::write(&fb, framebuf(MODE_BAR, 5)).unwrap();
    assert!(s.connected() && s.mode() == MODE_BAR && s.write(&out).is_ok());
    // or a new one
    cut(&fb, 0);
    put(&fb, &framebuf(MODE_PASS, 0));
    assert!(s.recheck() && s.write(&out).is_ok());

    for name in ["midiflt", "midipass"] {
        cut(&dir.0.join(name), 3);
        f.set_pass(Pass {
            ccs: !0,
            pads: true,
        });
        f.pass();
        assert_eq!(f.on(), name == "midipass");
        assert!(f.recheck() && !f.recheck(), "{name}: we make it whole");
        assert!(f.ensure() && f.pass_connected());
        assert_eq!(f.pass().pads, name == "midiflt");
        f.set_on(true);
    }
}

#[test]
fn filter_files_of_any_size() {
    for n in [None, Some(0), Some(15), Some(16), Some(40)] {
        // 40: from a newer hook, can be mapped there
        let dir = Folder::new();
        let names = ["midiflt", "midipass"].map(|n| dir.0.join(n));
        let old = vec![7; n.unwrap_or(0)];
        for p in names.iter().filter(|_| n.is_some()) {
            fs::write(p, &old).unwrap();
        }
        let f = Filter::at(&dir.0);
        assert!(f.ensure() && f.pass_connected(), "{n:?}");
        for p in &names {
            let now = fs::read(p).unwrap();
            assert_eq!(now.len(), old.len().max(16), "{n:?}");
            assert_eq!(now.get(16..), old.get(16..).or(Some(&[])), "{n:?}");
        }
    }
}

#[test]
fn space_for_a_file() {
    let dir = Folder::new();
    let (intr, full) = (Some(Errno::INTR), Some(Errno::NOSPC));
    for (name, answers, size, want) in [
        ("interrupted twice", vec![intr, intr, None], 3, None),
        ("full", vec![full], 3, full),
        ("broken", vec![Some(Errno::IO)], 3, Some(Errno::IO)),
        ("not supported", vec![Some(Errno::OPNOTSUPP)], 16, None),
        ("old kernel", vec![Some(Errno::NOSYS)], 16, None),
    ] {
        let path = dir.0.join("f");
        fs::write(&path, "abc").unwrap();
        let f = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let calls = answers.len();
        fake::allocate(answers);
        let got = reserve(&f, 16);
        let got = got.err().and_then(|e| e.raw_os_error());
        assert_eq!(got, want.map(Errno::raw_os_error), "{name}");
        assert_eq!(fake::allocated(), calls, "{name}");
        assert_eq!(f.metadata().unwrap().len(), size, "{name}");
    }
    fake::allocate([]);
}

/// A small disk of its own: scripts/rust-program.sh has one, or docker --tmpfs /small:size=1m.
#[test]
fn a_full_disk() {
    let small = Path::new("/small");
    if !small.is_dir() {
        return println!("NOT TESTED: no /small");
    }
    let dir = Folder::in_dir(small);
    let fill = dir.0.join("fill");
    let fill_up = || {
        let f = fs::File::create(&fill).unwrap();
        let block = vec![0u8; 1 << 16];
        loop {
            match std::io::Write::write(&mut &f, &block) {
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::StorageFull => break,
                Err(e) => panic!("{e}"),
            }
        }
    };
    let f = Filter::at(&dir.0);
    let connects = || {
        later();
        (f.ensure(), f.pass_connected())
    };
    for name in ["midiflt", "midipass"] {
        fs::write(dir.0.join(name), []).unwrap();
    }
    fill_up();
    assert_eq!(connects(), (false, false));
    f.set_on(true);
    fs::remove_file(&fill).unwrap();
    assert_eq!(connects(), (true, true), "space again");
    fill_up(); // has its space: does not matter any more
    let all = Pass {
        ccs: !0,
        pads: true,
    };
    f.set_pass(all);
    f.set_on(true);
    assert!(f.on() && f.pass() == all);
    let again = Filter::at(&dir.0);
    assert!(again.ensure() && again.pass_connected() && again.on());
    // a new, empty midipass beside a new midiflt: no space, so no pass list, and no crash
    fs::remove_file(dir.0.join("midipass")).unwrap();
    fs::remove_file(&fill).unwrap();
    put(&dir.0.join("midiflt"), &midiflt());
    fill_up();
    assert!(f.recheck() && !f.on());
    f.set_pass(all);
}

#[test]
fn pass_lists_in_the_files() {
    let dir = Folder::new();
    let f = Filter::at(&dir.0);
    f.set_on(true); // not connected: nothing, and no file
    f.set_pass(Pass {
        ccs: !0,
        pads: true,
    });
    assert!(!f.on() && f.pass() == Pass::default() && !dir.0.join("midiflt").exists());
    assert!(f.ensure());
    let read = |name| fs::read(dir.0.join(name)).unwrap();
    f.set_on(true);
    for cc in 0..128 {
        let one = Pass {
            ccs: 1 << cc,
            pads: cc % 2 == 0,
        };
        f.set_pass(one);
        assert_eq!(f.pass(), one);
        let (mut low, mut high) = (midiflt(), file([MIDI_PASS_MAGIC, 0, 0, 0], 16));
        low[4] = 1;
        high[4] = one.pads.into();
        // hook: bit n of byte 5+n/8 is CC n, in midipass CC 88+n
        let (to, n) = if cc < 88 {
            (&mut low, cc)
        } else {
            (&mut high, cc - 88)
        };
        to[5 + n / 8] = 1 << (n % 8);
        assert_eq!((read("midiflt"), read("midipass")), (low, high), "CC {cc}");
    }
    f.set_pass(Pass::default());
    assert!(f.on() && f.pass() == Pass::default());
}

#[test]
fn filter_follows_a_new_file() {
    let dir = Folder::new();
    let folder = dir.0.join("push-display");
    let anew = |files: &[(&str, &[u8])]| {
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        for (name, bytes) in files {
            fs::write(folder.join(name), bytes).unwrap();
        }
    };
    anew(&[]);
    let f = Filter::at(&folder);
    let pads = Pass { ccs: 0, pads: true };
    assert!(
        !f.recheck() && !folder.join("midiflt").exists(),
        "ensure makes files"
    );
    assert!(f.ensure() && !f.recheck());
    f.set_pass(pads);
    f.set_on(true);
    let keeps_old = || !f.recheck() && f.ensure() && f.on() && f.pass() == pads;
    fs::remove_dir_all(&folder).unwrap();
    assert!(keeps_old(), "uninstalled");
    anew(&[]); // Push3 has not started
    assert!(keeps_old(), "empty folder");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "before the hook");
    anew(&[("midiflt", &midiflt()[..15])]);
    assert!(keeps_old(), "not ready");
    // the hook has made midiflt, midipass is ours to make
    anew(&[("midiflt", &midiflt())]);
    assert!(f.recheck() && !f.recheck());
    assert!(
        !f.on() && f.pass() == Pass::default(),
        "old state in new files"
    );
    f.set_pass(pads);
    f.set_on(true);
    let byte = |name| fs::read(folder.join(name)).unwrap()[4];
    assert_eq!((byte("midiflt"), byte("midipass")), (1, 1));
}

#[test]
fn a_look_is_cheap() {
    let dir = Folder::new();
    let (fb, mi) = (dir.0.join("framebuf"), dir.0.join("mirror"));
    put(&fb, &framebuf(0, 0));
    put(&mi, &mirror(&frame(0), 0));
    let (s, m, f) = (Screen::at(&fb), Mirror::at(&mi), Filter::at(&dir.0));
    s.ensure();
    m.ensure();
    f.ensure();
    let start = Instant::now();
    for _ in 0..100 {
        assert!(!s.recheck() && !m.recheck() && !f.recheck());
    }
    assert!(start.elapsed() < Duration::from_millis(200));
}

/// All at once, for 10 s: we draw and hold buttons, one looks for new files, the hook makes them new
/// as it does it: empty, longer, magic last. At the end we are in the new files.
#[test]
fn new_files_while_in_use() {
    let dir = Folder::new();
    let (fb, mi) = (&dir.0.join("framebuf"), &dir.0.join("mirror"));
    let flt = &dir.0.join("midiflt");
    let hook = |path: &Path, bytes: &[u8]| {
        use std::os::unix::fs::FileExt;
        let _ = fs::remove_file(path);
        let f = fs::File::create(path).unwrap();
        f.set_len(bytes.len() as u64).unwrap();
        f.write_all_at(&bytes[4..], 4).unwrap();
        f.write_all_at(&bytes[..4], 0).unwrap();
    };
    let all_new = || {
        hook(fb, &framebuf(0, 0));
        hook(mi, &mirror(&frame(2), 4));
        hook(flt, &midiflt());
        let _ = fs::remove_file(dir.0.join("midipass"));
    };
    all_new();
    let (s, m, f) = (&Screen::at(fb), &Mirror::at(mi), &Filter::at(&dir.0));
    assert!(s.ensure().is_some() && f.ensure());
    m.ensure();
    let stop = &AtomicBool::new(false);
    let (taken, drawn) = (&AtomicU32::new(0), &AtomicU32::new(0));
    std::thread::scope(|t| {
        let go = |work: &dyn Fn(usize)| {
            let mut i = 0;
            while !stop.load(Relaxed) {
                work(i);
                i += 1;
            }
        };
        t.spawn(move || {
            let (a, mut out) = (frame(1), new_frame());
            go(&|_| {
                s.write(&a).unwrap();
                s.swap_mode(0, 2);
                drawn.fetch_add(1, Relaxed);
            });
            assert!(s.read(&mut out).is_some());
        });
        t.spawn(move || {
            let want = frame(2);
            let out = std::cell::RefCell::new(new_frame());
            go(&|i| {
                assert_eq!(m.read(&mut out.borrow_mut()), Some(4));
                assert!(*out.borrow() == want);
                f.set_pass(Pass {
                    ccs: i as u128,
                    pads: true,
                });
                f.set_on(i % 2 == 0);
                f.pass();
            });
        });
        t.spawn(move || {
            go(&|_| {
                let n = [s.recheck(), m.recheck(), f.recheck()];
                taken.fetch_add(n.iter().filter(|b| **b).count() as u32, Relaxed);
            });
        });
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            all_new();
            std::thread::sleep(Duration::from_millis(1));
        }
        stop.store(true, Relaxed);
    });
    let (taken, drawn) = (taken.load(Relaxed), drawn.load(Relaxed));
    println!("{drawn} frames, {taken} times a new file");
    assert!(taken > 10 && drawn > 10);
    s.recheck();
    f.recheck();
    s.write(&frame(9)).unwrap();
    f.set_pass(Pass {
        ccs: 1 << 100,
        pads: true,
    });
    f.set_on(true);
    assert!(fs::read(fb).unwrap()[16..][..FRAME_BYTES] == frame(9)[..]);
    assert_eq!(fs::read(flt).unwrap()[4], 1);
    assert_eq!(fs::read(dir.0.join("midipass")).unwrap()[4..7], [1, 0, 16]);
}
