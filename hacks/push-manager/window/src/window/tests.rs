//! The loop with a made-up plugin that reports all its knobs when it takes a state in, and again later
//! from a timer.

use super::*;
use std::cell::{Cell, RefCell};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{sleep, spawn};

const TIMER: Duration = Duration::from_millis(60);

#[derive(Default)]
struct Shared {
    /// The user's.
    down: AtomicBool,
    pressed: AtomicBool,
    /// The knob under the mouse turns.
    turns: AtomicBool,
}

struct Reports {
    user: Arc<Shared>,
    edits: RefCell<Vec<Message>>,
    timer: Cell<Option<Instant>>,
    state: RefCell<Vec<u8>>,
}

impl Reports {
    fn all(&self) {
        for id in 1..4 {
            let all = [
                Message::Begin(id),
                Message::Change(id, 0.1),
                Message::End(id),
            ];
            self.edits.borrow_mut().extend(all);
        }
    }
}

impl Sound for Reports {
    fn wait(&self, fds: &[BorrowedFd], _: Duration) -> Vec<bool> {
        sleep(Duration::from_millis(5));
        if self.timer.get().is_some_and(|t| t <= Instant::now()) {
            self.timer.take();
            self.all();
        }
        if self.user.turns.swap(false, Ordering::SeqCst) {
            let turn = [Message::Begin(9), Message::Change(9, 0.7)];
            self.edits.borrow_mut().extend(turn);
        }
        let mut all: Vec<_> = fds
            .iter()
            .map(|fd| rustix::event::PollFd::new(fd, rustix::event::PollFlags::IN))
            .collect();
        rustix::event::poll(&mut all, Some(&rustix::event::Timespec::default())).unwrap();
        all.iter().map(|fd| !fd.revents().is_empty()).collect()
    }
    fn edits(&self) -> Vec<Message> {
        self.edits.take()
    }
    fn change(&self, _: u32, _: f64) {}
    fn turn(&self, id: u32, value: f64) {
        self.edits.borrow_mut().push(Message::Change(id, value));
    }
    fn take(&mut self, state: &[u8]) {
        *self.state.borrow_mut() = state.into();
        self.show_values();
    }
    fn take_hidden(&mut self, _: &[u8]) {}
    fn show_values(&self) {
        self.all();
        self.timer.set(Some(Instant::now() + TIMER));
    }
    fn run(&mut self) {}
    fn states(&self) -> (Vec<u8>, Vec<u8>) {
        (self.state.borrow().clone(), self.state.borrow().clone())
    }
    fn fit(&self, _: Room) {}
}

struct User(Arc<Shared>, UnixStream);

impl Hands for User {
    fn fd(&self) -> BorrowedFd<'_> {
        self.1.as_fd()
    }
    fn events(&self) -> Done {
        Ok(())
    }
    fn pressed(&self) -> bool {
        self.0.pressed.swap(false, Ordering::SeqCst)
    }
    fn down(&self) -> Done<bool> {
        Ok(self.0.down.load(Ordering::SeqCst))
    }
}

/// All that has come to Live, after it was quiet for a moment.
fn heard(live: &mut UnixStream) -> Vec<u8> {
    let (mut all, mut piece) = (Vec::new(), [0; 4096]);
    live.set_read_timeout(Some(Duration::from_millis(1200)))
        .unwrap();
    while let Ok(n) = live.read(&mut piece) {
        assert!(n > 0, "the loop has ended");
        all.extend(&piece[..n]);
    }
    all
}

fn bytes(all: &[Message]) -> Vec<u8> {
    all.iter().flat_map(Message::write).collect()
}

#[test]
fn only_the_user_changes_the_set() {
    let path = std::env::temp_dir().join(format!("plugin-window-turn-{}", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let (user, (mut stdin, input)) = (Arc::new(Shared::default()), UnixStream::pair().unwrap());
    let (shared, there) = (user.clone(), path.clone());
    let runs = spawn(move || {
        let link = Link::open(&there).unwrap().0;
        let mut plugin = Reports {
            user: shared.clone(),
            edits: RefCell::default(),
            timer: Cell::default(),
            state: RefCell::new(b"one".into()),
        };
        plugin.show_values(); // as at the start
        let (_quiet, screen) = UnixStream::pair().unwrap();
        let mut out = File::from(rustix::io::dup(io::stderr()).unwrap());
        let hands = User(shared, screen);
        turn(&mut plugin, &hands, &mut { input }, Some(link), &mut out).map_err(|e| e.to_string())
    });
    let (mut live, _) = listener.accept().unwrap();
    std::fs::remove_file(&path).unwrap();
    let first = [Message::State(b"one".into()), Message::Controller(vec![])];
    live.write_all(&bytes(&first)).unwrap();
    // the start, automation, another state
    assert_eq!(heard(&mut live), b"");
    live.write_all(&Message::Change(2, 0.4).write()).unwrap();
    live.write_all(&Message::State(b"two".into()).write())
        .unwrap();
    assert_eq!(heard(&mut live), b"");

    // the user holds a knob
    user.pressed.store(true, Ordering::SeqCst);
    user.down.store(true, Ordering::SeqCst);
    user.turns.store(true, Ordering::SeqCst);
    let turned = [Message::Begin(9), Message::Change(9, 0.7)];
    assert_eq!(heard(&mut live), bytes(&turned));
    // a state comes in: the knob is let go in Live, and what the plugin says then is not the user's
    live.write_all(&Message::State(b"three".into()).write())
        .unwrap();
    assert_eq!(heard(&mut live), bytes(&[Message::End(9)]));
    user.down.store(false, Ordering::SeqCst);
    assert_eq!(heard(&mut live), b"");

    // a click that was over before we looked
    user.pressed.store(true, Ordering::SeqCst);
    user.turns.store(true, Ordering::SeqCst);
    assert_eq!(heard(&mut live), bytes(&turned));

    // the same in a window that is a web page: Push Manager says it
    live.write_all(&Message::State(b"four".into()).write())
        .unwrap();
    let _ = heard(&mut live);
    user.turns.store(true, Ordering::SeqCst);
    assert_eq!(heard(&mut live), b"");
    user.turns.store(true, Ordering::SeqCst);
    stdin.write_all(b"hand 1\nhand 0\n").unwrap();
    assert_eq!(heard(&mut live), bytes(&turned));

    // a preset goes to both, and what the plugin says then is not the user's
    let _ = heard(&mut live);
    std::fs::write(&path, "preset").unwrap();
    let mut line = format!("load {}\n", path.display()).into_bytes();
    stdin.write_all(&line).unwrap();
    let preset = Message::State(b"preset".into());
    assert_eq!(heard(&mut live), bytes(&[Message::End(9), preset]));
    std::fs::remove_file(&path).unwrap();
    line.insert(5, b'/'); // not there
    stdin.write_all(&line).unwrap();
    assert_eq!(heard(&mut live), b"");

    // the sound in Live, for a file. the window does not take it
    std::fs::write(&path, "").unwrap();
    let keep = format!("keep {}\n", path.display());
    stdin.write_all(keep.as_bytes()).unwrap();
    assert_eq!(heard(&mut live), Message::Give.write());
    let answer = [Message::State(b"now".into()), Message::Controller(vec![])];
    live.write_all(&bytes(&answer)).unwrap();
    assert_eq!(heard(&mut live), b"");
    assert_eq!(std::fs::read(&path).unwrap(), b"now");
    std::fs::remove_file(&path).unwrap();
    drop(stdin);
    assert_eq!(runs.join().unwrap(), Ok(()));
}

#[test]
fn the_mark_of_a_web_page_is_found_in_both_spellings_and_over_a_border() {
    let wide: Vec<u8> = b"WebView2".iter().flat_map(|b| [*b, 0]).collect();
    assert!(has_mark(&b"xxWebView2Loader.dll"[..], b"WebView2").unwrap());
    assert!(has_mark(&wide[..], b"WebView2").unwrap());
    assert!(!has_mark(&b"WebView3 WebVie w2"[..], b"WebView2").unwrap());
    // the first piece ends in the middle of the mark
    let mut long = vec![b'a'; (1 << 20) - 3];
    long.extend(b"WebView2");
    assert!(has_mark(&long[..], b"WebView2").unwrap());
    let mut long = vec![b'a'; (1 << 20) - 5];
    long.extend(&wide);
    assert!(has_mark(&long[..], b"WebView2").unwrap());
    assert!(!has_mark(&vec![b'a'; 3 << 20][..], b"WebView2").unwrap());
}
