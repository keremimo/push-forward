//! The report that a user can save and send. Without names of Sets, files and networks, without serial
//! numbers and passwords: a line that could have one loses that part, or goes.

use super::place::{HACKS, Place, service_name};
use super::push::Push;
use super::{LOG, state};
use crate::brand;
use crate::safestart::Hook;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Of each log, from its end.
const LINES: usize = 80;
/// Folders of ours: their names say nothing about the user.
const FINE: [&str; 5] = ["hacks/", "logs/", "update/", "plugin-window/", "guard/"];

pub fn text(place: &Place, dir: &Path, push: &mut dyn Push) -> String {
    let mut all = vec![format!("{} {}", brand::NAME, brand::VERSION)];
    let mut say = |name: &str, value: String| all.push(format!("{name}: {value}"));
    say("AbletonOS", place.os().unwrap_or("not known".into()));
    let one = |path: &str| fs::read_to_string(place.0.join(path)).unwrap_or_default();
    say("kernel", one("proc/sys/kernel/osrelease").trim().into());
    say(
        "uptime",
        one("proc/uptime")
            .split('.')
            .next()
            .unwrap_or_default()
            .into(),
    );
    let memory = one("proc/meminfo");
    say(
        "memory",
        memory.lines().take(3).collect::<Vec<_>>().join(", "),
    );
    let free = push
        .free(&place.data())
        .map_or("not known".into(), |b| format!("{} MB", b >> 20));
    say("free space", free);
    let screen = match push.hook() {
        Hook::Yes => "runs",
        Hook::No => "is not in the Push app",
        Hook::Gone => "no Push app runs",
        Hook::Unknown => "not known",
    };
    say("screen", screen.into());
    for name in ["off", "last", "starts", "os", "allowed-os"] {
        say(
            &format!("start check, {name}"),
            place.word(name).unwrap_or("-".into()),
        );
    }
    let line = one("etc/init.d/push3").contains("# push-hack: push-display");
    say("line in push3", if line { "yes" } else { "no" }.into());
    for id in HACKS {
        let script = place.init(id).exists();
        let runs = push.is_alive(&service_name(id));
        say(id, format!("script {script}, runs {runs}"));
    }
    if let Some(work) = state(dir) {
        let word = |key: &str| work[key].as_str().and_then(clean).unwrap_or_default();
        let [verb, version, step, error] = ["verb", "version", "step", "error"].map(word);
        let ok = &work["ok"];
        say(
            "last work",
            format!("{verb} {version}, step {step}, ok {ok}. {error}"),
        );
    }
    let logs = place.base().join("logs");
    let names = [
        "push-manager.log",
        "push-catalog.log",
        "push-display.log",
        "update.log",
    ];
    let logs = names.map(|name| (name, logs.join(name)));
    for (name, path) in logs.into_iter().chain([(LOG, dir.join(LOG))]) {
        all.push(format!("\n== {name}"));
        let end = end_of(&path, 64 << 10);
        let lines: Vec<_> = end.lines().filter_map(clean).collect();
        all.extend_from_slice(&lines[lines.len().saturating_sub(LINES)..]);
    }
    all.join("\n") + "\n"
}

/// The last `most` bytes of a text file. "": cannot be read.
pub fn end_of(path: &Path, most: u64) -> String {
    let read = || {
        let mut file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(most)))?;
        let mut text = Vec::new();
        file.take(most).read_to_end(&mut text)?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&text).into_owned())
    };
    read().unwrap_or_default()
}

/// None: the whole line goes.
pub fn clean(line: &str) -> Option<String> {
    let small = line.to_lowercase();
    let secret = [
        "password",
        "passwd",
        "psk",
        "ssid",
        "serial",
        "token",
        "secret",
        "authorization",
        "pin ",
    ];
    if secret.iter().any(|word| small.contains(word)) {
        return None;
    }
    // A name can have spaces: all after such a path goes
    let mut end = line.len();
    for start in [
        "/data/",
        "/run/media",
        "/media/",
        "/home/",
        "/Users/",
        "file://",
    ] {
        for (at, _) in line.match_indices(start) {
            let rest = line[at..].strip_prefix("/data/push-hack/");
            if !rest.is_some_and(|rest| FINE.iter().any(|fine| rest.starts_with(fine))) {
                end = end.min(at);
            }
        }
    }
    let mut text = line[..end].to_owned();
    if end < line.len() {
        text += "<path>";
    }
    for ending in [
        ".als", ".alp", ".adg", ".adv", ".wav", ".aif", ".vst3", ".exe",
    ] {
        if text.to_lowercase().contains(ending) {
            return Some(text.chars().take(20).collect::<String>() + " <name of a file>");
        }
    }
    // What is in quotes can be the name of a Set. JSON's own words are fine
    let mut out = String::new();
    for (n, part) in text.split('"').enumerate() {
        match n % 2 {
            0 => out += part,
            _ if part
                .chars()
                .all(|c| c.is_ascii_lowercase() || "_-".contains(c)) =>
            {
                out += part
            }
            _ => out += "<text>",
        }
    }
    Some(out)
}
