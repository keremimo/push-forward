//! Is Push Hack's screen loaded in the Push app that runs now, and how long? Read from the process
//! itself: a file only says what a start wanted.

use crate::live::look::Proc;
use rustix::io::Errno;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

/// Does the running Push app have push_hook.so?
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hook {
    /// Cannot be read, or Push3 starts just now.
    Unknown,
    /// No Push3 runs.
    Gone,
    No,
    Yes,
}

/// Every Push3 in `proc`. One with the hook: yes. One that cannot be read: unknown.
pub fn hook_in(proc: &Path) -> Hook {
    let Ok(all) = fs::read_dir(proc) else {
        return Hook::Unknown;
    };
    let mut found = Hook::Gone;
    for one in all.flatten() {
        if !is_number(&one.file_name()) {
            continue;
        }
        match hook_of(&one.path()) {
            Hook::Yes => return Hook::Yes,
            Hook::Unknown => found = Hook::Unknown,
            Hook::No if found != Hook::Unknown => found = Hook::No,
            _ => {}
        }
    }
    found
}

fn is_number(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|n| n.parse::<u32>().is_ok())
}

/// One process. Gone: not Push3, or it ended meanwhile.
fn hook_of(process: &Path) -> Hook {
    let read = |name: &str| fs::read(process.join(name));
    let (name, line) = (read("comm"), read("cmdline"));
    let is_name = name.as_ref().is_ok_and(|n| n.trim_ascii() == b"Push3");
    let is_line = |line: &Vec<u8>| line.starts_with(b"/opt/push3/Push3");
    if !is_name && !line.as_ref().is_ok_and(is_line) {
        return match (name, line) {
            (Ok(_), Ok(_)) => Hook::Gone,
            (Err(e), _) | (_, Err(e)) if ended(&e) => Hook::Gone,
            _ => Hook::Unknown,
        };
    }
    // maps before environ. Push3 just started: hook is not mapped yet, but LD_PRELOAD is there, or
    // both are still empty
    let (maps, environment) = (read("maps"), read("environ"));
    let hook = b"/push_hook.so";
    let has = |text: &Vec<u8>| text.windows(hook.len()).any(|w| w == hook);
    if [&maps, &environment].into_iter().flatten().any(has) {
        return Hook::Yes;
    }
    match (maps, environment) {
        (Err(e), _) | (_, Err(e)) if ended(&e) => Hook::Gone,
        (Ok(maps), Ok(environment)) if !maps.is_empty() && !environment.is_empty() => Hook::No,
        _ => Hook::Unknown,
    }
}

fn ended(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || Errno::from_io_error(e) == Some(Errno::SRCH)
}

/// Age of the youngest process named Push3: the hook loads with it. It ignores the display mode in its
/// first 8 s (BOOT_GRACE_SECS in push_hook.c), a splash inside that time is never drawn.
#[allow(dead_code)] // the screen needs it
pub fn age(proc: &Proc) -> Option<Duration> {
    let up = proc.uptime()?;
    let all = fs::read_dir(&proc.0).ok()?.flatten();
    let ages = all
        .filter(|one| is_number(&one.file_name()))
        .filter_map(|one| {
            let name = fs::read(one.path().join("comm")).ok()?;
            if name.trim_ascii() != b"Push3" {
                return None;
            }
            let start = start(&fs::read_to_string(one.path().join("stat")).ok()?)?;
            Some(up.saturating_sub(start))
        });
    ages.min()
}

/// Field 22 of /proc/N/stat, in 1/100 s. The name is field 2 and can hold spaces and brackets.
fn start(stat: &str) -> Option<Duration> {
    let (_, rest) = stat.rsplit_once(')')?;
    let ticks: u64 = rest.split_whitespace().nth(19)?.parse().ok()?;
    Some(Duration::from_millis(ticks.checked_mul(10)?))
}

#[cfg(test)]
#[path = "tests/hook.rs"]
pub mod tests;
