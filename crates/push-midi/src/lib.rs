//! Push 3's buttons, pads, encoders and lights, straight through the kernel's sequencer
//! (`/dev/snd/seq`): no C library, no other program. Same bytes as core/alsaseq:
//! tests/recorded.rs replays what Go sent and read.
//!
//! USB-A: nothing opens `/dev/snd` in the first 30 s after power on, else a device on that port can
//! stay dead until the next power off. So [`Out::open`] and [`listen`] want a [`Settled`].

pub mod buttons;
mod event;
#[doc(hidden)] // for the tests and examples/seqcheck.rs
pub mod kernel;
mod listen;
mod out;
mod ports;
mod settle;
mod sys;

pub use event::{Event, Raw, events, kind, raw};
pub use listen::{Got, Names, Source, listen};
pub use out::Out;
pub use ports::{Addr, Caps, Port, find, parse_ports, ports, subscribed};
pub use settle::{Settled, wait_settled};
pub use sys::Stop;

/// One line for the log. Not eprintln: it panics when nobody reads or the disk is full.
fn log(text: &str) {
    use std::io::Write;
    let _ = std::io::stderr().write_all(format!("midi: {text}\n").as_bytes());
}
