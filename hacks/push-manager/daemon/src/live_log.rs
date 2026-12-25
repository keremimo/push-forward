//! One line in Live's own Log.txt when Live is up: so Ableton's support sees that Push Hack is there.
//! Live empties the file at each start, so the line comes some seconds after that.

use crate::live::look::{Part, Proc};
use crate::{clock, log};
use rustix::fs::{Mode, OFlags, open};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::{self, sleep};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Live opens its log in its first second.
const GRACE: Duration = Duration::from_secs(8);
const RUNS: Duration = Duration::from_secs(5);
const GONE: Duration = Duration::from_secs(3);

/// Until our end. `configs`: the folder with "Live 12..." in it. `hacks`: <push-hack>/hacks.
pub fn begin(configs: PathBuf, hacks: PathBuf, version: String) {
    let run = move || {
        let (proc, mut done) = (Proc::default(), None);
        loop {
            let all = proc.stack().unwrap_or_default();
            let live = all.into_iter().find(|p| p.part == Part::Live);
            let Some(live) = live else {
                done = None;
                sleep(GONE);
                continue;
            };
            if done.as_ref() != Some(&live) {
                sleep(GRACE);
                match mark(&configs, &hacks, &version, SystemTime::now(), offset()) {
                    Ok(path) => {
                        log::line(&format!("live log marker: wrote to {}", path.display()));
                        done = Some(live);
                    }
                    Err(e) => log::line(&format!("live log marker: {e}")),
                }
            }
            sleep(RUNS);
        }
    };
    if let Err(e) = thread::Builder::new().name("live-log".into()).spawn(run) {
        log::line(&format!("live log marker: {e}"));
    }
}

/// In the form of Live's own lines. The file must be there, and a plain one: we are root.
fn mark(
    configs: &Path,
    hacks: &Path,
    version: &str,
    now: SystemTime,
    offset: i64,
) -> io::Result<PathBuf> {
    let path = newest(configs).ok_or_else(|| io::Error::other("no Live Log.txt found"))?;
    let now = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let [year, month, day, h, m, s] = clock::date(now.as_secs().saturating_add_signed(offset));
    let micros = now.subsec_micros();
    let text = format!(
        "{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{micros:06}: info: push-hack loaded: {}\n",
        installed(hacks, version)
    );
    let flags =
        OFlags::WRONLY | OFlags::APPEND | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut file = File::from(open(&path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Log.txt is no plain file"));
    }
    file.write_all(text.as_bytes())?;
    Ok(path)
}

/// There can be several versions of Live. The one that runs has written last.
fn newest(configs: &Path) -> Option<PathBuf> {
    let all = fs::read_dir(configs).ok()?.flatten();
    let all = all.filter(|e| e.file_name().as_encoded_bytes().starts_with(b"Live "));
    let logs = all.map(|e| e.path().join("Log.txt"));
    logs.filter_map(|log| Some((fs::metadata(&log).ok()?.modified().ok()?, log)))
        .max()
        .map(|(_, log)| log)
}

/// "push-display v0.1.0, push-manager v0.1.0"
fn installed(hacks: &Path, version: &str) -> String {
    let all = fs::read_dir(hacks).into_iter().flatten().flatten();
    let mut all: Vec<_> = all
        .filter_map(|hack| {
            let text = fs::read(hack.path().join("hack.json")).ok()?;
            let all: Value = serde_json::from_slice(&text).ok()?;
            let id = all["id"].as_str().filter(|id| !id.is_empty())?;
            Some(format!(
                "{id} v{}",
                all["version"].as_str().unwrap_or_default()
            ))
        })
        .collect();
    all.sort();
    match all.is_empty() {
        true => format!("push-manager v{version}"),
        false => all.join(", "),
    }
}

/// Live writes local time. From `date`: reading time zones needs `unsafe` or another crate.
fn offset() -> i64 {
    let mut command = Command::new("date");
    command.arg("+%z");
    let said = crate::short::output(command, false, Duration::from_secs(3));
    read_offset(said.unwrap_or_default().trim()).unwrap_or(0)
}

/// +0530
fn read_offset(text: &str) -> Option<i64> {
    let (sign, digits) = text.split_at_checked(1)?;
    let n: i64 = digits.parse().ok().filter(|n| (0..=1500).contains(n))?;
    let secs = (n / 100 * 60 + n % 100) * 60;
    match sign {
        "+" => Some(secs),
        "-" => Some(-secs),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;

    #[test]
    fn the_line_goes_into_the_log_that_live_writes() {
        let t = Folder::new();
        let (configs, hacks) = (t.0.join("Ableton"), t.0.join("hacks"));
        let at = UNIX_EPOCH + Duration::from_micros(1_798_000_000_000_042);
        let mark = |version| mark(&configs, &hacks, version, at, 3600);
        assert_eq!(mark("9").unwrap_err().to_string(), "no Live Log.txt found");
        for (name, age) in [("Live 11.3", 100), ("Live 12.1", 5), ("Other", 0)] {
            fs::create_dir_all(configs.join(name)).unwrap();
            fs::write(configs.join(name).join("Log.txt"), "first\n").unwrap();
            let log = File::options()
                .write(true)
                .open(configs.join(name).join("Log.txt"));
            let time = SystemTime::now() - Duration::from_secs(age);
            log.unwrap().set_modified(time).unwrap();
        }
        let log = configs.join("Live 12.1/Log.txt");
        assert_eq!(mark("9").unwrap(), log);
        for (id, text) in [
            ("b", r#"{"id":"b","version":"0.2"}"#),
            ("a", r#"{"id":"a","version":"1"}"#),
            ("x", "{"),
        ] {
            fs::create_dir_all(hacks.join(id)).unwrap();
            fs::write(hacks.join(id).join("hack.json"), text).unwrap();
        }
        mark("9").unwrap();
        let start = "2026-12-23T05:26:40.000042: info: push-hack loaded: ";
        let want = format!("first\n{start}push-manager v9\n{start}a v1, b v0.2\n");
        assert_eq!(fs::read_to_string(&log).unwrap(), want);
        fs::remove_file(&log).unwrap();
        std::os::unix::fs::symlink(hacks.join("a/hack.json"), &log).unwrap();
        mark("9").unwrap_err();
    }

    #[test]
    fn offsets_are_those_of_date() {
        for (text, want) in [
            ("+0100", Some(3600)),
            ("-0530", Some(-19800)),
            ("+0000", Some(0)),
            ("", None),
            ("CET", None),
        ] {
            assert_eq!(read_offset(text), want, "{text}");
        }
    }
}
