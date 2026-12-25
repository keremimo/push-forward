//! What a Windows plugin stores in the registry while its window is open: serial numbers and settings.
//! The window has copies of Live's registry, see wine.rs. What the plugin has changed there goes into
//! windows-plugins/settings.json, a file of root. The next window gets it at once, Live's own registry at
//! the next restart: while Live is stopped, `wine reg import` puts it in. Only then the file goes.
//!
//! Only additions and new values, only below Software\, and not what belongs to Windows or Wine: that
//! they change themselves at each start.
//!
//! User ableton can write the window's registry. So nothing in it is believed: it is text with a limit,
//! and only that user's own Wine reads it again.

use super::super::disk::{self, Fault, enter, top};
use super::super::store::Store;
use super::{home, wine};
use crate::log;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Wine's files, and the names of these parts for `reg`.
pub const FILES: [(&str, &str); 2] = [
    ("user.reg", "HKEY_CURRENT_USER"),
    ("system.reg", "HKEY_LOCAL_MACHINE"),
];
const WAITING: &str = "settings.json";
/// Bytes of a registry that we read, and of changes that we keep.
const LARGEST: u64 = 64 << 20;
const MOST: usize = 1 << 20;
/// For `reg import`. And with less time than this it does not begin.
const IMPORT: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_secs(5);
/// For the user. Why comes after it.
pub const NOT_GIVEN: &str = "What a Windows plugin stored in its window did not reach Live, the next restart tries it again";
/// Below Software\: not of plugins.
const NOT_THEIRS: [&str; 4] = ["classes", "microsoft", "policies", "wine"];

/// One writes at a time: a window that ends, and a restart.
static WRITES: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, PartialEq)]
struct Key {
    /// As Wine writes it.
    name: String,
    /// Whole lines, by the name of the value in small letters.
    values: BTreeMap<String, String>,
}

/// Keys of plugins, by their names in small letters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys(BTreeMap<String, Key>);

/// Both files.
pub type Both = [Keys; 2];

fn is_theirs(key: &str) -> bool {
    let mut parts = key.split("\\\\");
    if parts.next() != Some("software") {
        return false;
    }
    let maker = match parts.next() {
        Some("wow6432node") => parts.next(),
        maker => maker,
    };
    maker.is_some_and(|maker| !maker.is_empty() && !NOT_THEIRS.contains(&maker))
}

/// Where the name ends that begins `text`, after its closing `end`.
fn name_end(text: &str, end: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == end => return Some(at + 1),
            _ => {}
        }
    }
    None
}

impl Keys {
    /// Wine's own format. The last of two values with one name counts, as for Wine.
    pub fn read(text: &[u8]) -> Keys {
        let mut all = Keys::default();
        let mut now = None;
        let text = String::from_utf8_lossy(text);
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            if line.starts_with('[') {
                let name = name_end(line, ']').map(|end| &line[1..end - 1]);
                let name = name.filter(|name| name.is_ascii());
                now = name.map(str::to_ascii_lowercase).filter(|k| is_theirs(k));
                if let (Some(small), Some(name)) = (&now, name) {
                    let key = all.0.entry(small.clone()).or_default();
                    key.name = name.into();
                }
                continue;
            }
            let mut line = line.to_owned();
            while line.ends_with('\\') {
                line.pop();
                let Some(more) = lines.next() else { break };
                line.push_str(more.trim_start());
            }
            let end = match line.as_bytes().first() {
                Some(b'"') => name_end(&line, '"'),
                Some(b'@') => Some(1),
                _ => None,
            };
            let key = now.as_ref().and_then(|now| all.0.get_mut(now));
            if let (Some(key), Some(end)) = (key, end)
                && line.is_ascii()
                && line[end..].starts_with('=')
            {
                let name = line[..end].to_ascii_lowercase();
                key.values.insert(name, line);
            }
        }
        all
    }

    /// What is new or different since `before`. What is gone does not count.
    pub fn since(&self, before: &Keys) -> Keys {
        let mut all = Keys::default();
        for (small, key) in &self.0 {
            let old = before.0.get(small);
            let mut key = key.clone();
            key.values
                .retain(|name, line| old.and_then(|old| old.values.get(name)) != Some(line));
            if old.is_none() || !key.values.is_empty() {
                all.0.insert(small.clone(), key);
            }
        }
        all
    }

    fn add(&mut self, new: Keys) {
        for (small, key) in new.0 {
            let ours = self.0.entry(small).or_default();
            ours.name = key.name;
            ours.values.extend(key.values);
        }
    }

    /// Wine reads this at the end of its file.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for key in self.0.values() {
            let _ = write!(text, "\n[{}] 1\n", key.name);
            key.values.values().for_each(|line| {
                text.push_str(line);
                text.push('\n');
            });
        }
        text
    }
}

/// Wine's text between quotes, or a name of a key.
fn plain(text: &str) -> Option<Vec<u16>> {
    let mut all = Vec::new();
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        if c != '\\' {
            all.push(u16::try_from(u32::from(c)).ok()?);
            continue;
        }
        let c = rest.next()?;
        let mut digits = |base: u32, first: u32, most: usize| {
            let mut n = first;
            for _ in 0..most {
                let Some(d) = rest.peek().and_then(|c| c.to_digit(base)) else {
                    break;
                };
                n = n * base + d;
                rest.next();
            }
            n as u16
        };
        all.push(match c {
            'a' => 7,
            'b' => 8,
            'e' => 27,
            'f' => 12,
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            'x' => digits(16, 0, 4),
            '0'..='7' => digits(8, c as u32 - '0' as u32, 2),
            c => c as u16,
        });
    }
    Some(all)
}

/// The value of a line, for `reg`. Texts as numbers: nothing in them can then be read as something else.
fn for_reg(value: &str) -> Option<String> {
    let text = |kind: &str, quoted: &str| {
        let inside = quoted.strip_prefix('"')?.strip_suffix('"')?;
        let mut all = plain(inside)?;
        all.push(0);
        let bytes: Vec<_> = all
            .iter()
            .flat_map(|c| c.to_le_bytes())
            .map(|b| format!("{b:02x}"))
            .collect();
        Some(format!("hex({kind}):{}", bytes.join(",")))
    };
    let is_hex = |text: &str| text.bytes().all(|b| b.is_ascii_hexdigit() || b == b',');
    if value.starts_with('"') {
        return text("1", value);
    }
    let (kind, data) = value.split_once(':')?;
    if let Some(number) = kind.strip_prefix("str(") {
        let number = number.strip_suffix(')').filter(|n| is_hex(n))?;
        return text(number, data);
    }
    let known = match kind.strip_prefix("hex") {
        Some("") => true,
        Some(number) => number
            .strip_prefix('(')
            .and_then(|n| n.strip_suffix(')'))
            .is_some_and(is_hex),
        None => kind == "dword",
    };
    (known && is_hex(data)).then(|| value.into())
}

/// A name in the file for `reg`. One with a line in it cannot be there.
fn named(name: &str) -> Option<Vec<u16>> {
    plain(name).filter(|name| name.iter().all(|c| *c >= 32))
}

/// A file for `wine reg import`, in UTF-16.
fn reg_file(all: &Both) -> Vec<u8> {
    let mut out = vec![0xfeff];
    let put = |out: &mut Vec<u16>, text: &str| out.extend(text.encode_utf16());
    put(&mut out, "Windows Registry Editor Version 5.00\r\n");
    for (keys, (_, top)) in all.iter().zip(FILES) {
        for key in keys.0.values() {
            let Some(name) = named(&key.name) else {
                continue;
            };
            put(&mut out, &format!("\r\n[{top}\\"));
            out.extend(name);
            put(&mut out, "]\r\n");
            for (small, line) in &key.values {
                let (name, value) = line.split_at(small.len());
                let Some(value) = value.strip_prefix('=').and_then(for_reg) else {
                    continue;
                };
                if name == "@" {
                    put(&mut out, "@");
                } else {
                    let Some(name) = named(&name[1..name.len() - 1]) else {
                        continue;
                    };
                    put(&mut out, "\"");
                    for c in name {
                        if [b'"', b'\\'].map(u16::from).contains(&c) {
                            put(&mut out, "\\");
                        }
                        out.push(c);
                    }
                    put(&mut out, "\"");
                }
                put(&mut out, &format!("={value}\r\n"));
            }
        }
    }
    out.iter().flat_map(|c| c.to_le_bytes()).collect()
}

/// What waits for a restart. `dir`: windows-plugins/.
pub fn waiting(dir: &Path) -> Both {
    let data = top(dir).and_then(|dir| disk::read(&dir, WAITING.as_ref()));
    let data = match data {
        Ok(data) => data,
        Err(Fault::Gone(_)) => return Both::default(),
        Err(e) => {
            log::line(&format!("window: {WAITING}: {}", String::from(e)));
            return Both::default();
        }
    };
    let data: Value = serde_json::from_slice(&data).unwrap_or_default();
    FILES.map(|(file, _)| Keys::read(data[file].as_str().unwrap_or_default().as_bytes()))
}

/// The registry of the window, from its folder. No link on the way.
fn after(run: &Path) -> Result<Both, Fault> {
    let prefix = enter(&enter(&top(run)?, "wine")?, "prefix")?;
    let mut both = Both::default();
    for (keys, (file, _)) in both.iter_mut().zip(FILES) {
        let mut data = Vec::new();
        let read = disk::plain(&prefix, file.as_ref())?;
        let read = read.take(LARGEST).read_to_end(&mut data);
        read.map_err(|e| Fault::Failed(format!("{file}: {e}")))?;
        *keys = Keys::read(&data);
    }
    Ok(both)
}

impl Store {
    fn settings_dir(&self) -> std::path::PathBuf {
        wine::Wine::beside(&home(&self.paths)).dir
    }

    /// A restart would bring settings of a window to Live.
    pub fn settings_wait(&self) -> bool {
        self.windows_go() && self.settings_dir().join(WAITING).exists()
    }

    /// The window has ended, its server too. `before`: as it was at its start.
    pub(in crate::plugins) fn keep_settings(&self, before: &Both) -> Result<(), String> {
        let now = after(&home(&self.paths).join("run")).map_err(String::from)?;
        let new = [0, 1].map(|i| now[i].since(&before[i]));
        if new == Both::default() {
            return Ok(());
        }
        let dir = self.settings_dir();
        let _one = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = waiting(&dir);
        for (all, new) in all.iter_mut().zip(new) {
            all.add(new);
        }
        let texts = all.map(|keys| keys.text());
        if texts.iter().map(String::len).sum::<usize>() > MOST {
            return Err("the plugin has stored too much".into());
        }
        let data = json!({ FILES[0].0: texts[0], FILES[1].0: texts[1] }).to_string();
        let done = self
            .disk
            .write_as(&top(&dir)?, WAITING, data.as_bytes(), 0o600);
        done.map_err(String::from)
    }

    /// While Live is stopped, until this moment at most. After an error the next restart tries again.
    pub fn give_settings(&self, until: Instant) -> Result<(), String> {
        if !self.settings_wait() {
            return Ok(());
        }
        let Some(wine) = self.wine() else {
            return Ok(());
        };
        let failed =
            |why: String| format!("{NOT_GIVEN}: {}", why.trim_end_matches([':', ' ', '.']));
        let left = until.saturating_duration_since(Instant::now());
        if left < SHORT {
            return Err(failed("there was no time".into()));
        }
        let dir = self.settings_dir();
        let all = waiting(&dir);
        if all != Both::default() {
            wine.import(&reg_file(&all), left.min(IMPORT))
                .map_err(failed)?;
        }
        // a window can have ended since
        let _one = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting(&dir) == all {
            self.drop_settings().map_err(failed)?;
        }
        Ok(())
    }

    pub(super) fn drop_settings(&self) -> Result<(), String> {
        let dir = self.settings_dir();
        if !dir.join(WAITING).exists() {
            return Ok(());
        }
        let done = self.disk.remove(&top(&dir)?, WAITING.as_ref());
        done.map_err(String::from)
    }
}

#[cfg(test)]
mod tests;
