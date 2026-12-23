//! USB-A safety: nothing opens /dev/snd before 30 s after power on.

use crate::log;
use std::time::Duration;

const SETTLE_SECS: f64 = 30.0;

/// Proof that the USB ports had their time. Only [`wait_settled`] makes one.
pub struct Settled(());

/// Waits until 30 s after power on. Later: returns at once.
pub fn wait_settled() -> Settled {
    let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let wait = settle_time(&up);
    if !wait.is_zero() {
        log(&format!(
            "first use in {:.1} s, USB-A safety",
            wait.as_secs_f64()
        ));
        std::thread::sleep(wait);
    }
    Settled(())
}

/// Text of /proc/uptime. Not readable: no wait, as in Go.
pub fn settle_time(uptime: &str) -> Duration {
    let up = uptime.split_whitespace().next();
    let up = up.and_then(|u| u.parse().ok()).unwrap_or(SETTLE_SECS);
    // NaN: 0
    Duration::try_from_secs_f64((SETTLE_SECS - up).clamp(0.0, SETTLE_SECS)).unwrap_or_default()
}
