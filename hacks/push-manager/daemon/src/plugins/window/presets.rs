//! Presets of the User Library for the window: all .vstpreset files of its plugin, also of one whose own
//! browser cannot see them. The page gets names and numbers, never a path to send back.

use crate::files::place::{Folder, Kind};
use crate::plugins::disk::{Done, Fault, enter, plain, top};
use crate::plugins::packs::ROOT;
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;

/// Of the list, and of all names that we look at.
const MOST: usize = 10_000;
const NAMES: usize = 300_000;
const DEEP: usize = 12;
/// Of one file.
const SIZE: u64 = 64 << 20;
/// "VST3", version, class, place of the list.
const HEAD: usize = 48;

/// One file, from the User Library on.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    way: Vec<OsString>,
    pub name: String,
    /// The set, or the folder.
    pub folder: String,
}

impl Preset {
    fn new(way: Vec<OsString>) -> Preset {
        let texts: Vec<_> = way.iter().map(|n| n.to_string_lossy()).collect();
        let (name, above) = texts.split_last().expect("a file has a name");
        let name = name[..name.len() - END.len()].into();
        // "Plugin Presets/<plugin>/" says nothing here
        let skip = if above.first().is_some_and(|a| a == ROOT) {
            2
        } else {
            0
        };
        let folder = above.get(skip..).unwrap_or_default().join("/");
        Preset { way, name, folder }
    }

    /// Of "Plugin Presets/<plugin>/<pack>/<name>": the plugin.
    pub fn plugin_folder(&self) -> Option<&str> {
        match &self.way[..] {
            [root, plugin, _, _, ..] if root == ROOT => plugin.to_str(),
            _ => None,
        }
    }
}

const END: &str = ".vstpreset";

/// Of this class, sorted.
pub fn find(library: &Path, class: &str) -> Result<Vec<Preset>, String> {
    let (mut all, mut looked) = (Vec::new(), 0);
    look(
        &top(library)?,
        &mut Vec::new(),
        class,
        &mut all,
        &mut looked,
    )?;
    all.sort_by_cached_key(|p| (p.folder.to_lowercase(), p.name.to_lowercase()));
    Ok(all)
}

/// What cannot be read is left out.
fn look(
    folder: &Folder,
    way: &mut Vec<OsString>,
    class: &str,
    all: &mut Vec<Preset>,
    looked: &mut usize,
) -> Done {
    let names = folder.names().map_err(|e| Fault::Failed(e.to_string()))?;
    for (name, kind) in names {
        *looked += 1;
        if all.len() >= MOST || *looked > NAMES {
            return Ok(());
        }
        way.push(name.clone());
        match kind {
            Kind::Folder if way.len() < DEEP => {
                if let Ok(next) = enter(folder, &name) {
                    let _ = look(&next, way, class, all, looked);
                }
            }
            Kind::File if name.to_str().is_some_and(|n| n.ends_with(END)) => {
                let mut head = [0; HEAD];
                let read = plain(folder, &name).map(|mut file| file.read_exact(&mut head));
                if matches!(read, Ok(Ok(()))) && class_of(&head) == Some(class) {
                    all.push(Preset::new(way.clone()));
                }
            }
            _ => {}
        }
        way.pop();
    }
    Ok(())
}

fn class_of(data: &[u8]) -> Option<&str> {
    let head = data.get(..HEAD).filter(|d| d.starts_with(b"VST3"))?;
    std::str::from_utf8(&head[8..40]).ok()
}

/// The state in it. Through no link, and again only of this class: it can have changed.
pub fn read(library: &Path, preset: &Preset, class: &str) -> Result<Vec<u8>, String> {
    let (name, above) = preset.way.split_last().ok_or("no name")?;
    let mut folder = top(library)?;
    for name in above {
        folder = enter(&folder, name)?;
    }
    let mut data = Vec::new();
    let read = plain(&folder, name)?.take(SIZE + 1).read_to_end(&mut data);
    read.map_err(|e| e.to_string())?;
    if data.len() as u64 > SIZE {
        return Err("it is too large".into());
    }
    let state = (class_of(&data) == Some(class)).then(|| state_in(&data));
    let state = state.flatten().filter(|state| !state.is_empty());
    state
        .map(Vec::from)
        .ok_or_else(|| "it is damaged, or of another plugin".into())
}

/// The chunk "Comp".
fn state_in(data: &[u8]) -> Option<&[u8]> {
    let number = |at: usize| {
        let bytes = data.get(at..at.checked_add(8)?)?;
        usize::try_from(u64::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let list = data.get(number(40)?..)?.strip_prefix(b"List")?;
    let count = u32::from_le_bytes(list.get(..4)?.try_into().ok()?) as usize;
    let entry = list[4..].chunks_exact(20).take(count);
    let entry = entry.into_iter().find(|entry| entry.starts_with(b"Comp"))?;
    let at = |i: usize| usize::try_from(u64::from_le_bytes(entry[i..i + 8].try_into().ok()?)).ok();
    let (from, size) = (at(4)?, at(12)?);
    data.get(from..from.checked_add(size)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder as Temp;
    use std::fs;
    use std::os::unix::fs::symlink;

    const CLASS: &str = "56535456697461766974616C00000000";

    fn file(class: &str, state: &[u8]) -> Vec<u8> {
        let mut all = b"VST3\x01\0\0\0".to_vec();
        all.extend(class.as_bytes());
        all.extend((48 + state.len() as u64).to_le_bytes());
        all.extend(state);
        all.extend(b"List\x01\0\0\0Comp");
        all.extend(48u64.to_le_bytes());
        all.extend((state.len() as u64).to_le_bytes());
        all
    }

    #[test]
    fn those_of_the_plugin() {
        let temp = Temp::new();
        let top = temp.0.join("library");
        let sets = top.join("Plugin Presets/Vital");
        for dir in [sets.join("B"), sets.join("a"), top.join("Mine")] {
            fs::create_dir_all(dir).unwrap();
        }
        let other = "0".repeat(32);
        fs::write(sets.join("B/Two.vstpreset"), file(CLASS, b"two")).unwrap();
        fs::write(sets.join("a/One.vstpreset"), file(CLASS, b"one")).unwrap();
        fs::write(sets.join("a/Other.vstpreset"), file(&other, b"x")).unwrap();
        fs::write(sets.join("a/Short.vstpreset"), b"VST3").unwrap();
        fs::write(top.join("Mine/Own.vstpreset"), file(CLASS, b"own")).unwrap();
        fs::write(temp.0.join("secret.vstpreset"), file(CLASS, b"secret")).unwrap();
        symlink(
            temp.0.join("secret.vstpreset"),
            top.join("Mine/Link.vstpreset"),
        )
        .unwrap();
        let all = find(&top, CLASS).unwrap();
        let shown: Vec<_> = all.iter().map(|p| (&*p.folder, &*p.name)).collect();
        assert_eq!(shown, [("a", "One"), ("B", "Two"), ("Mine", "Own")]);
        assert_eq!(read(&top, &all[1], CLASS), Ok(b"two".to_vec()));
        // it changes after the list was made
        let one = sets.join("a/One.vstpreset");
        fs::write(&one, file(&other, b"x")).unwrap();
        assert!(read(&top, &all[0], CLASS).is_err());
        fs::remove_file(&one).unwrap();
        symlink(temp.0.join("secret.vstpreset"), &one).unwrap();
        assert!(read(&top, &all[0], CLASS).is_err());
    }

    #[test]
    fn a_damaged_file() {
        let good = file(CLASS, b"state");
        assert_eq!(state_in(&good), Some(&b"state"[..]));
        for n in 0..good.len() {
            assert_eq!(state_in(&good[..n]), None, "{n}");
        }
        for at in [40, good.len() - 16, good.len() - 8] {
            let mut bad = good.clone();
            bad[at..at + 8].fill(0xff);
            assert_eq!(state_in(&bad), None, "{at}");
        }
    }
}
