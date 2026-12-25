//! Time as text: RFC 3339, as Go writes it into JSON. We write UTC, and read any offset.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Go's word for "never".
pub const NEVER: &str = "0001-01-01T00:00:00Z";

/// Year, month, day, hour, minute, second.
pub fn date(secs: u64) -> [u64; 6] {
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
    let year = era * 400 + year + next;
    [
        year,
        month,
        day,
        secs / 3600 % 24,
        secs / 60 % 60,
        secs % 60,
    ]
}

pub fn write(at: SystemTime) -> String {
    let at = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let [y, mo, d, h, m, s] = date(at.as_secs());
    let part = format!(".{:09}", at.subsec_nanos());
    let part = part.trim_end_matches('0').trim_end_matches('.');
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}{part}Z")
}

/// None: no time, or one before 1970. So also Go's "never".
pub fn read(text: &str) -> Option<SystemTime> {
    let number = |from: usize, to: usize| {
        let text = text.get(from..to)?;
        let digits = text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse::<i64>().ok())?
    };
    let sign = |at: usize, any: &[u8]| any.contains(text.as_bytes().get(at)?).then_some(());
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (h, m, s) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    for (at, any) in [(4, b"-"), (7, b"-"), (10, b"T"), (13, b":"), (16, b":")] {
        sign(at, any)?;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || h > 23 || m > 59 || s > 60 {
        return None;
    }
    let mut rest = &text[19..];
    let mut nanos = 0;
    if let Some(part) = rest.strip_prefix('.') {
        let end = part.find(|c: char| !c.is_ascii_digit())?;
        nanos = format!("{:0<9.9}", &part[..end]).parse().ok()?;
        rest = &part[end..];
    }
    let offset = match rest.as_bytes() {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let at = text.len() - 5;
            let secs = number(at, at + 2)? * 3600 + number(at + 3, at + 5)? * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    // days since 1970, the other way round as `date`
    let year = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = 365 * year + year / 4 - year / 100 + year / 400 + of_year - 719_468;
    let secs = days * 86400 + h * 3600 + m * 60 + s - offset;
    let secs = u64::try_from(secs).ok()?;
    UNIX_EPOCH.checked_add(Duration::new(secs, nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_of_go_are_read_and_ours_are_utc() {
        for (text, secs, nanos, ours) in [
            (
                "2026-12-22T10:00:00Z",
                1_797_933_600,
                0,
                "2026-12-22T10:00:00Z",
            ),
            (
                "2026-12-22T12:30:00.5+02:30",
                1_797_933_600,
                500_000_000,
                "2026-12-22T10:00:00.5Z",
            ),
            (
                "2026-12-21T23:00:00.000000001-11:00",
                1_797_933_600,
                1,
                "2026-12-22T10:00:00.000000001Z",
            ),
            (
                "2000-02-29T00:00:00Z",
                951_782_400,
                0,
                "2000-02-29T00:00:00Z",
            ),
            ("1970-01-01T00:00:00Z", 0, 0, "1970-01-01T00:00:00Z"),
        ] {
            let time = UNIX_EPOCH + Duration::new(secs, nanos);
            assert_eq!(read(text), Some(time), "{text}");
            assert_eq!(write(time), ours);
        }
        for bad in [
            NEVER,
            "",
            "2026-12-22",
            "2026-12-22T10:00:00",
            "2026-13-22T10:00:00Z",
            "2026-12-22T10:00:00.5",
            "2026-12-22T10:00:00+0200",
            "x026-12-22T10:00:00Z",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
