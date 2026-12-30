//! A mouse on the USB port: what it says, straight from the kernel (`/dev/input/event*`).
//!
//! We hold it alone, for as long as its file is open: nobody else hears it. The Push has an X server
//! that takes every mouse, and on its screen is Live's own window, which nobody sees. Without the
//! hold each click would also go there. A mouse that cannot be held is not read.
//!
//! - Which device is a mouse: it has a way sideways, a way up and down, and a left button. The list
//!   is `/proc/bus/input/devices`, and each line of bits there counts in words of 64: this is for a
//!   Push, not for a small computer.
//! - A device that also types is not taken: a keyboard on the USB port reaches Live through X, with
//!   Live's own shortcuts, and that must stay.
//! - A word of the kernel is 24 bytes: the time (16), kind, code (2 each), value (4). What belongs
//!   together ends with a word of its own, and only then it is said: else a click could come before
//!   the move that the mouse made with it.
//! - All mice are held, the first one is read. One that comes later is found within a second.
//!
//! Like `/dev/snd`, nothing here is opened in the first 30 s after power on: [`listen`] wants a
//! [`Settled`].

use crate::kernel::{Kernel, Request, Woken};
pub use crate::stick::Button;
use crate::{Settled, Stop};
use std::io;
use std::time::Duration;

/// What a mouse said.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Said {
    /// A mouse is ours from now on: its name.
    Here(String),
    /// As the mouse counts. Right and down are above 0.
    Move {
        dx: i32,
        dy: i32,
    },
    Down(Button),
    Up(Button),
    /// Steps of the wheel. Away from the hand is above 0: up.
    Wheel(i32),
    /// It went. Its buttons are up: that was said before.
    Gone,
}

/// A mouse in the kernel's list.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Found {
    /// Its file in `/dev/input`.
    pub event: String,
    pub name: String,
}

const DIR: &str = "/dev/input";
/// So often we look for a mouse that came.
const LOOK: Duration = Duration::from_secs(1);
/// Bytes of one word.
const WORD: usize = 24;

// kinds of words, and their codes
const SYN: u16 = 0;
const KEY: u16 = 1;
const REL: u16 = 2;
const REPORT: u16 = 0;
const DROPPED: u16 = 3;
const X: u16 = 0;
const Y: u16 = 1;
const WHEEL: u16 = 8;
const LEFT: u16 = 0x110;
/// Keys that a mouse does not have: Enter, A, Space.
const TYPES: [usize; 3] = [28, 30, 57];
const BUTTONS: [Button; 3] = [Button::Left, Button::Right, Button::Middle];

/// Is bit `n` set in a line of the list? The last word there has bit 0.
fn bit(words: &str, n: usize) -> bool {
    let word = words.split_whitespace().rev().nth(n / 64);
    word.and_then(|w| u64::from_str_radix(w, 16).ok())
        .is_some_and(|w| w >> (n % 64) & 1 == 1)
}

/// The mice in `/proc/bus/input/devices`, in its order.
pub fn mice(list: &str) -> Vec<Found> {
    let one = |block: &str| {
        let line = |start: &str| block.lines().find_map(|l| l.strip_prefix(start));
        let event = line("H: Handlers=")?
            .split_whitespace()
            .find(|h| h.strip_prefix("event").is_some_and(digits))?;
        let (ev, rel, key) = (line("B: EV=")?, line("B: REL=")?, line("B: KEY=")?);
        let moves = bit(ev, REL.into()) && bit(rel, X.into()) && bit(rel, Y.into());
        let clicks = bit(ev, KEY.into()) && bit(key, LEFT.into());
        let types = TYPES.iter().any(|k| bit(key, *k));
        (moves && clicks && !types).then(|| Found {
            event: event.into(),
            name: line("N: Name=")
                .unwrap_or_default()
                .trim_matches('"')
                .into(),
        })
    };
    list.split("\n\n").filter_map(one).collect()
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Makes what a mouse said from the bytes of its file.
#[derive(Default)]
pub struct Reader {
    /// What came since the last whole report.
    dx: i32,
    dy: i32,
    wheel: i32,
    /// As `BUTTONS`.
    down: [bool; 3],
}

impl Reader {
    /// Bytes as one read gave them. The kernel gives whole words only.
    pub fn feed(&mut self, bytes: &[u8], hear: &mut impl FnMut(Said)) {
        for word in bytes.chunks_exact(WORD) {
            let kind = u16::from_le_bytes([word[16], word[17]]);
            let code = u16::from_le_bytes([word[18], word[19]]);
            let value = i32::from_le_bytes([word[20], word[21], word[22], word[23]]);
            match (kind, code) {
                (SYN, REPORT) => self.say(hear),
                // the kernel had no room: words are gone, also the "up" of a button
                (SYN, DROPPED) => {
                    (self.dx, self.dy, self.wheel) = (0, 0, 0);
                    self.let_go(hear);
                }
                (REL, X) => self.dx = self.dx.saturating_add(value),
                (REL, Y) => self.dy = self.dy.saturating_add(value),
                (REL, WHEEL) => self.wheel = self.wheel.saturating_add(value),
                // 2 is "still held"
                (KEY, _) if value == 0 || value == 1 => self.button(code, value == 1, hear),
                _ => {}
            }
        }
    }

    fn button(&mut self, code: u16, down: bool, hear: &mut impl FnMut(Said)) {
        let Some(at) = code.checked_sub(LEFT).map(usize::from) else {
            return;
        };
        if self.down.get(at).is_none_or(|was| *was == down) {
            return;
        }
        // the button changes where the mouse is now
        self.say(hear);
        self.down[at] = down;
        hear(match down {
            true => Said::Down(BUTTONS[at]),
            false => Said::Up(BUTTONS[at]),
        });
    }

    fn say(&mut self, hear: &mut impl FnMut(Said)) {
        let (dx, dy, wheel) = (self.dx, self.dy, self.wheel);
        (self.dx, self.dy, self.wheel) = (0, 0, 0);
        if (dx, dy) != (0, 0) {
            hear(Said::Move { dx, dy });
        }
        if wheel != 0 {
            hear(Said::Wheel(wheel));
        }
    }

    /// No button of this mouse is down any more.
    pub fn let_go(&mut self, hear: &mut impl FnMut(Said)) {
        for (at, button) in BUTTONS.into_iter().enumerate() {
            if std::mem::take(&mut self.down[at]) {
                hear(Said::Up(button));
            }
        }
    }
}

/// Holds every mouse and says what the first one says, until `stop`. On a thread of its own.
pub fn listen(settled: &Settled, stop: &Stop, hear: impl FnMut(Said)) {
    listen_on(&settled.kernel(), stop, hear);
}

/// [`listen`] on any kernel.
pub fn listen_on<K: Kernel>(k: &K, stop: &Stop, mut hear: impl FnMut(Said)) {
    // held, and not read: a second mouse, until the first one goes
    let mut others: Vec<(Found, K::File)> = Vec::new();
    // said once for each one that we could not hold
    let mut refused: Vec<String> = Vec::new();
    let mut buf = [0; 64 * WORD];
    loop {
        look(k, None, &mut others, &mut refused);
        if others.is_empty() {
            match k.wait(None, stop, LOOK) {
                Woken::Stop => return,
                _ => continue,
            }
        }
        let (mouse, file) = others.remove(0);
        hear(Said::Here(mouse.name.clone()));
        let mut reader = Reader::default();
        let mut looked = k.now();
        let stopped = loop {
            match k.wait(Some(&file), stop, LOOK) {
                Woken::Stop => break true,
                Woken::Data => match k.read(&file, &mut buf) {
                    Ok(0) => break false,
                    Ok(n) => reader.feed(&buf[..n], &mut hear),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // pulled out
                    Err(_) => break false,
                },
                Woken::Time => {}
            }
            // a second mouse must be held too, as soon as it is there
            let now = k.now();
            if now.saturating_sub(looked) >= LOOK {
                looked = now;
                if !look(k, Some(&mouse), &mut others, &mut refused) {
                    break false;
                }
            }
        };
        reader.let_go(&mut hear);
        if stopped {
            return;
        }
        k.log(&format!("mouse: {} went ({})", mouse.name, mouse.event));
        hear(Said::Gone);
        // its file is closed here, and the hold ends with it
        drop(file);
        // not at once: one that is still in the list and cannot be read would turn us in a circle
        if k.wait(None, stop, LOOK) == Woken::Stop {
            return;
        }
    }
}

/// Brings `others` in line with the kernel's list: a new mouse is opened and held, one that went is
/// closed. The order stays. false: the one that is read is not in the list any more.
fn look<K: Kernel>(
    k: &K,
    read: Option<&Found>,
    others: &mut Vec<(Found, K::File)>,
    refused: &mut Vec<String>,
) -> bool {
    let found = mice(&k.inputs());
    others.retain(|(m, _)| found.contains(m));
    refused.retain(|event| found.iter().any(|m| m.event == *event));
    let there = read.is_none_or(|m| found.contains(m));
    for mouse in found {
        if read == Some(&mouse) || others.iter().any(|(m, _)| *m == mouse) {
            continue;
        }
        match hold(k, &mouse.event) {
            Ok(file) => {
                k.log(&format!("mouse: {} is ours ({})", mouse.name, mouse.event));
                refused.retain(|event| *event != mouse.event);
                others.push((mouse, file));
            }
            Err(e) if !refused.contains(&mouse.event) => {
                let (name, event) = (&mouse.name, &mouse.event);
                k.log(&format!(
                    "mouse: {name} ({event}) cannot be held: {e}. It is not read"
                ));
                refused.push(mouse.event);
            }
            Err(_) => {}
        }
    }
    there
}

/// The file of a mouse that only we hear. An error: nothing of it is open.
fn hold<K: Kernel>(k: &K, event: &str) -> io::Result<K::File> {
    let file = k.open(&format!("{DIR}/{event}"))?;
    k.ioctl(&file, Request::Hold, &mut 1_i32.to_ne_bytes())?;
    k.no_block(&file)?;
    Ok(file)
}

#[cfg(test)]
mod tests;
