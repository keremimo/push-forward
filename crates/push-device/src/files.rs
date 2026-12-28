//! What Live reads: the plugin with our name, the list of our devices, and the racks in Push's browser.

use crate::class::{Class, Kind, Range};
use push_rack::{Knob, pack, rack, safe};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The plugin that Live loads, one program for all add-ons. Built by `plugin/build.sh`.
const PLUGIN: &[u8] = include_bytes!("../plugin/livedevice.so");
/// Lists the racks that we wrote into a folder. Push Catalog removes these with the add-on, and no others: Push saves
/// racks of the user beside the one they came from.
const OURS: &str = ".livedevice-presets";
/// Live's rack has at most so many parameters.
const MAPPED: usize = 128;

/// The plugin of an add-on. `name`: of its file.
pub(crate) struct Plugin<'a> {
    pub folder: &'a Path,
    pub name: &'a str,
    pub vendor: &'a str,
    pub socket: &'a Path,
    /// Presets of the User Library.
    pub racks: &'a Path,
}

fn no(text: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text)
}

/// Whole after a power cut, and a Live that has the old one open keeps it. false: it was the same.
fn write(path: &Path, data: &[u8], mode: u32) -> io::Result<bool> {
    if fs::read(path).is_ok_and(|old| old == data) {
        return Ok(false);
    }
    fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    let mut new = path.as_os_str().to_owned();
    new.push(".tmp");
    let new = PathBuf::from(new);
    let _ = fs::remove_file(&new);
    let mut f = File::create_new(&new)?;
    f.set_permissions(Permissions::from_mode(mode))?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(new, path)?;
    Ok(true)
}

impl Plugin<'_> {
    pub fn check(&self) -> io::Result<()> {
        let good = |c: char| c.is_ascii_alphanumeric() || " ._-".contains(c);
        let first = self.name.starts_with(|c: char| c.is_ascii_alphanumeric());
        if !first || !self.name.chars().all(good) {
            return Err(no(format!("bad name of a plugin: {:?}", self.name)));
        }
        if safe(self.vendor) == "_" {
            return Err(no("no vendor".into()));
        }
        Ok(())
    }

    fn contents(&self) -> PathBuf {
        self.folder.join(format!("{}.vst3/Contents", self.name))
    }

    /// All of it. The list of devices is in the plugin's folder, so Live finds them also while the add-on does not run.
    /// Without its plugin, Live 13.0b25 crashed when it recovered a Set with our devices. Only Push Catalog removes it,
    /// when the user removes the add-on.
    pub fn install(&self, classes: &[Class]) -> io::Result<()> {
        let program = self
            .contents()
            .join(format!("x86_64-linux/{}.so", self.name));
        let resources = self.contents().join("Resources");
        if self.is_theirs()? {
            return Err(no(format!(
                "{}.vst3 is there and is not ours: our devices are not in Live",
                self.name
            )));
        }
        let list = resources.join("classes.json");
        // First: it says that the plugin is ours, also after a power cut
        self.settings(&resources, &list, classes)?;
        write(&program, PLUGIN, 0o755)?;
        // Made when a plugin is built. Live would believe it, and it would name no devices
        let _ = fs::remove_file(resources.join("moduleinfo.json"));
        let all: Vec<_> = classes.iter().map(Class::json).collect();
        if write(
            &list,
            json!({"version": 1, "classes": all}).to_string().as_bytes(),
            0o644,
        )? {
            // Live looks into a plugin again only if its program is newer
            File::options()
                .write(true)
                .open(&program)?
                .set_modified(SystemTime::now())?;
        }
        self.racks(classes)
    }

    /// A plugin of the user with our name.
    fn is_theirs(&self) -> io::Result<bool> {
        let contents = self.contents();
        if contents.join("Resources/livedevice.json").exists() {
            return Ok(false);
        }
        let bundle = contents.parent().unwrap_or(&contents);
        // a power cut can leave this much of ours, and no more
        for (folder, ours) in [(bundle, "Contents"), (&contents, "Resources")] {
            match fs::read_dir(folder) {
                Ok(mut all) => {
                    if all.any(|f| f.is_ok_and(|f| f.file_name() != ours)) {
                        return Ok(true);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    fn settings(&self, resources: &Path, list: &Path, classes: &[Class]) -> io::Result<()> {
        let path = resources.join("livedevice.json");
        let folders: BTreeSet<_> = classes.iter().filter_map(|c| self.folder_of(c)).collect();
        let old = fs::read(&path)
            .ok()
            .and_then(|t| serde_json::from_slice::<Value>(&t).ok());
        let old = old.as_ref().and_then(|v| v["presets"].as_array());
        for gone in old
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(Path::new)
        {
            if !folders.contains(gone) {
                clear(gone, &BTreeSet::new())?;
                let _ = fs::remove_file(gone.join(OURS));
                let _ = fs::remove_dir(gone); // if nothing else is in it
            }
        }
        let text = json!({
            "vendor": self.vendor, "socket": self.socket, "classes": list, "presets": folders,
        });
        write(&path, text.to_string().as_bytes(), 0o644)?;
        Ok(())
    }

    fn folder_of(&self, c: &Class) -> Option<PathBuf> {
        let top = match c.kind {
            Kind::Instrument | Kind::Midi => "Instruments",
            Kind::Effect => "Audio Effects",
            Kind::MidiEffect => return None, // Live has no place for one
        };
        let folder = if c.folder.is_empty() {
            self.vendor
        } else {
            &c.folder
        };
        Some(self.racks.join(top).join(safe(folder)))
    }

    /// One rack for each device: Push's browser does not list plugins.
    fn racks(&self, classes: &[Class]) -> io::Result<()> {
        // we are root, and Live is not
        let owner = fs::metadata(self.racks).map(|m| (m.uid(), m.gid())).ok();
        let own = |path: &Path| {
            if let Some((user, group)) = owner {
                let _ = chown(path, Some(user), Some(group));
            }
        };
        let mut want: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
        for c in classes {
            let Some(folder) = self.folder_of(c) else {
                continue;
            };
            let file = safe(&c.name) + ".adg";
            let path = folder.join(&file);
            let files = want.entry(folder.clone()).or_default();
            let xml = xml(c).map_err(no)?;
            if !is_ours(&path) {
                continue;
            }
            files.insert(file);
            // by what is in it: another version packs in another way
            if unpack(&path).is_some_and(|old| old == xml) {
                continue;
            }
            write(&path, &pack(&xml)?, 0o644)?;
            own(&path);
            own(&folder);
        }
        for (folder, files) in want {
            clear(&folder, &files)?;
            let list = folder.join(OURS);
            if write(&list, json!(files).to_string().as_bytes(), 0o644)? {
                own(&list);
            }
        }
        Ok(())
    }
}

/// Removes our racks from `folder` but for `keep`.
fn clear(folder: &Path, keep: &BTreeSet<String>) -> io::Result<()> {
    let list = fs::read(folder.join(OURS)).unwrap_or_default();
    let list: Value = serde_json::from_slice(&list).unwrap_or_default();
    let files = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    for file in
        files.filter(|f| f.ends_with(".adg") && !f.contains(['/', '\\']) && !keep.contains(*f))
    {
        let path = folder.join(file);
        if !is_ours(&path) {
            continue;
        }
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn xml(c: &Class) -> Result<String, String> {
    let knobs = c.banks.iter().flatten().take(MAPPED).map(|&i| Knob {
        id: i as u32,
        list: matches!(c.params[i].range, Range::List(_)),
    });
    let knobs: Vec<_> = knobs.collect();
    rack(&c.uid, &c.name, c.kind == Kind::Effect, &knobs)
}

/// Nothing there, an empty file, or a rack with a plugin that has no state. A rack that Live saved has the state of its
/// plugin, or no plugin at all: the user's, and we cannot make it again. What we cannot read is the user's too.
fn is_ours(path: &Path) -> bool {
    match fs::metadata(path) {
        Err(e) => return e.kind() == io::ErrorKind::NotFound,
        Ok(m) if m.len() == 0 => return true,
        Ok(_) => {}
    }
    unpack(path)
        .is_some_and(|x| x.contains("<ProcessorState />") && !x.contains("<ProcessorState>"))
}

fn unpack(path: &Path) -> Option<String> {
    let mut xml = String::new();
    let data = fs::read(path).ok()?;
    push_rack::unpack(&data)
        .take(16 << 20)
        .read_to_string(&mut xml)
        .ok()?;
    Some(xml)
}
