//! log lines: stderr. whole lines at once: watcher, worker and guard write there.

use std::io::Write;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static NAME: OnceLock<&str> = OnceLock::new();

/// Of this process, before each line. "": none. Not set: "parts".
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
    let name = match *name {
        "" => String::new(),
        name => format!("{name}: "),
    };
    let _ = std::io::stderr().write_all(format!("{} {name}{text}\n", stamp(now)).as_bytes());
}

/// What somebody else made, for one line.
pub fn plain(text: &[u8]) -> String {
    let one = |c: char| if c.is_control() { '?' } else { c };
    String::from_utf8_lossy(text).chars().map(one).collect()
}

/// 2026/12/23 07:08:09Z
pub fn stamp(secs: u64) -> String {
    let [year, month, day, h, m, s] = crate::clock::date(secs);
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
