//! The Go tests of the shared files, and more: files that are cut, replaced and used at the same time.
//! Part of src/lib.rs, see Cargo.toml.

use crate::link::{Link, clock};
use crate::map::fake::{self, Now};
use crate::map::{Access, Map, reserve};
use crate::mirror::from_wire;
use crate::{Filter, Lights, Mirror, NoHook, Pass, Screen, Watch};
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
        let _ = fs::remove_dir_all(&path); // of a run that died, in Docker the number comes again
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
const ALL: Pass = Pass {
    ccs: !0,
    pads: true,
    region: None,
};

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

/// `lights` of Push3 number `pid`, and a /proc where 7 is a Push3 and 8 is not.
fn lights(pid: u32, boot: u32, some: &[(usize, u32)]) -> Vec<u8> {
    let mut f = file([LIGHTS_MAGIC, LIGHTS_VERSION, pid, boot], 1040);
    for (place, light) in some {
        f[16 + 4 * place..][..4].copy_from_slice(&light.to_le_bytes());
    }
    f
}
fn proc(dir: &Folder) -> PathBuf {
    let proc = dir.0.join("proc");
    for (path, text) in [
        (
            "sys/kernel/random/boot_id",
            "dec0e6c4-0000-4000-8000-000000000000\n",
        ),
        ("7/comm", "Push3\n"),
        ("8/comm", "sh\n"),
    ] {
        let path = proc.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    proc
}
const BOOT: u32 = 0xdec0_e6c4;

#[test]
fn lights_as_push3_wants_them() {
    let dir = Folder::new();
    let path = dir.0.join("lights");
    let some = [
        (60, light_after(0, 0, 21)),
        (128 + 85, light_after(light_after(0, 0, 5), 8, 9)),
    ];
    put(&path, &lights(7, BOOT, &some));
    let l = Lights::at(&path, &proc(&dir));
    assert!(l.read().is_none(), "ensure connects");
    l.ensure();
    let got = l.read().unwrap();
    let sends = |s: [Option<(u8, u8)>; 2]| s.into_iter().flatten().collect::<Vec<_>>();
    assert_eq!(sends(got.pad(60)), [(0, 21)]);
    assert_eq!(sends(got.button(85)), [(0, 5), (8, 9)]);
    // Push3 never lit it: dark. What stands there now is a hack's
    assert_eq!(sends(got.pad(61)), [(0, 0)]);
    assert_eq!(sends(got.button(60)), [(0, 0)]);
}

// An older hook leaves the file as it was, and so does a Push3 without the hook.
#[test]
fn old_lights_do_not_count() {
    let dir = Folder::new();
    let (path, proc) = (dir.0.join("lights"), proc(&dir));
    let one = [(60, light_after(0, 0, 21))];
    let reads = |bytes: &[u8]| {
        put(&path, bytes);
        let l = Lights::at(&path, &proc);
        l.ensure();
        l.read().is_some()
    };
    assert!(reads(&lights(7, BOOT, &one)));
    assert!(!reads(&lights(8, BOOT, &one)), "another program");
    assert!(!reads(&lights(9, BOOT, &one)), "no program");
    assert!(!reads(&lights(7, BOOT + 1, &one)), "before the last start");
    assert!(!reads(&lights(7, BOOT, &[])), "no light yet");
    assert!(!reads(&lights(7, BOOT, &one)[..1039]), "short");
    let mut other = lights(7, BOOT, &one);
    other[4] = 2;
    assert!(!reads(&other), "another version");
}

#[test]
fn lights_follow_a_new_file() {
    let dir = Folder::new();
    let path = dir.0.join("lights");
    let l = Lights::at(&path, &proc(&dir));
    put(&path, &lights(7, BOOT, &[(60, light_after(0, 0, 21))]));
    l.ensure();
    assert!(!l.recheck());
    put(&path, &lights(7, BOOT, &[(60, light_after(0, 0, 3))]));
    assert!(l.recheck());
    assert_eq!(l.read().unwrap().pad(60), [Some((0, 3)), None]);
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
    assert_eq!(s.ensure(), None, "a new file is no new start");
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

// Who takes the screen for a moment gives it back only if nobody else took it since.
#[test]
fn a_short_visit_takes_nothing_from_others() {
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
    f.set(true, Pass::default());
    drop((s, f));
    let (s, f) = run();
    assert!(
        s.mode() == MODE_PASS && f.on(),
        "screen by itself, filter: caller sees it"
    );
    f.set(false, Pass::default());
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
    f.set(true, Pass::default());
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
        f.set(true, ALL);
        f.pass();
        assert_eq!(f.on(), name == "midipass");
        assert!(f.recheck() && !f.recheck(), "{name}: we make it whole");
        assert!(f.ensure() && f.pass_connected());
        // a new midipass beside the old midiflt gets our list, a new midiflt starts off
        assert_eq!((f.on(), f.pass().pads), (name == "midipass", true));
        f.set(true, ALL);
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
    // what a run left that died here: it would still fill the disk
    for old in fs::read_dir(small).unwrap() {
        let old = old.unwrap();
        if old
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"push-screen-")
        {
            fs::remove_dir_all(old.path()).unwrap();
        }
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
    f.set(true, ALL);
    fs::remove_file(&fill).unwrap();
    assert_eq!(connects(), (true, true), "space again");
    fill_up(); // has its space: does not matter any more
    f.set(true, ALL);
    assert!(f.on() && f.pass() == ALL);
    let again = Filter::at(&dir.0);
    assert!(again.ensure() && again.pass_connected() && again.on());
    // a new, empty midipass beside a new midiflt: no space, so no pass list, and no crash
    fs::remove_file(dir.0.join("midipass")).unwrap();
    fs::remove_file(&fill).unwrap();
    put(&dir.0.join("midiflt"), &midiflt());
    fill_up();
    assert!(f.recheck() && !f.on());
    f.set(true, ALL);
    assert!(f.on() && !f.pass_connected());
    fs::remove_file(&fill).unwrap();
    f.recheck();
    assert!(f.pass_connected() && f.pass() == ALL);
}

#[test]
fn pass_lists_in_the_files() {
    let dir = Folder::new();
    let f = Filter::at(&dir.0);
    f.set(true, ALL); // not connected: nothing, and no file
    assert!(!f.on() && f.pass() == Pass::default() && !dir.0.join("midiflt").exists());
    assert!(f.ensure());
    let read = |name| fs::read(dir.0.join(name)).unwrap();
    for cc in 0..128 {
        let one = Pass {
            ccs: 1 << cc,
            pads: cc % 2 == 0,
            region: None,
        };
        f.set(true, one);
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
    f.set(true, Pass::default());
    assert!(f.on() && f.pass() == Pass::default());
}

const BOTTOM_RIGHT: Region = Region {
    column: 4,
    row: 0,
    width: 4,
    height: 4,
};

#[test]
fn a_region_is_written_beside_the_pads() {
    let dir = Folder::new();
    let f = Filter::at(&dir.0);
    assert!(f.ensure());
    let read = || fs::read(dir.0.join("midipass")).unwrap();
    let ours = Pass {
        ccs: 1 << 100,
        pads: false,
        region: Some(BOTTOM_RIGHT),
    };
    f.set(true, ours);
    assert_eq!(f.pass(), ours);
    let bytes = read();
    // mark, column, row, width, height, and the spare byte
    assert_eq!(bytes[10..], [0xA5, 4, 0, 4, 4, 0]);
    assert_eq!(bytes[4], 0, "pads off: an older hook holds all pads back");
    // the pads for Live, as a tab does it: the region stays written
    f.let_pads(true);
    assert_eq!(f.pass(), Pass { pads: true, ..ours });
    assert_eq!(read()[10..15], [0xA5, 4, 0, 4, 4]);
    // another region, and none
    let top = Region {
        row: 4,
        ..BOTTOM_RIGHT
    };
    f.set(
        true,
        Pass {
            region: Some(top),
            ..ours
        },
    );
    assert_eq!(read()[10..], [0xA5, 4, 4, 4, 4, 0]);
    f.set(
        true,
        Pass {
            region: None,
            ..ours
        },
    );
    assert_eq!(read()[10..], [0; 6]);
    assert_eq!(f.pass().region, None);
    // off: stored all the same, as the lists are
    f.set(false, ours);
    assert!(!f.on());
    assert_eq!(f.pass(), ours);
}

/// What the hook would decide from these bytes of midipass: do the pads outside `r` go to Live, and
/// the ones in it?
fn decides(bytes: &[u8; 16], r: Region) -> (bool, bool) {
    let region = Region::read(bytes[10..15].try_into().unwrap());
    let inside = 36 + r.row * 8 + r.column;
    let outside = if r.column > 0 {
        inside - 1
    } else {
        inside + r.width
    };
    let live = |note| bytes[4] != 0 || region.is_some_and(|x| !x.has(note));
    (live(outside), live(inside))
}

// the hook reads while we write: after each single byte, the pads must be as before or as after
#[test]
fn between_two_stores_the_pads_are_as_before_or_as_after() {
    let top = Region {
        row: 4,
        ..BOTTOM_RIGHT
    };
    let states = [
        (false, None),
        (true, None),
        (false, Some(BOTTOM_RIGHT)),
        (true, Some(BOTTOM_RIGHT)),
    ];
    for (pads, region) in states {
        for (next_pads, next) in states {
            let mut bytes = [0u8; 16];
            bytes[4] = pads.into();
            bytes[10..15].copy_from_slice(&region.map_or([0; 5], Region::write));
            let before = decides(&bytes, BOTTOM_RIGHT);
            let mut end = bytes;
            end[4] = next_pads.into();
            end[10..15].copy_from_slice(&next.map_or([0; 5], Region::write));
            let after = decides(&end, BOTTOM_RIGHT);
            let now = bytes[10..15].try_into().unwrap();
            for (at, byte) in crate::filter::stores(now, next_pads, next) {
                bytes[at] = byte;
                let here = decides(&bytes, BOTTOM_RIGHT);
                assert!(
                    here == before || here == after,
                    "{pads} {region:?} to {next_pads} {next:?}: {bytes:?}"
                );
            }
            assert_eq!(bytes, end);
        }
    }
    // from one region to another: a moment with none, never a mix of the two
    let mut bytes = [0u8; 16];
    bytes[10..15].copy_from_slice(&BOTTOM_RIGHT.write());
    let now = bytes[10..15].try_into().unwrap();
    for (at, byte) in crate::filter::stores(now, false, Some(top)) {
        bytes[at] = byte;
        let region = Region::read(bytes[10..15].try_into().unwrap());
        assert!([None, Some(BOTTOM_RIGHT), Some(top)].contains(&region));
    }
    // the same region again: nothing is stored but the pads
    let again = crate::filter::stores(now, false, Some(BOTTOM_RIGHT));
    assert_eq!(again.collect::<Vec<_>>(), [(4, 0)]);
}

#[test]
fn bytes_that_are_no_region_are_none() {
    let dir = Folder::new();
    let mut bytes = file([MIDI_PASS_MAGIC, 0, 0, 0], 16);
    bytes[10..15].copy_from_slice(&[0xA5, 6, 0, 4, 4]); // over the edge of the pads
    fs::write(dir.0.join("midipass"), &bytes).unwrap();
    let f = Filter::at(&dir.0);
    assert!(f.ensure());
    assert_eq!(f.pass().region, None);
    // a new midipass beside the same midiflt gets the last region again
    f.set(
        true,
        Pass {
            region: Some(BOTTOM_RIGHT),
            ..Pass::default()
        },
    );
    put(
        &dir.0.join("midipass"),
        &file([MIDI_PASS_MAGIC, 0, 0, 0], 16),
    );
    f.recheck();
    assert_eq!(
        fs::read(dir.0.join("midipass")).unwrap()[10..15],
        [0xA5, 4, 0, 4, 4]
    );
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
    let pads = Pass {
        ccs: 0,
        pads: true,
        region: None,
    };
    assert!(
        !f.recheck() && !folder.join("midiflt").exists(),
        "ensure makes files"
    );
    assert!(f.ensure() && !f.recheck());
    f.set(true, pads);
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
    f.set(true, pads);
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
                let ccs = i as u128;
                f.set(
                    i % 2 == 0,
                    Pass {
                        ccs,
                        pads: true,
                        region: None,
                    },
                );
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
    let ccs = 1 << 100;
    f.set(
        true,
        Pass {
            ccs,
            pads: true,
            region: None,
        },
    );
    assert!(fs::read(fb).unwrap()[16..][..FRAME_BYTES] == frame(9)[..]);
    assert_eq!(fs::read(flt).unwrap()[4], 1);
    assert_eq!(fs::read(dir.0.join("midipass")).unwrap()[4..7], [1, 0, 16]);
}

// The hook writes a new picture while we copy: before our copy, or after it, or each time.
#[test]
fn never_half_of_two_pictures() {
    use std::os::unix::fs::FileExt;
    let dir = Folder::new();
    let path = dir.0.join("mirror");
    for after in [false, true] {
        for times in [1, 2, 4] {
            put(&path, &mirror(&frame(0), 2));
            let m = Mirror::at(&path);
            m.ensure();
            let f = fs::OpenOptions::new().write(true).open(&path).unwrap();
            let mut n = 0;
            fake::meanwhile(move |now| {
                let here = [Now::Copy, Now::Copied][usize::from(after)] == now;
                if here && n < times {
                    n += 1;
                    f.write_all_at(&mirror(&frame(n), 2 + 2 * n as u32), 0)
                        .unwrap();
                }
            });
            let mut got = new_frame();
            let want = (times < 4).then_some(2 + 2 * times as u32);
            assert_eq!(m.read(&mut got), want, "after {after}, {times} times");
            assert!(want.is_none() || got == frame(times));
        }
    }
    fake::meanwhile(|_| {});
}

/// Both halves, as push-manager writes them. Or not the same.
fn halves(mode: u32, first: &Frame, second: &Frame) -> Vec<u8> {
    let mut f = framebuf(mode, 9);
    f[16..][..FRAME_BYTES].copy_from_slice(first);
    f[16 + FRAME_BYTES..].copy_from_slice(second);
    f
}

// Somebody else draws. Screen::ensure would give the screen back to Live.
#[test]
fn a_watch_only_reads() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    let bytes = halves(MODE_TAKEOVER, &frame(3), &frame(3));
    put(&path, &bytes);
    // opening it for writing fails too, but not for root
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    fake::watch();
    let w = Screen::watch(&path);
    w.ensure();
    assert!(w.connected() && !w.recheck());
    let mut got = new_frame();
    assert_eq!(w.read_whole(&mut got), Some(MODE_TAKEOVER));
    assert!(got == frame(3));
    let read = rustix::mm::ProtFlags::READ.bits();
    assert!(
        fake::did() == [fake::Did::Map(SCREEN, read, 0)],
        "one mapping, only for reading, and no store"
    );
    assert!(fs::read(&path).unwrap() == bytes);
}

// Opening a pipe to read it waits for a writer, and nobody comes.
#[test]
fn a_pipe_is_no_file_of_the_hook() {
    let dir = Folder::new();
    let path = dir.0.join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.unwrap().success());
    let (send, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (watch, mirror, screen) = (Screen::watch(&path), Mirror::at(&path), Screen::at(&path));
        watch.ensure();
        send.send(watch.connected()).unwrap();
        mirror.ensure();
        send.send(mirror.connected()).unwrap();
        screen.ensure();
        send.send(screen.connected()).unwrap();
    });
    for name in ["watch", "mirror", "screen"] {
        let connected = done.recv_timeout(Duration::from_secs(5));
        assert_eq!(connected, Ok(false), "{name}");
    }
}

#[test]
fn a_watch_follows_a_new_file() {
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    let w = Screen::watch(&path);
    let mut got = frame(1);
    w.ensure();
    assert!(!w.connected() && !w.recheck() && !path.exists());
    assert_eq!(w.read_whole(&mut got), None);
    assert!(got == frame(1), "changed");
    let good = halves(MODE_BAR, &frame(4), &frame(4));
    for bad in [&good[..SCREEN - 1], &file([1, 1, 0, 0], SCREEN)] {
        put(&path, bad);
        later();
        w.ensure();
        assert!(!w.connected());
    }
    put(&path, &good);
    w.ensure();
    assert!(!w.connected(), "one try in 5 s");
    later();
    w.ensure();
    assert_eq!(w.read_whole(&mut got), Some(MODE_BAR));
    assert!(got == frame(4));

    put(&path, &halves(MODE_PASS, &frame(5), &frame(5)));
    assert!(w.recheck() && !w.recheck());
    assert_eq!(w.read_whole(&mut got), Some(MODE_PASS));
    assert!(got == frame(5));
    fs::remove_file(&path).unwrap();
    assert!(!w.recheck() && w.connected(), "keeps what it has");

    put(&path, &good);
    assert!(w.recheck());
    cut(&path, 4096); // a touch behind the end is SIGBUS
    assert!(!w.connected() && w.read_whole(&mut got).is_none());
}

// A new picture while we copy: before a copy, or after it, once or each time.
#[test]
fn a_watch_waits_for_a_whole_picture() {
    use std::os::unix::fs::FileExt;
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    let w = Screen::watch(&path);
    put(&path, &halves(0, &frame(0), &frame(0)));
    w.ensure();
    let writer = || fs::OpenOptions::new().write(true).open(&path).unwrap();
    let mut got = new_frame();
    // the writer is in the middle: at first nothing of the second half, then more and more
    for at in [Now::Copy, Now::Copied] {
        let (f, mut n) = (writer(), 0);
        f.write_all_at(&frame(0)[..], 16).unwrap();
        f.write_all_at(&frame(0)[..], 16 + FRAME_BYTES as u64)
            .unwrap();
        fake::meanwhile(move |now| {
            if now == at && n < 8 {
                f.write_all_at(&frame(1)[..FRAME_BYTES / 8 * (n + 1)], 16)
                    .unwrap();
                n += 1;
            } else if now == Now::Free && n > 0 {
                f.write_all_at(&frame(1)[..], 16).unwrap();
                f.write_all_at(&frame(1)[..], 16 + FRAME_BYTES as u64)
                    .unwrap();
            }
        });
        assert_eq!(w.read_whole(&mut got), Some(0));
        fake::meanwhile(|_| {});
        assert!(got == frame(1), "a mix");
    }

    // never the same: the first half, as Go shows it, and not for ever
    put(&path, &halves(MODE_BAR, &frame(6), &frame(7)));
    assert!(w.recheck());
    let start = Instant::now();
    assert_eq!(w.read_whole(&mut got), Some(MODE_BAR));
    assert!(got == frame(6));
    let took = start.elapsed();
    assert!(took > Duration::from_millis(8) && took < Duration::from_secs(1));
}

/// 8 times as fast as the screen, for 10 s. Without a pause between two pictures nobody could ever
/// see a whole one.
#[test]
fn a_watch_beside_a_fast_writer() {
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    put(&path, &framebuf(0, 0));
    let stop = AtomicBool::new(false);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            let s = Screen::at(&path);
            s.ensure();
            let mut f = new_frame();
            for n in 1.. {
                f.fill(n as u8);
                s.write(&f).unwrap();
                s.set_mode(MODE_TAKEOVER).unwrap();
                std::thread::sleep(Duration::from_millis(2));
                if stop.load(Relaxed) {
                    break;
                }
            }
        });
        let w: Watch = Screen::watch(&path);
        w.ensure();
        let (mut got, start) = (new_frame(), Instant::now());
        let (mut all, mut torn, mut seen) = (0, 0, std::collections::HashSet::new());
        while start.elapsed() < Duration::from_secs(10) {
            assert!(w.read_whole(&mut got).is_some());
            all += 1;
            torn += usize::from(got.iter().any(|b| *b != got[0]));
            seen.insert(got[0]);
        }
        stop.store(true, Relaxed);
        println!("{all} pictures, {} kinds", seen.len());
        assert!(all > 100 && seen.len() > 50);
        assert_eq!(torn, 0, "of {all}");
    });
}

#[test]
fn a_panic_takes_no_lock_with_it() {
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    put(&path, &framebuf(MODE_BAR, 0));
    let l = Link::at(&path, 16);
    let dies = |f: &dyn Fn()| {
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err());
    };
    dies(&|| {
        l.ensure(|_| panic!("on purpose"));
    });
    later();
    l.ensure(|p| Map::new(fs::File::open(p).unwrap(), 16, Access::Read));
    dies(&|| {
        l.with(|_| panic!("on purpose"));
    });
    assert_eq!(l.with(|m| m.load(8)), Some(MODE_BAR));
    assert!(!l.recheck(|_, _| None));
}

#[cfg(target_os = "linux")]
#[test]
fn an_old_file_is_unmapped() {
    let dir = Folder::new();
    let (fb, mi) = (dir.0.join("framebuf"), dir.0.join("mirror"));
    let anew = || {
        put(&fb, &framebuf(0, 0));
        put(&mi, &mirror(&frame(0), 0));
        put(&dir.0.join("midiflt"), &midiflt());
        let _ = fs::remove_file(dir.0.join("midipass"));
    };
    let mapped = || {
        let all = fs::read_to_string("/proc/self/maps").unwrap();
        all.matches(&format!("{}/", dir.0.display())).count()
    };
    anew();
    let (s, m, f) = (Screen::at(&fb), Mirror::at(&mi), Filter::at(&dir.0));
    s.ensure();
    m.ensure();
    f.ensure();
    assert_eq!(mapped(), 4);
    for _ in 0..10 {
        anew();
        assert!(s.recheck() && m.recheck() && f.recheck());
    }
    assert_eq!(mapped(), 4);
    drop((s, m, f));
    assert_eq!(mapped(), 0);
}

// The new files come in the middle of a `set`: at each of its stores, and between them, when no
// mapping is locked. "On" in a new file without the
// lists: Live gets no button at all.
#[test]
fn never_on_without_the_lists() {
    use std::sync::{Arc, mpsc::channel};
    let one = Pass {
        ccs: 1,
        pads: true,
        region: None,
    };
    for (moment, at) in (0..18)
        .map(|n| (Now::Store, n))
        .chain((0..4).map(|n| (Now::Free, n)))
    {
        let free = moment == Now::Free;
        let dir = Folder::new();
        let names = ["midiflt", "midipass"].map(|n| dir.0.join(n));
        let f = Arc::new(Filter::at(&dir.0));
        assert!(f.ensure());
        let (mut n, f2, files) = (0, f.clone(), names.clone());
        let (tx, rx) = channel();
        fake::meanwhile(move |now| {
            if now != moment {
                return;
            }
            n += 1;
            if n != at + 1 {
                return;
            }
            put(&files[0], &midiflt());
            fs::remove_file(&files[1]).unwrap();
            let (f, tx) = (f2.clone(), tx.clone());
            let (done, wait) = channel();
            std::thread::spawn(move || {
                let new = f.recheck();
                let _ = done.send(());
                tx.send(new).unwrap();
            });
            // long enough for a recheck that does not wait for us
            let _ = wait.recv_timeout(Duration::from_millis(50));
        });
        f.set(true, one);
        fake::meanwhile(|_| {});
        assert_eq!(rx.recv(), Ok(true), "{at}, free {free}: no new file");
        let [low, high] = names.map(|n| fs::read(n).unwrap());
        assert_eq!((low, high[4]), (midiflt(), 0), "{at}, free {free}");
        f.set(true, one);
        assert!(f.on() && f.pass() == one);
    }
}

// midipass cannot be made in the round with the new midiflt.
#[test]
fn a_deleted_midipass_is_not_kept() {
    let dir = Folder::new();
    let [flt, pass] = ["midiflt", "midipass"].map(|n| dir.0.join(n));
    let f = Filter::at(&dir.0);
    assert!(f.ensure());
    f.set(true, ALL);
    put(&flt, &midiflt());
    fs::remove_file(&pass).unwrap();
    std::os::unix::fs::symlink("/nowhere/at/all", &pass).unwrap();
    assert!(f.recheck() && !f.on());
    f.set(true, ALL);
    assert!(!f.pass().pads, "the hook does not see this list");
    assert!(!f.recheck() && !f.pass_connected());
    fs::remove_file(&pass).unwrap();
    assert!(!f.recheck(), "the caller has heard of the new Push app");
    let now = fs::read(&pass).expect("not tried again");
    assert_eq!(now[4..10], [1, 255, 255, 255, 255, 255], "our last list");
    assert!(f.on() && f.pass() == ALL);
}

// The first try for midipass failed, the user has the buttons already.
#[test]
fn a_late_midipass_gets_the_list() {
    let dir = Folder::new();
    let pass = dir.0.join("midipass");
    std::os::unix::fs::symlink("/nowhere/at/all", &pass).unwrap();
    clock::stop();
    let f = Filter::at(&dir.0);
    assert!(f.ensure() && !f.pass_connected());
    f.set(true, ALL);
    fs::remove_file(&pass).unwrap();
    later();
    assert!(f.ensure() && f.pass_connected());
    assert!(f.on() && f.pass() == ALL);
}

// Another program can make the new file while the old Push3 still runs: it reads the old one.
#[test]
fn the_old_midiflt_is_switched_off() {
    let dir = Folder::new();
    let (flt, old) = (dir.0.join("midiflt"), dir.0.join("old"));
    let f = Filter::at(&dir.0);
    assert!(f.ensure());
    f.set(true, ALL);
    fs::hard_link(&flt, &old).unwrap();
    put(&flt, &midiflt());
    assert!(f.recheck());
    assert_eq!(fs::read(&old).unwrap()[4], 0);
    // cut behind "on": the same file, but the lists are gone
    f.set(true, ALL);
    cut(&flt, 5);
    assert!(f.recheck() && !f.on());
}

// The folder belongs to user ableton, we are root.
#[test]
fn links_are_not_followed() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = Folder::new();
    let folder = dir.0.join("push-display");
    fs::create_dir(&folder).unwrap();
    let other = dir.0.join("other");
    fs::write(&other, midiflt()).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
    let same = || {
        assert_eq!(fs::read(&other).unwrap(), midiflt());
        assert_eq!(
            other.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    };
    let names = ["midiflt", "midipass"].map(|n| folder.join(n));
    let link = || {
        for n in &names {
            let _ = fs::remove_file(n);
            symlink(&other, n).unwrap();
        }
    };
    link();
    let f = Filter::at(&folder);
    assert!(!f.ensure() && !f.pass_connected());
    same();
    names.iter().for_each(|n| fs::remove_file(n).unwrap());
    later();
    assert!(f.ensure() && f.pass_connected());
    link();
    assert!(!f.recheck());
    f.set(true, ALL);
    same();
}

// Push3 crashed and started again: the hook empties its framebuf, "on" in midiflt stays.
#[test]
fn push3_starts_again_on_the_same_files() {
    use std::os::unix::fs::FileExt;
    let dir = Folder::new();
    let path = dir.0.join("framebuf");
    put(&path, &framebuf(0, 0));
    let (s, f) = (Screen::at(&path), Filter::at(&dir.0));
    assert!(!s.restarted());
    s.ensure();
    f.ensure();
    let hook = || {
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.write_all_at(&[0; 8], 8).unwrap();
    };
    let draw = |n| (0..n).for_each(|_| s.write(&frame(1)).unwrap());
    draw(3);
    s.set_mode(MODE_TAKEOVER).unwrap();
    f.set(true, ALL);
    assert!(!s.restarted());
    hook();
    assert!(
        !s.recheck() && !f.recheck() && f.on(),
        "nothing else says it"
    );
    assert!(s.restarted() && !s.restarted(), "once");
    draw(2);
    hook();
    draw(5); // more than before: the number alone does not show it any more
    assert!(s.restarted() && !s.restarted());
    // a restart and then a new file: one answer
    hook();
    draw(1);
    put(&path, &framebuf(0, 0));
    assert!(s.recheck() && !s.restarted());
    // an earlier run of us drew, then a start before our first frame
    put(&path, &framebuf(0, 7));
    assert!(s.recheck() && !s.restarted(), "a new file is no restart");
    hook();
    assert!(s.restarted());
}

#[test]
fn only_the_pads_change() {
    let folder = std::env::temp_dir().join(format!("push-screen-pads-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let f = Filter::at(&folder);
    assert!(f.ensure());
    f.let_pads(true);
    assert_eq!(
        (f.on(), f.pass()),
        (false, Pass::default()),
        "nothing set yet"
    );
    let ccs = 1 << 3 | 1 << 100;
    f.set(
        true,
        Pass {
            ccs,
            pads: false,
            region: None,
        },
    );
    f.let_pads(true);
    assert_eq!(
        (f.on(), f.pass()),
        (
            true,
            Pass {
                ccs,
                pads: true,
                region: None
            }
        )
    );
    f.set(false, f.pass());
    f.let_pads(false);
    assert_eq!(
        (f.on(), f.pass()),
        (
            false,
            Pass {
                ccs,
                pads: false,
                region: None
            }
        )
    );
    fs::remove_dir_all(&folder).unwrap();
}
