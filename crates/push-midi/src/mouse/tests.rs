use super::*;
use crate::kernel::Request;
use rustix::io::Errno;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// What the Push's own kernel listed with a mouse on the USB port (2026-12-30).
const LIST: &str = include_str!("../../tests/input/devices.txt");

const SYN: u16 = 0;
const KEY: u16 = 1;
const REL: u16 = 2;

/// One line of the kernel: the time, then kind, code and value.
fn word(kind: u16, code: u16, value: i32) -> Vec<u8> {
    let mut bytes = vec![0; 16];
    bytes.extend(kind.to_le_bytes());
    bytes.extend(code.to_le_bytes());
    bytes.extend(value.to_le_bytes());
    bytes
}

fn words(all: &[(u16, u16, i32)]) -> Vec<u8> {
    all.iter().flat_map(|w| word(w.0, w.1, w.2)).collect()
}

fn read(bytes: &[u8]) -> Vec<Said> {
    let mut reader = Reader::default();
    heard(&mut reader, bytes)
}

fn heard(reader: &mut Reader, bytes: &[u8]) -> Vec<Said> {
    let mut all = Vec::new();
    reader.feed(bytes, &mut |said| all.push(said));
    all
}

#[test]
fn the_mouse_is_found_by_what_it_can_do() {
    // four buttons of the Push itself, and four devices of one mouse: only one of them has a way
    // sideways, a way up and down and a left button
    let found = mice(LIST);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].event, "event4");
    assert_eq!(found[0].name, "Razer Basilisk V3 Pro 35K");
}

#[test]
fn a_list_that_is_cut_or_empty_has_no_mouse() {
    assert!(mice("").is_empty());
    let at = LIST.find("B: REL=1943").unwrap();
    // no line that says what moves: it can be anything
    assert!(mice(&LIST[..at]).iter().all(|m| m.event != "event4"));
    // a keyboard with a wheel sideways is no mouse
    assert!(mice(LIST).iter().all(|m| !m.name.contains("Keyboard")));
}

#[test]
fn a_wheel_alone_or_a_way_without_buttons_is_no_mouse() {
    let one = |ev: &str, key: &str, rel: &str| {
        format!("N: Name=\"x\"\nH: Handlers=event9 \nB: EV={ev}\nB: KEY={key}\nB: REL={rel}\n\n")
    };
    assert_eq!(mice(&one("17", "1f0000 0 0 0 0", "3")).len(), 1);
    assert!(mice(&one("17", "1f0000 0 0 0 0", "1940")).is_empty()); // wheels only
    assert!(mice(&one("17", "1f0000 0 0 0 0", "1")).is_empty()); // sideways only
    assert!(mice(&one("17", "1 0 0 0 0", "3")).is_empty()); // a button, but not the left one
    assert!(mice(&one("5", "1f0000 0 0 0 0", "3")).is_empty()); // says no buttons
    assert!(mice(&one("zz", "1f0000 0 0 0 0", "3")).is_empty());
}

#[test]
fn a_device_that_also_types_stays_with_the_system() {
    // a keyboard with a ball in it, as one device: its keys reach Live through X, and must go on
    let one = |key: &str| {
        format!(
            "N: Name=\"x\"\nH: Handlers=kbd mouse1 event9 \nB: EV=17\nB: KEY={key}\nB: REL=3\n\n"
        )
    };
    assert_eq!(mice(&one("1f0000 0 0 0 0")).len(), 1);
    assert!(mice(&one("1f0000 0 0 0 40000000")).is_empty()); // A
    assert!(mice(&one("1f0000 0 0 0 10000000")).is_empty()); // Enter
    assert!(mice(&one("1f0000 0 0 0 200000000000000")).is_empty()); // Space
    // the keys for the volume are no typing: some mice have them
    assert_eq!(mice(&one("1f0000 0 0 c000000000000 0")).len(), 1);
}

#[test]
fn what_comes_together_is_one_move() {
    let bytes = words(&[
        (REL, 0, 3),
        (REL, 1, -2),
        (SYN, 0, 0),
        (REL, 0, 1),
        (SYN, 0, 0),
    ]);
    let moves = [Said::Move { dx: 3, dy: -2 }, Said::Move { dx: 1, dy: 0 }];
    assert_eq!(read(&bytes), moves);
    // nothing is said before the kernel says that the report is whole
    assert!(read(&words(&[(REL, 0, 3), (REL, 1, -2)])).is_empty());
}

#[test]
fn a_report_can_come_in_two_reads() {
    let mut reader = Reader::default();
    assert!(heard(&mut reader, &words(&[(REL, 0, 3)])).is_empty());
    let rest = heard(&mut reader, &words(&[(REL, 0, 4), (SYN, 0, 0)]));
    assert_eq!(rest, [Said::Move { dx: 7, dy: 0 }]);
}

#[test]
fn a_click_lands_where_the_move_before_it_ended() {
    let bytes = words(&[
        (REL, 0, 5),
        (KEY, 0x110, 1),
        (SYN, 0, 0),
        (KEY, 0x110, 0),
        (SYN, 0, 0),
    ]);
    let all = [
        Said::Move { dx: 5, dy: 0 },
        Said::Down(Button::Left),
        Said::Up(Button::Left),
    ];
    assert_eq!(read(&bytes), all);
}

#[test]
fn the_three_buttons_and_the_wheel() {
    let bytes = words(&[
        (KEY, 0x111, 1),
        (SYN, 0, 0),
        (KEY, 0x111, 0),
        (KEY, 0x112, 1),
        (SYN, 0, 0),
        (KEY, 0x112, 0),
        (SYN, 0, 0),
        (REL, 8, 1),
        (REL, 11, 120), // the same step, as parts of 120: not counted twice
        (SYN, 0, 0),
        (REL, 8, -2),
        (SYN, 0, 0),
    ]);
    let all = [
        Said::Down(Button::Right),
        Said::Up(Button::Right),
        Said::Down(Button::Middle),
        Said::Up(Button::Middle),
        Said::Wheel(1),
        Said::Wheel(-2),
    ];
    assert_eq!(read(&bytes), all);
}

#[test]
fn other_buttons_a_held_one_and_the_wheel_sideways_say_nothing() {
    let bytes = words(&[
        (KEY, 0x113, 1), // a button at the side
        (KEY, 0x113, 0),
        (KEY, 0x110, 2), // "still held"
        (KEY, 0x110, 0), // up, but never down
        (REL, 6, 1),
        (4, 4, 0x90001),
        (SYN, 0, 0),
    ]);
    assert!(read(&bytes).is_empty());
}

#[test]
fn when_the_kernel_lost_words_no_button_stays_down() {
    let mut reader = Reader::default();
    let down = heard(
        &mut reader,
        &words(&[(KEY, 0x110, 1), (SYN, 0, 0), (REL, 0, 9)]),
    );
    assert_eq!(down, [Said::Down(Button::Left)]);
    // SYN_DROPPED: what came between is gone, also an "up"
    let lost = heard(
        &mut reader,
        &words(&[(SYN, 3, 0), (REL, 0, 1), (SYN, 0, 0)]),
    );
    assert_eq!(lost, [Said::Up(Button::Left), Said::Move { dx: 1, dy: 0 }]);
}

#[test]
fn half_a_word_is_not_read() {
    let mut bytes = words(&[(REL, 0, 3), (SYN, 0, 0)]);
    bytes.extend([1, 2, 3]);
    assert_eq!(read(&bytes), [Said::Move { dx: 3, dy: 0 }]);
}

/// A kernel that is made up: what its mouse says, read for read.
#[derive(Clone, Default)]
struct Made(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    list: String,
    /// For each read of the mouse. None: the mouse is pulled out.
    reads: VecDeque<Option<Vec<u8>>>,
    held: Vec<String>,
    refuses: bool,
    opened: Vec<String>,
    read: usize,
    /// A second for each wait.
    waits: u64,
    log: Vec<String>,
}

impl Made {
    fn with(list: &str, reads: Vec<Option<Vec<u8>>>) -> Made {
        let made = Made::default();
        let mut inner = made.0.lock().unwrap();
        inner.list = list.into();
        inner.reads = reads.into();
        drop(inner);
        made
    }

    fn heard(&self) -> Vec<Said> {
        let mut all = Vec::new();
        listen_on(self, &Stop::new().unwrap(), |said| all.push(said));
        all
    }
}

impl Kernel for Made {
    type File = String;

    fn open(&self, path: &str) -> io::Result<String> {
        self.0.lock().unwrap().opened.push(path.into());
        Ok(path.into())
    }
    fn ioctl(&self, file: &String, request: Request, bytes: &mut [u8]) -> io::Result<()> {
        assert_eq!(request, Request::Hold);
        assert!(bytes.len() >= request.size());
        let mut inner = self.0.lock().unwrap();
        if inner.refuses {
            return Err(Errno::BUSY.into());
        }
        inner.held.push(file.clone());
        Ok(())
    }
    fn no_block(&self, _: &String) -> io::Result<()> {
        Ok(())
    }
    fn read(&self, file: &String, buf: &mut [u8]) -> io::Result<usize> {
        let mut inner = self.0.lock().unwrap();
        assert!(inner.held.contains(file), "read before it was held");
        assert!(file.ends_with("event4"), "only the first mouse is read");
        inner.read += 1;
        match inner.reads.pop_front() {
            Some(Some(bytes)) => {
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Some(None) => {
                inner.list.clear();
                Err(Errno::NODEV.into())
            }
            None => Err(Errno::AGAIN.into()),
        }
    }
    fn write(&self, _: &String, _: &[u8]) -> io::Result<()> {
        panic!("nothing is written to a mouse")
    }
    /// The test is over when nothing is left to read.
    fn wait(&self, file: Option<&String>, _: &Stop, _: Duration) -> Woken {
        let mut inner = self.0.lock().unwrap();
        inner.waits += 1;
        match (file, inner.reads.is_empty()) {
            (_, true) => Woken::Stop,
            (Some(_), false) => Woken::Data,
            (None, false) => Woken::Time,
        }
    }
    fn list(&self) -> String {
        String::new()
    }
    fn inputs(&self) -> String {
        self.0.lock().unwrap().list.clone()
    }
    fn now(&self) -> Duration {
        Duration::from_secs(self.0.lock().unwrap().waits)
    }
    fn log(&self, text: &str) {
        self.0.lock().unwrap().log.push(text.into());
    }
}

#[test]
fn a_mouse_is_held_and_then_heard() {
    let k = Made::with(LIST, vec![Some(words(&[(REL, 1, 4), (SYN, 0, 0)]))]);
    let all = [
        Said::Here("Razer Basilisk V3 Pro 35K".into()),
        Said::Move { dx: 0, dy: 4 },
    ];
    assert_eq!(k.heard(), all);
    let inner = k.0.lock().unwrap();
    assert_eq!(inner.opened, ["/dev/input/event4"]);
    assert_eq!(inner.held, ["/dev/input/event4"]);
}

#[test]
fn a_mouse_that_cannot_be_held_is_not_read() {
    // somebody else would hear it too: each click would count twice, once in Live's own window
    let k = Made::with(LIST, vec![Some(words(&[(REL, 1, 4), (SYN, 0, 0)]))]);
    k.0.lock().unwrap().refuses = true;
    // the made-up kernel ends a wait only when all is read: so give it a way out
    k.0.lock().unwrap().reads.clear();
    assert!(k.heard().is_empty());
    let inner = k.0.lock().unwrap();
    assert_eq!(inner.read, 0);
    assert!(
        inner.log.iter().any(|l| l.contains("event4")),
        "{:?}",
        inner.log
    );
}

#[test]
fn a_mouse_that_is_pulled_out_lets_go() {
    let down = words(&[(KEY, 0x110, 1), (SYN, 0, 0)]);
    let k = Made::with(LIST, vec![Some(down), None]);
    let all = [
        Said::Here("Razer Basilisk V3 Pro 35K".into()),
        Said::Down(Button::Left),
        Said::Up(Button::Left),
        Said::Gone,
    ];
    assert_eq!(k.heard(), all);
}

#[test]
fn a_mouse_that_comes_later_is_held_too_and_not_read() {
    let at = LIST.find("I: Bus=0003").unwrap();
    let second =
        "N: Name=\"Other\"\nH: Handlers=mouse1 event9 \nB: EV=17\nB: KEY=70000 0 0 0 0\nB: REL=3\n";
    let step = || Some(words(&[(REL, 0, 1), (SYN, 0, 0)]));
    let k = Made::with(&LIST[..at], vec![step(), step(), step()]);
    // the first mouse comes after the first look, the second one while the first is read
    k.0.lock().unwrap().list = LIST.into();
    let list = format!("{LIST}\n{second}");
    let mut all = Vec::new();
    let mut n = 0;
    listen_on(&k, &Stop::new().unwrap(), |said| {
        n += 1;
        if n == 2 {
            k.0.lock().unwrap().list.clone_from(&list);
        }
        all.push(said);
    });
    let one = Said::Move { dx: 1, dy: 0 };
    let here = Said::Here("Razer Basilisk V3 Pro 35K".into());
    assert_eq!(all, [here, one.clone(), one.clone(), one]);
    let inner = k.0.lock().unwrap();
    assert_eq!(inner.held, ["/dev/input/event4", "/dev/input/event9"]);
}

#[test]
fn no_mouse_no_file_is_opened() {
    let at = LIST.find("I: Bus=0003").unwrap();
    let k = Made::with(&LIST[..at], vec![]);
    assert!(k.heard().is_empty());
    assert!(k.0.lock().unwrap().opened.is_empty());
}
