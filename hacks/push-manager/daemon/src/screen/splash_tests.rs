use super::*;
use crate::screen::OURS;
use crate::screen::tests::{Nobody, push_with};
use crate::tests::go::until;
use crate::tests::part::Part;
use push_shm::{FRAME_BYTES, MIRROR_MAGIC, MIRROR_VERSION, SHM_MAGIC, SHM_VERSION};
use std::fs::OpenOptions;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::thread;

/// The hook's side of the files, as after an earlier run.
struct Hook(Arc<Push>, AtomicU32);

impl Hook {
    fn put(&self, name: &str, at: u64, number: u32) {
        let file = self.0.at.display.join(name);
        let file = OpenOptions::new().write(true).open(file).unwrap();
        file.write_all_at(&number.to_le_bytes(), at).unwrap();
    }

    /// Push3 starts: frame number to 0, mode to Live. Mode last here: the splash acts on it, and counts.
    fn load(&self) {
        self.put("framebuf", 12, 0);
        self.put("framebuf", 8, 0);
    }

    /// Whole pictures go to the screen, each after so many ms.
    fn sends(&self, gaps: impl IntoIterator<Item = u64>) {
        for ms in gaps {
            thread::sleep(Duration::from_millis(ms));
            let seq = self.1.fetch_add(2, Ordering::SeqCst) + 2;
            self.put("mirror", 8, seq);
        }
    }

    /// As Push3 when it has loaded, until the splash is over. How many pictures from our first one on.
    fn runs(&self, splash: thread::JoinHandle<()>) -> u32 {
        let mut n = 0;
        while !splash.is_finished() {
            self.sends([16]);
            n += u32::from(self.0.screen.frame_seq() > 0);
        }
        splash.join().unwrap();
        n
    }
}

fn push(uptime: &str) -> (Hook, Part) {
    let (p, part) = push_with(Box::new(Nobody), |_| {});
    let whole = |head: [u32; 4], n: usize| {
        let mut all: Vec<u8> = head.iter().flat_map(|v| v.to_le_bytes()).collect();
        all.resize(16 + n, 0);
        all
    };
    let dir = &p.at.display;
    std::fs::write(
        dir.join("framebuf"),
        whole([SHM_MAGIC, SHM_VERSION, 0, 7], 2 * FRAME_BYTES),
    )
    .unwrap();
    std::fs::write(
        dir.join("mirror"),
        whole([MIRROR_MAGIC, MIRROR_VERSION, 40, 0], FRAME_BYTES),
    )
    .unwrap();
    std::fs::write(p.at.proc.join("uptime"), uptime).unwrap();
    assert_eq!(p.mode(), LIVE);
    (Hook(p, AtomicU32::new(40)), part)
}

fn begin(hook: &Hook, wait: Duration) -> thread::JoinHandle<()> {
    let p = hook.0.clone();
    let run = thread::spawn(move || play(&p, wait, LATEST));
    until("the screen is taken", || hook.0.screen.mode() == SPLASH);
    until("its first picture", || hook.0.screen.frame_seq() == 8); // 7 is in the file
    run
}

const LONG: Duration = Duration::from_secs(20);

#[test]
fn only_at_power_on() {
    assert_eq!(SPLASH, push_shm::MODE_SPLASH);
    for (uptime, comes) in [
        ("5.31 9.0\n", true),
        ("61.0 9.0\n", false),
        ("102065.94 1.0\n", false),
        ("", false),
    ] {
        assert_eq!(wanted(&push(uptime).0.0), comes, "{uptime}");
    }
    let (p, _part) = push_with(Box::new(Nobody), |hello| hello["again"] = true.into());
    std::fs::write(p.at.proc.join("uptime"), "5.31 9.0\n").unwrap();
    assert!(!wanted(&p), "our own crash");
}

/// Push3 starts, finds no Push, ends, starts again. Only then the screen gets pictures.
#[test]
fn comes_after_a_second_start() {
    let (hook, _part) = push("5.0 1.0");
    let p = &hook.0;
    let run = begin(&hook, LONG);
    for _ in 0..2 {
        hook.load();
        until("taken again", || p.screen.mode() == SPLASH);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(
            p.screen.frame_seq(),
            1,
            "stars for the first picture, no more"
        );
    }
    let sent = hook.runs(run);
    let ours = p.screen.frame_seq();
    assert_eq!(p.screen.mode(), LIVE);
    // one for each of Push3, never more. A busy computer can miss some
    assert!(
        ours <= sent + 8 && ours * 5 >= sent * 4,
        "{ours} pictures, Push3 sent {sent}"
    );
}

/// Push3 loads: pictures come, and then none for a moment. Stars that fly would stop with them.
#[test]
fn waits_until_push3_has_loaded() {
    let (hook, _part) = push("5.0 1.0");
    let p = &hook.0;
    let run = begin(&hook, LONG);
    hook.load();
    until("taken again", || p.screen.mode() == SPLASH);
    for i in 1..=5 {
        hook.sends([16; 12]);
        hook.sends([120]);
        // stars that stand still, one picture for each: never black
        assert!(p.screen.frame_seq().abs_diff(1 + 13 * i) <= 2);
    }
    let start = Instant::now();
    hook.runs(run);
    let time = start.elapsed().as_secs_f64();
    assert!((2.9..6.0).contains(&time), "{time} s");
}

/// It never gets even: better a splash that stops than none, and in the time that the hook gives.
#[test]
fn begins_all_the_same() {
    let (hook, _part) = push("5.0 1.0");
    let p = hook.0.clone();
    let run = thread::spawn(move || play(&p, LONG, Duration::from_millis(700)));
    until("the screen is taken", || hook.0.screen.mode() == SPLASH);
    let start = Instant::now();
    while hook.0.screen.frame_seq() < 70 {
        hook.sends([50]);
        assert!(start.elapsed() < Duration::from_secs(5));
    }
    while !run.is_finished() {
        hook.sends([50]);
    }
    run.join().unwrap();
    assert_eq!(hook.0.screen.mode(), LIVE);
}

/// `shared` sees that the hook has started, and gives buttons and screen to Live: not the splash.
#[test]
fn a_new_hook_does_not_end_it() {
    let (hook, _part) = push("5.0 1.0");
    let p = &hook.0;
    let run = begin(&hook, LONG);
    // the file has 7 at the start, as nobody loads a hook here
    while p.screen.frame_seq() < 70 {
        hook.sends([16]);
    }
    p.with_surface(|s, io| s.new_hook(io));
    assert_eq!(p.screen.mode(), SPLASH);
    run.join().unwrap();
    assert_eq!(p.screen.mode(), LIVE);
}

#[test]
fn gives_up() {
    let (hook, _part) = push("5.0 1.0");
    begin(&hook, Duration::from_millis(200)).join().unwrap();
    assert_eq!((hook.0.screen.mode(), hook.0.screen.frame_seq()), (LIVE, 8));
}

/// The screen must not stay black when nobody can say that pictures go to it.
#[test]
fn no_mirror_no_splash() {
    let (hook, _part) = push("5.0 1.0");
    let p = &hook.0;
    std::fs::remove_file(p.at.display.join("mirror")).unwrap();
    let run = {
        let p = p.clone();
        thread::spawn(move || play(&p, Duration::from_millis(300), LATEST))
    };
    while !run.is_finished() {
        assert_eq!(p.screen.mode(), LIVE);
        thread::sleep(Duration::from_millis(5));
    }
}

/// A hack, a message or Home takes the screen in the middle: theirs, and it stays theirs.
#[test]
fn others_win() {
    let (hook, _part) = push("5.0 1.0");
    let p = &hook.0;
    let run = begin(&hook, LONG);
    // the file has 7 at the start, as nobody loads a hook here
    while p.screen.frame_seq() < 70 {
        hook.sends([16]);
    }
    p.set_mode(OURS).unwrap();
    run.join().unwrap();
    assert_eq!(p.screen.mode(), OURS);
}

#[test]
fn a_message_wins() {
    let (hook, _part) = push("5.0 1.0");
    let p = &hook.0;
    {
        let p = p.clone();
        thread::spawn(move || crate::screen::osd::run(&p));
    }
    let run = begin(&hook, LONG);
    // the file has 7 at the start, as nobody loads a hook here
    while p.screen.frame_seq() < 70 {
        hook.sends([16]);
    }
    p.osd
        .show(vec![("HELLO".into(), 4)], Duration::from_millis(300), None);
    run.join().unwrap();
    until("Live after the message", || p.screen.mode() == LIVE);
}
