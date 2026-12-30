//! Numbers and names of the controls of Push 2 and Push 3. Tables only, no system calls: builds on
//! every system. Bytes in and out: push-midi, on the Push.
#![forbid(unsafe_code)]

pub mod buttons;
mod model;

pub use model::Model;
