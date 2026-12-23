//! The screen without Push3 and without the hook, straight over USB. Only while Push3 is stopped: who
//! claims the screen first has it. Drop it before Push3 starts again.
//!
//! The same bytes as Push3 sends: 16 bytes, then the frame two times. The screen goes dark after about
//! 2 s without a frame, so the last one is sent again.

use crate::link::lock;
use crate::usbfs::Interface;
use push_draw::{Frame, new_frame, to_wire};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Ableton.
const VENDOR: &str = "2982";
const HEAD: [u8; 16] = [0xFF, 0xCC, 0xAA, 0x88, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// At most 30 frames a second.
const FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / 30);
const KEEP_ALIVE: Duration = Duration::from_millis(500);

struct Next {
    /// As it goes over the wire.
    frame: Box<Frame>,
    new: bool,
    stop: bool,
}

struct Shared {
    next: Mutex<Next>,
    wake: Condvar,
}

/// Released on drop, and drop waits for it: Push3 can start right after.
pub struct Usb {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Usb {
    /// Takes the screen, black until the first `show`. An error while Push3 has it.
    pub fn claim() -> io::Result<Self> {
        let device = find(Path::new("/sys/bus/usb/devices"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Push 3 not found on USB"))?;
        let to = Interface::claim(&device).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("claim screen interface (is Push3 still running?): {e}"),
            )
        })?;
        Self::start(move |part| to.send(part))
    }

    /// `send` is dropped before drop of Usb comes back.
    fn start(send: impl FnMut(&[u8]) -> io::Result<()> + Send + 'static) -> io::Result<Self> {
        let mut frame = new_frame();
        to_wire(&new_frame(), &mut frame);
        let shared = Arc::new(Shared {
            next: Mutex::new(Next {
                frame,
                new: true,
                stop: false,
            }),
            wake: Condvar::new(),
        });
        let theirs = shared.clone();
        let thread = std::thread::Builder::new()
            .name("push-usb".into())
            .spawn(move || run(&theirs, send))?;
        Ok(Usb {
            shared,
            thread: Some(thread),
        })
    }

    /// The next frame. One that was not sent yet is left out.
    pub fn show(&self, f: &Frame) {
        let mut next = lock(&self.shared.next);
        to_wire(f, &mut next.frame);
        next.new = true;
        drop(next);
        self.shared.wake.notify_one();
    }
}

impl Drop for Usb {
    fn drop(&mut self) {
        lock(&self.shared.next).stop = true;
        self.shared.wake.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(shared: &Shared, mut send: impl FnMut(&[u8]) -> io::Result<()>) {
    let mut wire = new_frame();
    let mut last = Instant::now();
    let mut said = String::new();
    loop {
        let mut next = lock(&shared.next);
        loop {
            if next.stop {
                return;
            }
            let pause = if next.new { FRAME_TIME } else { KEEP_ALIVE };
            let left = pause.saturating_sub(last.elapsed());
            if left.is_zero() {
                break;
            }
            next = shared
                .wake
                .wait_timeout(next, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if next.new {
            std::mem::swap(&mut next.frame, &mut wire);
            next.new = false;
        }
        drop(next);
        last = Instant::now();
        let sent = send(&HEAD)
            .and_then(|()| send(&wire[..]))
            .and_then(|()| send(&wire[..]));
        // a line only when it changes
        let now = sent.err().map(|e| e.to_string()).unwrap_or_default();
        if now != said {
            if !now.is_empty() {
                crate::log(format_args!("push-screen: usb: {now}"));
            }
            said = now;
        }
    }
}

/// The Push in the kernel's list of USB devices, as its file in /dev.
fn find(devices: &Path) -> Option<PathBuf> {
    let mut all: Vec<_> = std::fs::read_dir(devices)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path()))
        .collect();
    all.sort();
    all.iter().find_map(|d| {
        let text = |name: &str| std::fs::read_to_string(d.join(name)).unwrap_or_default();
        let number = |name| text(name).trim().parse().ok().filter(|n: &u32| *n > 0);
        if text("idVendor").trim() != VENDOR {
            return None;
        }
        let (bus, dev) = (number("busnum")?, number("devnum")?);
        Some(format!("/dev/bus/usb/{bus:03}/{dev:03}").into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{Folder, frame};
    use std::sync::mpsc::{Receiver, channel};

    /// A screen of our own: each part, and when.
    fn screen(works: bool) -> (Usb, Receiver<(Vec<u8>, Instant)>) {
        let (tx, rx) = channel();
        let usb = Usb::start(move |part| {
            let _ = tx.send((part.to_vec(), Instant::now()));
            works.then_some(()).ok_or(io::ErrorKind::TimedOut.into())
        });
        (usb.unwrap(), rx)
    }

    fn wire(f: &Frame) -> Vec<u8> {
        let mut w = new_frame();
        to_wire(f, &mut w);
        w.to_vec()
    }

    #[test]
    fn frames_go_out_as_push3_sends_them() {
        let (usb, rx) = screen(true);
        let got = || {
            let head = rx.recv().unwrap();
            assert_eq!(head.0, HEAD);
            let (a, b) = (rx.recv().unwrap().0, rx.recv().unwrap().0);
            assert!(a == b, "both halves");
            (a, head.1)
        };
        let (first, t0) = got();
        assert!(first == wire(&new_frame()), "black first");
        // nothing new: again after 500 ms
        let (again, t1) = got();
        assert!(again == first && t1 - t0 >= KEEP_ALIVE);
        // the newest one, also if one before it was not sent yet
        for i in 0..20 {
            usb.show(&frame(i));
            usb.show(&frame(i + 1));
            while got().0 != wire(&frame(i + 1)) {}
        }
        drop(usb);
        while rx.try_recv().is_ok() {}
        assert!(rx.recv().is_err(), "sender lives");
    }

    #[test]
    fn not_more_than_30_a_second() {
        let start = Instant::now();
        let (usb, rx) = screen(true);
        let mut at = vec![];
        while at.len() < 10 {
            usb.show(&frame(1));
            while let Ok(p) = rx.try_recv() {
                at.extend((p.0 == HEAD).then_some(p.1));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(usb);
        // each one can be late on a slow computer, but all together never early
        assert!(at[9] - start >= FRAME_TIME * 10);
        let fastest = at.windows(2).map(|w| w[1] - w[0]).min().unwrap();
        assert!(fastest < KEEP_ALIVE, "a new frame waits for the 500 ms");
    }

    #[test]
    fn a_broken_screen_is_tried_again() {
        let (usb, rx) = screen(false);
        for _ in 0..2 {
            assert_eq!(rx.recv().unwrap().0, HEAD); // nothing after a failed one
        }
        let t = Instant::now();
        drop(usb);
        assert!(t.elapsed() < KEEP_ALIVE / 2, "drop waits");
    }

    #[test]
    fn finds_the_push() {
        let dir = Folder::new();
        assert_eq!(find(&dir.0), None);
        let device = |name: &str, files: [&str; 3]| {
            std::fs::create_dir(dir.0.join(name)).unwrap();
            for (file, text) in ["idVendor", "busnum", "devnum"].iter().zip(files) {
                std::fs::write(dir.0.join(name).join(file), text).unwrap();
            }
        };
        device("1-1", ["1d6b\n", "1\n", "1\n"]);
        device("1-2", ["2982\n", "0\n", "x\n"]);
        assert_eq!(find(&dir.0), None);
        device("1-3", ["2982\n", "1\n", "12\n"]);
        assert_eq!(find(&dir.0), Some("/dev/bus/usb/001/012".into()));
        assert_eq!(find(&dir.0.join("none")), None);
    }
}
