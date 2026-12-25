//! Default.appc of each plugin: what Push's encoders do. Live reads it each time that the plugin
//! loads. One fixed path for each plugin: a file of the user there wins.

use super::sync::{At, Outcome};
use super::top::{Hash, MOST, There, Top, hash};
use crate::folders::go_text;
use crate::helpers::Param;
use crate::log;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write;

/// Where Live looks, in the User Library.
const ROOT: &str = "Defaults";
const ABOVE: &str = "Plug-In Configurations";
const FOLDER: &str = "Plug-In Configurations/VST3s";
/// What we wrote, in our own folder.
pub const STATE: &str = "configs.json";
/// Encoders in a row.
const ROW: usize = 4;

pub struct Want {
    /// None: its names cannot be folders.
    pub path: Option<String>,
    pub name: String,
    /// None: the plugin cannot be read now, what is there stays.
    pub text: Option<String>,
}

/// Live drops what kind of company it is.
pub fn live_vendor(vendor: &str) -> &str {
    let without = |end: &str| {
        let rest = vendor.strip_suffix(end)?;
        let name = rest.trim_end_matches(' ');
        (name.len() < rest.len()).then(|| name.strip_suffix(',').unwrap_or(name))
    };
    let ends = ["GmbH", "Ltd.", "Inc.", "Inc", "LLC"];
    ends.into_iter().find_map(without).unwrap_or(vendor)
}

pub fn path(vendor: &str, name: &str) -> Option<String> {
    let vendor = live_vendor(vendor);
    let bad = |name: &str| name.trim_matches('.').is_empty() || name.contains(['/', '\\', '\0']);
    (!bad(vendor) && !bad(name)).then(|| format!("{FOLDER}/{vendor}/{name}/Default.appc"))
}

/// The same bytes as Go.
pub fn render(uid: &str, effect: bool, name: &str, knobs: &[&Param]) -> Result<String, String> {
    if uid.len() != 32 || !uid.is_ascii() {
        return Err(format!("bad plugin id {uid:?}"));
    }
    let u = uid.to_ascii_lowercase();
    let kind = if effect { "audiofx" } else { "instr" };
    let device = format!(
        "device:vst3:{kind}:{}-{}-{}-{}-{}?n={}",
        &u[..8],
        &u[8..12],
        &u[12..16],
        &u[16..20],
        &u[20..],
        escaped(name)
    );
    let knobs = knobs
        .iter()
        .enumerate()
        .map(|(n, p)| json!({ "name": p.title, "id": p.id, "x-slot": n / ROW, "y-slot": n % ROW }));
    let all = json!({
        "id": "application/vnd.ableton.plugin-configuration",
        "version": "1.0",
        "device-id": device,
        "mpe-enabled": false,
        "mpe-settings": { "zone-type": 0, "first-note-channel": 1, "last-note-channel": 15 },
        "groups": [{ "name": "Default", "parameters": knobs.collect::<Vec<_>>() }],
    });
    Ok(go_text(&all, 4))
}

/// Go's url.PathEscape.
fn escaped(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        match b {
            b if b.is_ascii_alphanumeric() || b"-_.~$&+=:@".contains(&b) => out.push(b.into()),
            b => _ = write!(out, "%{b:02X}"),
        }
    }
    out
}

/// What is ours: the hash of our bytes says if the user put another file there.
#[derive(Clone, Default, PartialEq)]
struct State {
    files: BTreeMap<String, String>,
    /// Hash of a file that is about to be replaced: a cut can come before or after it. Older
    /// releases do not know them.
    next: BTreeMap<String, String>,
    folders: BTreeSet<String>,
}

fn hex(hash: &Hash) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn inside(path: &str) -> bool {
    path.strip_prefix(FOLDER)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| rest.split('/').all(|n| !matches!(n, "" | "." | "..")))
}

impl State {
    fn is_ours(&self, path: &str, hash: &String) -> bool {
        [&self.files, &self.next]
            .iter()
            .any(|all| all.get(path) == Some(hash))
    }

    fn set(&mut self, path: String, hash: String) {
        self.next.remove(&path);
        self.files.insert(path, hash);
    }

    fn forget(&mut self, path: &str) {
        self.next.remove(path);
        self.files.remove(path);
    }

    fn read(text: &[u8]) -> Option<State> {
        let all: Value = serde_json::from_slice(text).ok()?;
        all.as_object()?;
        let entries = |key: &str| match &all[key] {
            Value::Null => Some(Map::new()),
            all => all.as_object().cloned(),
        };
        let mut state = State::default();
        for (key, to) in [("files", &mut state.files), ("next", &mut state.next)] {
            for (path, hash) in entries(key)? {
                let hash = hash.as_str()?.to_string();
                if inside(&path) {
                    to.insert(path, hash);
                }
            }
        }
        for (path, _) in entries("dirs")? {
            if inside(&path) || path == FOLDER || path == ABOVE {
                state.folders.insert(path);
            }
        }
        Some(state)
    }

    fn text(&self) -> String {
        let hashes = |all: &BTreeMap<_, _>| {
            let all = all
                .iter()
                .map(|(f, h): (&String, &String)| (f.clone(), json!(h)));
            Value::Object(all.collect())
        };
        let folders: Map<_, _> = self
            .folders
            .iter()
            .map(|f| (f.clone(), json!(true)))
            .collect();
        let mut all = json!({ "files": hashes(&self.files), "dirs": folders });
        if !self.next.is_empty() {
            all["next"] = hashes(&self.next);
        }
        go_text(&all, 2)
    }

    /// Not again if the disk has it already.
    fn save(&self, at: &At, on_disk: &mut Option<Vec<u8>>, out: &mut Outcome) -> bool {
        let done = if self.files.is_empty() && self.folders.is_empty() {
            match on_disk.take() {
                Some(_) => at.ours.remove_ours(STATE),
                None => Ok(()),
            }
        } else {
            let text = self.text().into_bytes();
            if on_disk.as_ref() == Some(&text) {
                return true;
            }
            let done = at.ours.put(STATE, &text);
            *on_disk = done.is_ok().then_some(text);
            done
        };
        done.map_err(|e| out.fail(format!("{STATE}: {e}"))).is_ok()
    }
}

/// `clear`: all of ours go.
pub fn sync(at: &At, wants: Vec<Want>, clear: bool, out: &mut Outcome) {
    let mut on_disk = match at.ours.read(STATE, 16 * MOST) {
        Ok(There::Nothing) => None,
        Ok(There::File(text)) => Some(text),
        Ok(There::Else) => return out.fail(format!("{STATE}: this is not a plain file")),
        Err(e) => return out.fail(format!("{STATE}: {e}")),
    };
    let state = on_disk.as_ref().map(|text| State::read(text));
    let mut state = match state {
        Some(None) if clear => {
            return out.fail(format!(
                "{STATE} cannot be read, so all parameter files stay"
            ));
        }
        Some(None) => {
            // a file with our bytes is ours again below
            log::line(&format!("racks: {STATE} cannot be read, it is made again"));
            State::default()
        }
        state => state.flatten().unwrap_or_default(),
    };
    let make = wants.iter().any(|w| w.text.is_some());
    match at.library.below(ROOT, make) {
        Ok(Some(top)) => files(at, &top, &mut state, &mut on_disk, wants, out),
        Ok(None) => state = State::default(),
        Err(e) => return out.fail(format!("{ROOT}: {e}")),
    }
    state.save(at, &mut on_disk, out);
}

fn files(
    at: &At,
    top: &Top,
    state: &mut State,
    on_disk: &mut Option<Vec<u8>>,
    wants: Vec<Want>,
    out: &mut Outcome,
) {
    let mut keep = HashSet::new();
    let mut new = Vec::new();
    // with the new ones: a cut must not leave a file of ours that we do not know
    let mut before = state.clone();
    for want in wants {
        let Some(path) = want.path else { continue };
        if !keep.insert(path.clone()) {
            continue;
        }
        let Some(text) = want.text else { continue };
        let ours = hex(&hash(text.as_bytes()));
        let old = match top.read(&path, MOST) {
            Ok(There::Nothing) => false,
            Ok(There::Else) => continue, // the user's
            Ok(There::File(now)) => {
                let now = hex(&hash(&now));
                if now == ours {
                    state.set(path, now);
                    continue;
                }
                if !state.is_ours(&path, &now) {
                    state.forget(&path); // the user's
                    continue;
                }
                true
            }
            Err(e) => {
                out.fail(format!("{}: {e}", want.name));
                continue;
            }
        };
        match top.hide(&path, text.as_bytes()) {
            Ok(file) => {
                let hashes = if old {
                    &mut before.next
                } else {
                    &mut before.files
                };
                hashes.insert(path.clone(), ours.clone());
                before.folders.extend(top.missing(&path));
                new.push((file, ours));
            }
            Err(e) => out.fail(format!("{}: {e}", want.name)),
        }
    }
    let settled = top.settle(new.iter().map(|(file, _)| file));
    if let Err(e) = settled {
        out.fail(format!("{ROOT}: {e}"));
        new.clear();
    }
    if !new.is_empty() {
        if !before.save(at, on_disk, out) {
            new.clear();
        }
        state.folders.append(&mut before.folders);
    }
    for (file, ours) in new {
        let path = file.path.clone();
        match file.place(|now: &[u8], _| state.is_ours(&path, &hex(&hash(now)))) {
            Ok(()) => {
                state.set(path, ours);
                out.written += 1;
            }
            Err(e) => out.fail(format!("{path}: {e}")),
        }
    }
    let gone: Vec<_> = state
        .files
        .keys()
        .filter(|f| !keep.contains(*f))
        .cloned()
        .collect();
    for path in gone {
        match top.remove(&path, |now: &[u8], _| {
            state.is_ours(&path, &hex(&hash(now)))
        }) {
            Ok(removed) => {
                out.removed += usize::from(removed);
                state.forget(&path);
            }
            Err(e) => out.fail(format!("{path}: {e}")), // stays ours, again later
        }
    }
    top.prune(&mut state.folders, |e| out.fail(e));
}

/// Reads the state and writes it.
#[cfg(test)]
pub fn again(text: &[u8]) -> Option<String> {
    State::read(text).map(|state| state.text())
}
