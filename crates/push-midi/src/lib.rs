//! Push 3's buttons, pads, encoders and lights, straight through the kernel's sequencer
//! (`/dev/snd/seq`): no C library, no other program. Same bytes as the Go code of before:
//! tests/recorded.rs replays what Go sent and read.
//!
//! USB-A: nothing opens `/dev/snd` in the first 30 s after power on, else a device on that port can
//! stay dead until the next power off. So [`Out::open`] and [`listen`] want a [`Settled`].

mod event;
#[doc(hidden)] // for the tests and examples/seqcheck.rs
pub mod kernel;
mod listen;
pub mod mouse;
mod out;
mod ports;
mod settle;
mod sys;
pub mod stick;
pub mod touchpad;

pub use event::{Event, Raw, events, kind, raw};
pub use listen::{Got, Names, Source, listen, listen_all};
pub use out::Out;
pub use ports::{Addr, Caps, Port, find, parse_ports, ports, subscribed, unread};
pub use push_map::buttons;
pub use settle::{Settled, wait_settled};
pub use sys::Stop;

/// Who writes our lines for the log. Not set: standard error, without a time.
static LOG: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Once, before anything else of this crate.
pub fn log_to(write: fn(&str)) {
    let _ = LOG.set(write);
}

/// One line. Not eprintln: it panics when nobody reads or the disk is full.
fn log(text: &str) {
    use std::io::Write;
    let line = format!("midi: {text}");
    match LOG.get() {
        Some(write) => write(&line),
        None => _ = std::io::stderr().write_all(format!("{line}\n").as_bytes()),
    }
}
