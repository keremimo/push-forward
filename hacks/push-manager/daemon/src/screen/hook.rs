//! How long Push3 runs, and with it the hook: it ignores our pictures for its first 8 s.

use rustix::time::{ClockId, clock_gettime};
use std::fs;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// BOOT_GRACE_SECS of the hook.
pub const GRACE: Duration = Duration::from_secs(8);

/// Field 22 of /proc/N/stat, in 1/100 s after the start of the Push. Field 2 is the name: it can have
/// spaces and brackets.
fn started(stat: &str) -> Option<u64> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// Of the youngest Push3. None: it does not run.
fn age() -> Option<Duration> {
    let now = clock_gettime(ClockId::Boottime);
    let now = Duration::new(now.tv_sec as u64, now.tv_nsec as u32);
    let start = fs::read_dir("/proc").ok()?.flatten().filter_map(|dir| {
        let number = dir.file_name().to_str()?.parse::<u32>().ok()?;
        let read = |what| fs::read_to_string(format!("/proc/{number}/{what}")).ok();
        (read("comm")?.trim() == "Push3").then(|| started(&read("stat")?))?
    });
    let start = Duration::from_millis(start.max()? * 10);
    Some(now.saturating_sub(start))
}

/// Until it is so old. false: not within `limit`.
pub fn wait_age(least: Duration, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    loop {
        let age = age();
        if age.is_some_and(|a| a >= least) {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        // reading all of /proc is not free: with an age we know how long
        let left = age.map_or(Duration::from_millis(500), |a| least.saturating_sub(a));
        sleep(left.max(Duration::from_millis(100)));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn start_of_a_program() {
        let rest = "S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 4321 20 21";
        assert_eq!(super::started(&format!("77 (Push3) {rest}")), Some(4321));
        assert_eq!(
            super::started(&format!("77 (a) b (c d) {rest}")),
            Some(4321)
        );
        assert_eq!(super::started("77 (Push3) S 1 2"), None);
        assert_eq!(super::started(""), None);
    }
}
