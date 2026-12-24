//! log lines: stderr, the same as Go's. whole lines at once: both write there.

use std::io::Write;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static NAME: OnceLock<&str> = OnceLock::new();

/// Of this process, before each line. Else "parts".
pub fn set_name(name: &'static str) {
    let _ = NAME.set(name);
}

pub fn line(text: &str) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let text = text.trim_end().replace('\n', " | ");
    let name = NAME.get().unwrap_or(&"parts");
    // not eprintln: it panics when nobody reads or disk is full
    let _ = std::io::stderr().write_all(format!("{} {name}: {text}\n", stamp(now)).as_bytes());
}

/// 2026/12/23 07:08:09Z
pub fn stamp(secs: u64) -> String {
    // year starts in March: leap day is its last. 719468: days from 0000-03-01 to 1970-01-01
    let days = secs / 86400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097); // 400 years
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    let year = era * 400 + year + next;
    format!("{year:04}/{month:02}/{day:02} {h:02}:{m:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_utc() {
        for (secs, want) in [
            (0, "1970/01/01 00:00:00Z"),
            (951_782_399, "2000/02/28 23:59:59Z"),
            (951_782_400, "2000/02/29 00:00:00Z"),
            (1_735_689_599, "2024/12/31 23:59:59Z"),
            (1_798_009_689, "2026/12/23 07:08:09Z"),
            (4_107_542_400, "2100/03/01 00:00:00Z"),
        ] {
            assert_eq!(stamp(secs), want);
        }
    }
}
