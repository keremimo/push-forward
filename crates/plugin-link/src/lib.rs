//! thin VST3 in front of a real, unchanged one. runs inside Live: a crash here ends Live on stage.
//! in doubt: call the real plugin, do nothing else.
//!
//! audio: Live gets the real plugin's own audio object. nothing of ours runs in process().
//! link: thread and socket to the window, one for each device. blocked while no window is open.
//! view: the plugin's own window, on the screen that Live has. runs on the link's thread, only while a
//!   page shows it.
//! wire: messages on the socket, and which window values may go in. pure logic.
//! com, real, wrap: VST3 itself. only these three have unsafe.
//!   com: layout of the interfaces. real: calls into the plugin and Live. wrap: what Live calls.

mod link;
mod view;
mod wire;

#[allow(unsafe_code)]
mod com;
#[allow(unsafe_code)]
mod real;
#[cfg(test)]
#[allow(unsafe_code)]
mod tests;
#[allow(unsafe_code)]
mod wrap;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// a panic elsewhere must not make this one panic too
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
