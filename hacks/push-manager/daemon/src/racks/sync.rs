//! One run: racks and files as they should be.

use super::configs::{self, Want as Config};
use super::list::{self, List};
use super::params::Picker;
use super::render::{Knob, pack, rack};
use super::top::{Hash, MOST, May, There, Top, hash};
use crate::folders;
use crate::helpers::{self, Class, Info, Listed, RACK};
use crate::link::Paths;
use crate::log;
use crate::owner::Owner;
use crate::plugins::bundles::changed;
use crate::run::Run;
use flate2::read::MultiGzDecoder;
use serde_json::{Map, Value, json};
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// In the User Library.
const INSTRUMENTS: &str = "Presets/Instruments/Plugins";
const EFFECTS: &str = "Presets/Audio Effects/Plugins";
pub const ROOTS: [&str; 2] = [INSTRUMENTS, EFFECTS];
/// What the helper said, in our own folder. A synth has hundreds of parameters.
const CACHE: &str = "cache.json";
const CACHE_MOST: u64 = 64 << 20;
/// A bundle can lie in folders of /data/.vst3.
const DEEP: usize = 4;
/// An empty file that is younger can be one that somebody writes now.
const FRESH: Duration = Duration::from_secs(10);
const EMPTY: &str = "it is empty, maybe somebody saves it now";

/// Live's plugin list, and one bundle.
pub trait Look: Send + Sync {
    fn list(&self) -> Result<Vec<Listed>, String>;
    fn info(&self, bundle: &Path) -> Result<Info, String>;
}

pub struct Helpers {
    pub paths: Paths,
    pub run: Run,
}

impl Look for Helpers {
    fn list(&self) -> Result<Vec<Listed>, String> {
        helpers::listed(&self.paths.racks, &self.run, &self.paths.database)
    }

    fn info(&self, bundle: &Path) -> Result<Info, String> {
        helpers::info(&self.paths.racks, &self.run, bundle)
    }
}

/// The last run, for the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub written: usize,
    pub removed: usize,
    /// Plugins that cannot be loaded: a rack without encoders.
    pub failed: Vec<String>,
    /// Not empty: nothing was changed.
    pub error: String,
    /// One for each problem. The rest was done.
    pub errors: Vec<String>,
    /// Live's list could not be read, or somebody saves a rack just now.
    pub again: bool,
}

impl Outcome {
    pub fn nothing(why: impl Into<String>) -> Outcome {
        Outcome {
            error: why.into(),
            ..Outcome::default()
        }
    }

    pub fn fail(&mut self, text: String) {
        self.errors.push(ascii(&text));
    }

    pub fn json(&self) -> Value {
        // as Go: null for none
        let list = |all: &Vec<String>| (!all.is_empty()).then(|| all.clone());
        json!({
            "written": self.written,
            "removed": self.removed,
            "failed": list(&self.failed),
            "err": self.error,
            "errors": list(&self.errors),
        })
    }
}

/// Where a run works.
pub struct At<'a> {
    pub library: Top,
    /// settings.json, cache.json, configs.json
    pub ours: Top,
    owner: &'a Owner,
    may: &'a May,
}

impl At<'_> {
    pub fn new<'a>(owner: &'a Owner, may: &'a May) -> Result<At<'a>, String> {
        let library = &owner.paths.library;
        let top = Top::at(&owner.app, may, library, None);
        Ok(At {
            library: top.map_err(|e| format!("{}: {e}", library.display()))?,
            ours: Top::ours(&owner.app, may, &owner.paths.racks)?,
            owner,
            may,
        })
    }
}

/// The font of the panel has only ASCII.
pub fn ascii(text: &str) -> String {
    text.replace(|c| !matches!(c, ' '..='~'), "_")
}

/// Name of a file or folder, by the same rule as in core/livedevice.
pub fn safe(name: &str) -> String {
    let good = |c: char| c.is_ascii_alphanumeric() || "_ .()-".contains(c);
    let name = name.replace(|c| !good(c), "_");
    match name.trim() {
        name if name.trim_matches('.').is_empty() => "_".into(),
        name => name.into(),
    }
}

/// The folder .vst3 that a path of Live's list is in, else the path itself.
fn bundle(path: &str) -> PathBuf {
    let path = Path::new(path);
    let found = path.ancestors().find(|p| is_bundle(p));
    found.unwrap_or(path).into()
}

fn is_bundle(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.to_lowercase().ends_with(".vst3")
}

/// A hack's own device, no plugin of the user.
fn of_a_hack(bundle: &Path) -> bool {
    ["", "Resources", "Contents/Resources"]
        .iter()
        .any(|folder| fs::metadata(bundle.join(folder).join("livedevice.json")).is_ok())
}

/// Any plugin that is not of a hack.
fn has_plugin(folder: &Path, levels: usize) -> bool {
    let all = fs::read_dir(folder).into_iter().flatten().flatten();
    all.map(|entry| entry.path())
        .any(|path| match is_bundle(&path) {
            true => !of_a_hack(&path),
            false => levels > 1 && path.is_dir() && has_plugin(&path, levels - 1),
        })
}

/// What the helper said about a bundle of this time.
#[derive(Clone, PartialEq)]
struct Known {
    time: i64,
    info: Info,
}

type Cache = BTreeMap<String, Known>;

fn read_cache(ours: &Top) -> Cache {
    match ours.read(CACHE, CACHE_MOST) {
        Ok(There::File(text)) => cache_from(&text),
        _ => Cache::new(),
    }
}

/// Broken: empty, all is asked again.
fn cache_from(text: &[u8]) -> Cache {
    let one = |(path, known): (String, Value)| {
        let time = known["mtime"].as_i64()?;
        let info = Info::read(&known["info"])?;
        Some((path, Known { time, info }))
    };
    let all: Option<Map<_, _>> = serde_json::from_slice(text).ok();
    let all = all.map(|all| all.into_iter().map(one).collect::<Option<_>>());
    all.flatten().unwrap_or_default()
}

fn cache_text(cache: &Cache) -> String {
    let class = |c: &Class| {
        let params = c.params.iter();
        let params = params
            .map(|p| json!({ "id": p.id, "title": p.title, "flags": p.flags, "list": p.list }));
        json!({ "uid": c.uid, "name": c.name, "kind": c.kind, "params": params.collect::<Vec<_>>() })
    };
    let one = |(path, known): (&String, &Known)| {
        let classes: Vec<_> = known.info.classes.iter().map(class).collect();
        let info = json!({ "vendor": known.info.vendor, "classes": classes });
        (path.clone(), json!({ "mtime": known.time, "info": info }))
    };
    Value::Object(cache.iter().map(one).collect()).to_string()
}

/// One rack to write.
struct Want {
    effect: bool,
    folder: String,
    file: String,
    uid: String,
    name: String,
    knobs: Vec<Knob>,
}

/// true: effect. Live's list first, then the plugin, then what it said before.
fn effect(listed: &Listed, class: Option<&Class>, before: Option<&Known>) -> Option<bool> {
    let by_name = |kind: &str| match kind {
        "instrument" | "instr" => Some(false),
        "effect" | "audiofx" => Some(true),
        _ => None,
    };
    let of = |class: &Class| by_name(&class.kind);
    let before = || {
        let mut all = before?.info.classes.iter();
        all.find_map(|c| of(c).filter(|_| c.uid == listed.uid))
    };
    by_name(&listed.kind)
        .or_else(|| class.and_then(of))
        .or_else(before)
}

fn folder(tree: &folders::Tree, plugin: &str, vendor: &str) -> String {
    let vendor = if vendor.is_empty() { "Other" } else { vendor };
    let path = tree.path_of(plugin).unwrap_or_else(|| vec![vendor]);
    path.into_iter().map(safe).collect::<Vec<_>>().join("/")
}

/// Racks and parameter files as Live's list and the folders say.
pub fn sync(at: &At, look: &dyn Look) -> Outcome {
    let listed = match look.list() {
        Ok(listed) => listed,
        Err(e) => {
            return Outcome {
                again: true,
                ..Outcome::nothing(e)
            };
        }
    };
    if listed.is_empty() && has_plugin(&at.owner.paths.vst3, DEEP) {
        // Live makes its database anew, or has never looked for plugins. No trouble: we run again when
        // the list changes
        log::line("racks: Live's list of plugins is empty, so nothing was changed.");
        return Outcome::default();
    }
    let tree = folders::File::at(at.owner, at.may).and_then(|file| file.load());
    let tree = match tree {
        Ok(tree) => tree,
        Err(e) => return Outcome::nothing(format!("plugin-folders.json: {e}")),
    };

    let mut out = Outcome::default();
    let picker = LazyCell::new(Picker::new);
    let before = read_cache(&at.ours);
    let mut cache = Cache::new();
    let mut loads = HashMap::new();
    let mut racks: [Vec<Want>; 2] = Default::default();
    let mut files = Vec::new();
    for p in &listed {
        if !(at.may)() {
            return Outcome::nothing("Push Manager is ending.");
        }
        let bundle = bundle(&p.path);
        if of_a_hack(&bundle) {
            continue;
        }
        let key = bundle.to_string_lossy().into_owned();
        // one look at each bundle
        let loads = *loads.entry(key.clone()).or_insert_with(|| {
            let time = changed(&bundle);
            let known = before.get(&key);
            let (known, loads) = match known.filter(|k| k.time == time && time != 0) {
                Some(known) => (Some(known.clone()), true),
                None => match look.info(&bundle) {
                    Ok(info) => (Some(Known { time, info }), true),
                    Err(_) => (known.cloned(), false), // kept, and asked again next time
                },
            };
            cache.extend(known.map(|known| (key.clone(), known)));
            loads
        });
        let info = cache.get(&key).filter(|_| loads).map(|known| &known.info);
        let class = info.and_then(|info| info.classes.iter().find(|c| c.uid == p.uid));
        let mut config = Config {
            path: configs::path(&p.vendor, &p.name),
            name: p.name.clone(),
            text: None,
        };
        if class.is_none() {
            out.failed.push(p.name.clone());
        }
        let Some(effect) = effect(p, class, before.get(&key)) else {
            out.fail(format!("{}: unknown kind, no rack", p.name));
            if class.is_none() {
                files.push(config);
            }
            continue;
        };
        let knobs = class.map_or(Vec::new(), |class| picker.encoders(class));
        let name = class.map_or(&p.name, |class| &class.name);
        racks[usize::from(effect)].push(Want {
            effect,
            folder: folder(&tree, &p.name, info.map_or("", |info| &info.vendor)),
            file: safe(name),
            uid: p.uid.clone(),
            name: ascii(name),
            knobs: knobs
                .iter()
                .map(|p| Knob {
                    id: p.id,
                    list: p.list,
                })
                .collect(),
        });
        if !knobs.is_empty() {
            match configs::render(&p.uid, effect, &p.name, &knobs) {
                Ok(text) => config.text = Some(text),
                Err(e) => out.fail(format!("{}: {e}", p.name)),
            }
            files.push(config);
        } else if class.is_none() {
            files.push(config);
        }
    }

    for (path, wants) in ROOTS.into_iter().zip(racks) {
        match at.library.below(path, !wants.is_empty()) {
            Ok(Some(top)) => sync_folder(path, &top, wants, &mut out),
            Ok(None) => {}
            Err(e) => out.fail(format!("{path}: {e}")),
        }
    }
    configs::sync(at, files, false, &mut out);
    if cache != before
        && let Err(e) = at.ours.put(CACHE, cache_text(&cache).as_bytes())
    {
        out.fail(format!("{CACHE}: {e}"));
    }
    out.failed.sort_unstable();
    out
}

/// A rack as we write it, with its XML's hash. None: the user's. One that Live saved has the
/// plugin's state in it, or at least another first line: it names the Live. Empty is ours: a power cut
/// leaves that. But not at once: some programs empty a file first and then write it.
fn ours(data: &[u8], age: Duration) -> Option<Hash> {
    if data.is_empty() {
        return (age > FRESH).then(|| hash(data));
    }
    let mut xml = Vec::new();
    let unpacked = MultiGzDecoder::new(data)
        .take(MOST + 1)
        .read_to_end(&mut xml);
    let has = |what: &[u8]| xml.windows(what.len()).any(|w| w == what);
    let same_live = first_line(&xml).is_none_or(|line| Some(line) == first_line(RACK.as_bytes()));
    let bare = unpacked.is_ok_and(|n| n as u64 <= MOST)
        && same_live
        && has(b"<ProcessorState />")
        && !has(b"<ProcessorState>");
    bare.then(|| hash(&xml))
}

/// What the first element says: format, and which Live wrote it.
fn first_line(xml: &[u8]) -> Option<&[u8]> {
    const BEGIN: &[u8] = b"<Ableton ";
    let from = xml.windows(BEGIN.len()).position(|w| w == BEGIN)?;
    let line = &xml[from..];
    Some(&line[..line.iter().position(|b| *b == b'>')?])
}

enum Rack {
    Nothing,
    Ours(Hash),
    Users,
}

/// Err: nobody knows whose it is.
fn look_at(top: &Top, file: &str) -> Result<Rack, String> {
    let (data, age) = match top.look(file, MOST)? {
        (There::Nothing, _) => return Ok(Rack::Nothing),
        (There::Else, _) => return Ok(Rack::Users),
        (There::File(data), age) => (data, age),
    };
    match ours(&data, age) {
        Some(hash) => Ok(Rack::Ours(hash)),
        None if data.is_empty() => Err(EMPTY.into()),
        None => Ok(Rack::Users),
    }
}

/// The list of a folder. None: it is broken.
fn read_list(top: &Top) -> Result<(Option<Vec<u8>>, Option<List>), String> {
    match top.read(list::NAME, MOST)? {
        There::Nothing => Ok((None, Some(List::default()))),
        There::File(text) => {
            let list = List::read(&text);
            Ok((Some(text), list))
        }
        There::Else => Err("this is not a plain file".into()),
    }
}

/// Not again if the disk has it already.
fn save_list(
    top: &Top,
    list: &List,
    on_disk: &mut Option<Vec<u8>>,
    out: &mut Outcome,
    path: &str,
) -> bool {
    let text = list.text().into_bytes();
    if on_disk.as_ref() == Some(&text) || (on_disk.is_none() && list.is_empty()) {
        return true;
    }
    let done = top.put(list::NAME, &text);
    *on_disk = done.is_ok().then_some(text);
    done.map_err(|e| out.fail(format!("{path}/{}: {e}", list::NAME)))
        .is_ok()
}

/// Looks at each rack on the list. Those that the user saved over leave it. Gives the hashes of ours,
/// and those that nobody knows: they stay, and listed.
fn look_at_all(
    top: &Top,
    list: &mut List,
    out: &mut Outcome,
) -> (HashMap<String, Hash>, HashSet<String>) {
    let (mut known, mut unread) = (HashMap::new(), HashSet::new());
    list.files.retain(|file| match look_at(top, file) {
        Ok(Rack::Nothing) => true,
        Ok(Rack::Users) => false,
        Ok(Rack::Ours(hash)) => {
            known.insert(file.clone(), hash);
            true
        }
        Err(e) => {
            out.again |= e == EMPTY;
            out.fail(format!("{file}: left as it is: {e}"));
            unread.insert(file.clone());
            true
        }
    });
    (known, unread)
}

/// Order: hidden files, a list with old and new names, renames, deletes, the last list. So after a
/// cut anywhere each rack of ours is on the list.
fn sync_folder(path: &str, top: &Top, mut wants: Vec<Want>, out: &mut Outcome) {
    let (mut on_disk, list) = match read_list(top) {
        Ok(read) => read,
        Err(e) => return out.fail(format!("{path}/{}: {e}", list::NAME)),
    };
    let lost = list.is_none();
    if lost {
        log::line(&format!(
            "racks: the list in {path} cannot be read, it is made again"
        ));
    }
    let mut list = list.unwrap_or_default();
    let (mut known, mut unread) = look_at_all(top, &mut list, out);
    wants.sort_by(|a, b| (&a.folder, &a.uid).cmp(&(&b.folder, &b.uid)));

    let mut taken = HashSet::new();
    let mut keep = BTreeSet::new();
    let mut new = Vec::new();
    for want in wants {
        let mut n = 0;
        let file = loop {
            n += 1;
            let file = match n {
                1 => format!("{}/{}.adg", want.folder, want.file),
                n => format!("{}/{} ({n}).adg", want.folder, want.file),
            };
            if taken.contains(&file.to_lowercase()) {
                continue;
            }
            if list.files.contains(&file) {
                break file;
            }
            if !lost {
                match top.is_there(&file) {
                    Ok(true) => continue, // the user's
                    _ => break file,      // an error: `place` says it
                }
            }
            match look_at(top, &file) {
                Ok(Rack::Nothing) => break file,
                Ok(Rack::Users) => {}
                Ok(Rack::Ours(hash)) => {
                    known.insert(file.clone(), hash);
                    list.files.insert(file.clone());
                    break file;
                }
                Err(e) => {
                    out.fail(format!("{file}: left as it is: {e}"));
                    unread.insert(file.clone());
                    list.files.insert(file.clone());
                    break file;
                }
            }
        };
        taken.insert(file.to_lowercase());
        if unread.contains(&file) {
            continue;
        }
        let made = rack(&want.uid, &want.name, want.effect, &want.knobs).and_then(|xml| {
            if known.get(&file) == Some(&hash(xml.as_bytes())) {
                return Ok(None);
            }
            let data = pack(&xml).map_err(|e| e.to_string())?;
            top.hide(&file, &data).map(Some)
        });
        match made {
            Ok(None) => _ = keep.insert(file),
            Ok(Some(file)) => new.push(file),
            Err(e) => {
                out.fail(format!("{file}: {e}"));
                // the old one is better than none
                if known.contains_key(&file) {
                    keep.insert(file);
                }
            }
        }
    }

    if let Err(e) = top.settle(new.iter()) {
        return out.fail(format!("{path}: {e}"));
    }
    if !new.is_empty() {
        let mut before = list.clone();
        for file in &new {
            before.files.insert(file.path.clone());
            before.folders.extend(top.missing(&file.path));
        }
        if !save_list(top, &before, &mut on_disk, out, path) {
            return;
        }
        list.folders = before.folders;
    }
    for file in new {
        let name = file.path.clone();
        match file.place(|now: &[u8], age| ours(now, age).is_some()) {
            Ok(()) => {
                out.written += 1;
                keep.insert(name);
            }
            Err(e) => {
                out.fail(format!("{name}: {e}"));
                if known.contains_key(&name) {
                    unread.insert(name); // the next run looks again
                }
            }
        }
    }
    remove(top, &mut list, &keep, &unread, out);
    list.files.extend(keep);
    save_list(top, &list, &mut on_disk, out, path);
}

/// Racks of ours that nobody wants, then empty folders. What cannot go stays listed.
fn remove(
    top: &Top,
    list: &mut List,
    keep: &BTreeSet<String>,
    unread: &HashSet<String>,
    out: &mut Outcome,
) {
    list.files.retain(|file| {
        if keep.contains(file) || unread.contains(file) {
            return true;
        }
        match top.remove(file, |now: &[u8], age| ours(now, age).is_some()) {
            Ok(removed) => {
                out.removed += usize::from(removed);
                false
            }
            Err(e) => {
                out.fail(format!("{file}: {e}"));
                true
            }
        }
    });
    top.prune(&mut list.folders, |e| out.fail(e));
}

/// Switched off: all of ours go.
pub fn clear(at: &At) -> Outcome {
    let mut out = Outcome::default();
    for path in ROOTS {
        match at.library.below(path, false) {
            Ok(Some(top)) => clear_folder(path, at, &top, &mut out),
            Ok(None) => {}
            Err(e) => out.fail(format!("{path}: {e}")),
        }
    }
    configs::sync(at, Vec::new(), true, &mut out);
    out
}

fn clear_folder(path: &str, at: &At, top: &Top, out: &mut Outcome) {
    let (mut on_disk, mut list) = match read_list(top) {
        Ok((on_disk, Some(list))) => (on_disk, list),
        Ok(_) => {
            return out.fail(format!(
                "{path}: the list of racks cannot be read, so all stay"
            ));
        }
        Err(e) => return out.fail(format!("{path}/{}: {e}", list::NAME)),
    };
    let (_, unread) = look_at_all(top, &mut list, out);
    remove(top, &mut list, &BTreeSet::new(), &unread, out);
    if !list.is_empty() {
        save_list(top, &list, &mut on_disk, out, path);
        return;
    }
    let gone = match on_disk {
        Some(_) => top.remove_ours(list::NAME),
        None => Ok(()),
    };
    if let Err(e) = gone.and_then(|()| at.library.remove_folder(path).map(drop)) {
        out.fail(format!("{path}: {e}"));
    }
}

/// How the panic reads in Go.
pub fn panicked(what: &(dyn std::any::Any + Send)) -> Outcome {
    let text = what.downcast_ref::<String>().map(String::as_str);
    let text = text.or(what.downcast_ref::<&str>().copied());
    Outcome::nothing(format!(
        "panic: {}",
        ascii(text.unwrap_or("a bug, see the log"))
    ))
}

/// Go's cache is read, and ours says the same.
#[cfg(test)]
pub fn cache_again(text: &str) -> bool {
    let cache = cache_from(text.as_bytes());
    let known = &cache["/v/B.vst3"];
    known.time == 1766530000123456789
        && known.info.classes[0].params[0].title == "Mix <&>"
        && cache.len() == 3
        && cache_from(cache_text(&cache).as_bytes()) == cache
}
