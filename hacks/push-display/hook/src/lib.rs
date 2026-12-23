//! screen hook of Push3 (LD_PRELOAD). lives inside Live's own app: crash here = no screen on stage.
//! in doubt: call the real function, do nothing else.
//!
//! frame, line, midi, plugins: pure logic, tested anywhere.
//! exports: functions Push3 calls. shm: shared files, system calls. only these two have unsafe.
//! state: what hook does per call. log: log file.

pub mod frame;
pub mod line;
pub mod midi;
pub mod plugins;

// not in unit tests: test program must keep its own write and open
#[cfg(all(target_os = "linux", not(test)))]
mod exports;
#[cfg(all(target_os = "linux", not(test)))]
mod log;
#[cfg(all(target_os = "linux", not(test)))]
mod shm;
#[cfg(all(target_os = "linux", not(test)))]
mod state;

#[cfg(test)]
mod random_test;
#[cfg(test)]
mod splash_test;
