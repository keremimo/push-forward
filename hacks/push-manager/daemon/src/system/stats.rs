//! /api/stats: two looks at the processor time, 250 ms apart, and the rest with the second one.
//! Every file of /proc is read once for each look, into one buffer.

use super::{At, System, addresses, json_answer, look, names, text};
use crate::web::Refused;
use axum::response::Response;
use rustix::fs::{CWD, Mode, OFlags, RawDir, openat, statfs};
use rustix::io::retry_on_intr;
use rustix::process::getppid;
use serde_json::{Map, Value, json};
use std::ffi::OsString;
use std::fmt::Write;
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::time::sleep;

const BETWEEN: Duration = Duration::from_millis(250);
/// Live answers in its next tick. While it loads a Set, nobody waits longer for it.
const LIVE: Duration = Duration::from_millis(700);

/// The hotspot password is in the answer: never log it.
pub async fn answer(s: Arc<System>) -> Result<Response, Refused> {
    let battery = s.app.battery();
    let minutes = s.app.minutes_left.load(Ordering::Relaxed);
    let battery = battery.map(|(percent, status)| {
        let mut battery = json!({"percent": percent, "status": status});
        if minutes > 0 {
            battery["minutes_left"] = minutes.into();
        }
        battery
    });
    let first = {
        let s = s.clone();
        look(s.stats.clone(), move || {
            First::look(&s.at, &s.app.hello.files)
        })
        .await?
    };
    let asks = s.clone();
    let live = look(s.stats.clone(), move || {
        let live = asks.at.script.as_ref()?.usage(LIVE)?;
        Some(json!({"average": live.average, "peak": live.peak, "heaviest": live.heaviest}))
    });
    let (_, live) = tokio::join!(sleep(BETWEEN), live);
    let live = live?;
    let all = look(s.stats.clone(), move || all(&s, first, battery, live));
    Ok(json_answer(&all.await?))
}

/// In the order of Go's SystemStats. What is not known is left out.
fn all(s: &System, first: First, battery: Option<Value>, live: Option<Value>) -> Value {
    let mut out = Map::new();
    let hello = &s.app.hello;
    let mut read = Reader::new(&s.at.proc);
    let (percent, programs) = first.second(&mut read);
    out.insert("cpu_percent".into(), json!(percent));
    if let Some(live) = live {
        out.insert("live".into(), live);
    }
    if !programs.is_empty() {
        out.insert("top_procs".into(), Value::Array(programs));
    }
    if let Some(heat) = temperature(&s.at.sys) {
        out.insert("temperature".into(), json!(heat));
    }
    if let Some(memory) = memory(read.file("meminfo")) {
        out.insert("memory".into(), memory);
    }
    let root = hello.roots.first().map_or(Path::new("/"), PathBuf::as_path);
    if let Ok([total, free]) = (s.at.disk)(root) {
        let used = total.saturating_sub(free);
        out.insert(
            "disk".into(),
            json!({"total": total, "used": used, "free": free}),
        );
    }
    let ips = addresses::all().unwrap_or_default();
    let ips = if ips.is_empty() {
        Value::Null
    } else {
        json!(ips)
    };
    out.insert("ip_addresses".into(), ips);
    if let Some(password) = hotspot_password(&hello.files) {
        out.insert("hotspot_password".into(), json!(password));
    }
    if let Some(battery) = battery {
        out.insert("battery".into(), battery);
    }
    let uptime = read
        .file("uptime")
        .split(' ')
        .next()
        .and_then(|n| n.trim().parse().ok());
    out.insert("uptime_seconds".into(), json!(uptime.unwrap_or(0.0)));
    Value::Object(out)
}

/// Total, and free for all: what root alone may use is not free.
pub fn disk(path: &Path) -> io::Result<[u64; 2]> {
    let s = statfs(path)?;
    let size = s.f_bsize as u64;
    Ok([
        s.f_blocks.saturating_mul(size),
        s.f_bavail.saturating_mul(size),
    ])
}

/// Files of /proc, one after the other.
struct Reader {
    proc: Option<OwnedFd>,
    space: Vec<u8>,
}

impl Reader {
    fn new(proc: &Path) -> Reader {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        Reader {
            proc: openat(CWD, proc, flags, Mode::empty()).ok(),
            space: vec![0; 8 << 10],
        }
    }

    /// All of a file, or its first `most` bytes. None: not there, or its process has ended.
    fn bytes(&mut self, name: &str, most: usize) -> Option<&mut [u8]> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC;
        let proc = self.proc.as_ref()?;
        let file = retry_on_intr(|| openat(proc, name, flags, Mode::empty())).ok()?;
        let mut n = 0;
        while n < most {
            if n == self.space.len() {
                self.space.resize(2 * n, 0);
            }
            match retry_on_intr(|| rustix::io::read(&file, &mut self.space[n..])).ok()? {
                0 => break,
                more => n += more,
            }
        }
        Some(&mut self.space[..n])
    }

    /// "" if there is none.
    fn file(&mut self, name: &str) -> &str {
        self.bytes(name, usize::MAX)
            .map_or("", |b| str::from_utf8(b).unwrap_or(""))
    }

    /// Processor time since the start: all, and without work.
    fn processor(&mut self) -> Option<[i64; 2]> {
        let start = str::from_utf8(self.bytes("stat", 1)?).ok()?; // its first line comes whole
        let line = start.lines().find_map(|l| l.strip_prefix("cpu "))?;
        // user nice system idle iowait irq softirq
        let mut n = [0; 7];
        let mut fields = line.split_ascii_whitespace();
        for n in &mut n {
            *n = fields.next()?.parse().unwrap_or(0);
        }
        Some([n.iter().sum(), n[3] + n[4]])
    }

    /// Processor time of a process since its start.
    fn ticks(&mut self, pid: &str) -> Option<u64> {
        let all = self.bytes(&format!("{pid}/stat"), usize::MAX)?;
        // "pid (name) state ...": the name can have spaces and brackets
        let end = all.iter().rposition(|b| *b == b')')?;
        let rest = str::from_utf8(&all[end + 1..]).ok()?;
        let mut fields = rest.split_ascii_whitespace().skip(11);
        let mut next = || fields.next()?.parse::<u64>().ok();
        Some(next()? + next()?) // user, system
    }
}

/// A program to look for.
struct Program {
    label: String,
    binary: String,      // in the command line
    same: Option<usize>, // an earlier one has this label: that counts
    pid: Option<String>,
    ticks: Option<u64>,
}

struct First {
    programs: Vec<Program>,
    processor: Option<[i64; 2]>,
}

impl First {
    fn look(at: &At, files: &Path) -> First {
        let mut programs = programs(files);
        let mut read = Reader::new(&at.proc);
        find(&mut programs, &mut read);
        let processor = read.processor();
        for p in &mut programs {
            p.ticks = p.pid.as_ref().and_then(|pid| ticks(&mut read, pid));
        }
        First {
            programs,
            processor,
        }
    }

    /// Processor load, and that of each program that still runs.
    fn second(&self, read: &mut Reader) -> (f64, Vec<Value>) {
        let (Some(before), Some(now)) = (self.processor, read.processor()) else {
            return (0.0, Vec::new());
        };
        let (total, idle) = (now[0] - before[0], now[1] - before[1]);
        if total <= 0 {
            return (0.0, Vec::new());
        }
        let percent = |n: i64| ((n as f64 / total as f64 * 1000.0) + 0.5).trunc() / 10.0;
        let used: Vec<_> = self
            .programs
            .iter()
            .map(|p| ticks(read, p.pid.as_ref()?)?.checked_sub(p.ticks?))
            .collect();
        let used = |i: usize| used[self.programs[i].same.unwrap_or(i)];
        let programs = self.programs.iter().enumerate();
        let programs = programs
            .filter_map(|(i, p)| Some(json!({"name": p.label, "cpu": percent(used(i)? as i64)})));
        // time that waited for a disk can go back
        (percent((total - idle).clamp(0, total)), programs.collect())
    }
}

/// Ours counts for Push Manager: it is one program for the user.
fn ticks(read: &mut Reader, pid: &str) -> Option<u64> {
    let parent = getppid().is_some_and(|p| pid == p.as_raw_pid().to_string());
    let ours = parent.then(|| read.ticks(&std::process::id().to_string()));
    Some(read.ticks(pid)? + ours.flatten().unwrap_or(0))
}

/// Ableton's, and each installed hack with a program.
fn programs(files: &Path) -> Vec<Program> {
    let mut all: Vec<Program> = Vec::new();
    let mut add = |label: String, binary: String| {
        let same = all.iter().position(|p| p.label == label);
        all.push(Program {
            label,
            binary,
            same,
            pid: None,
            ticks: None,
        });
    };
    for (label, binary) in [
        ("Ableton Index", "Ableton Index"),
        ("Live", "/opt/push3/Live"),
        ("Push3", "/opt/push3/Push3"),
    ] {
        add(label.into(), binary.into());
    }
    let hacks = files.join("push-hack/hacks");
    for (id, _) in names(&hacks) {
        let Some([name, binary]) = strings(&hacks.join(id).join("hack.json"), ["name", "binary"])
        else {
            continue;
        };
        if !binary.is_empty() {
            let label = if name.is_empty() { &binary } else { &name };
            add(label.clone(), binary);
        }
    }
    all
}

/// The first process of each program. "First" by the text of its number: Go sorts so.
fn find(programs: &mut [Program], read: &mut Reader) {
    let Some(Ok(folder)) = read.proc.as_ref().map(|proc| proc.try_clone()) else {
        return;
    };
    let mut space = Vec::with_capacity(32 << 10);
    let mut entries = RawDir::new(folder, space.spare_capacity_mut());
    let mut file = String::new();
    while let Some(Ok(entry)) = entries.next() {
        let Ok(pid) = entry.file_name().to_str() else {
            continue;
        };
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        file.clear();
        let _ = write!(file, "{pid}/cmdline");
        let Some(command) = read.bytes(&file, usize::MAX) else {
            continue;
        };
        if command.is_empty() {
            continue; // of the kernel
        }
        for b in &mut *command {
            if *b == 0 {
                *b = b' ';
            }
        }
        for i in 0..programs.len() {
            let to = programs[i].same.unwrap_or(i);
            let earlier = programs[to].pid.as_deref().is_none_or(|p| pid < p);
            if earlier && holds(command, programs[i].binary.as_bytes()) {
                programs[to].pid = Some(pid.into());
            }
        }
    }
}

/// `what` is not empty.
fn holds(text: &[u8], what: &[u8]) -> bool {
    text.windows(what.len())
        .any(|w| w[0] == what[0] && w == what)
}

pub fn memory_free(proc: &Path) -> Option<u64> {
    memory(Reader::new(proc).file("meminfo"))?["free"].as_u64()
}

fn memory(meminfo: &str) -> Option<Value> {
    let bytes = |name: &str| {
        let line = meminfo
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'));
        let n = line?.split_ascii_whitespace().next()?.parse::<u64>().ok()?;
        Some(n * 1024)
    };
    let total = bytes("MemTotal").filter(|n| *n > 0)?;
    let free = bytes("MemAvailable").unwrap_or(0);
    Some(json!({"total": total, "used": total.saturating_sub(free), "free": free}))
}

/// Of the processor, in degrees Celsius: its hottest sensor. The chips have another number after each start.
pub fn temperature(sys: &Path) -> Option<i64> {
    let chips = sys.join("class/hwmon");
    let chip = |(name, _): (OsString, _)| {
        let chip = chips.join(name);
        let is = fs::read_to_string(chip.join("name")).ok()?;
        (is.trim() == "coretemp").then_some(chip)
    };
    let chip = names(&chips).into_iter().find_map(chip)?;
    let sensor = |(name, _): (OsString, _)| {
        if !name.as_bytes().ends_with(b"_input") {
            return None;
        }
        let heat = fs::read_to_string(chip.join(name)).ok()?;
        heat.trim().parse::<i64>().ok()
    };
    let hottest = names(&chip).into_iter().filter_map(sensor).max()?;
    Some((hottest + 500).div_euclid(1000))
}

/// Push's settings, one file for each version of Live. The first one that has a password.
fn hotspot_password(files: &Path) -> Option<String> {
    let folder = files.join(".config/Ableton");
    let versions = names(&folder).into_iter();
    versions
        .filter(|(name, _)| name.as_bytes().starts_with(b"Live "))
        .filter_map(|(name, _)| {
            strings(
                &folder.join(name).join("PushPreferences.json"),
                ["hotspot_password"],
            )
        })
        .map(|[password]| password)
        .find(|password| !password.is_empty())
}

/// These texts of a JSON file, "" for one that is not there. As Go reads it: keys in capitals count
/// too, and another type is an error.
fn strings<const N: usize>(path: &Path, keys: [&str; N]) -> Option<[String; N]> {
    let file = short_numbers(&text(&fs::read(path).ok()?));
    let mut out = [const { String::new() }; N];
    let all = match serde_json::from_str(&file).ok()? {
        Value::Object(all) => all,
        Value::Null => return Some(out),
        _ => return None,
    };
    for (key, value) in all {
        let Some(i) = keys.iter().position(|k| k.eq_ignore_ascii_case(&key)) else {
            continue;
        };
        match value {
            Value::String(text) => out[i] = text,
            Value::Null => {}
            _ => return None,
        }
    }
    Some(out)
}

/// Two digits of each number in a JSON text. No number counts here, and serde_json refuses the whole
/// file for one that is too big, like 1e999. Go does not.
fn short_numbers(json: &str) -> String {
    let (mut in_text, mut escaped, mut digits) = (false, false, 0);
    let mut out = json.to_string();
    out.retain(|c| {
        if in_text {
            in_text = escaped || c != '"';
            escaped = !escaped && c == '\\';
            return true;
        }
        in_text = c == '"';
        digits = if c.is_ascii_digit() { digits + 1 } else { 0 };
        digits <= 2
    });
    out
}
