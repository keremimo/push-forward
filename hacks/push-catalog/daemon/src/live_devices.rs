//! entries of a hack's Live devices in Push's browser (crates/push-device, docs/live-devices.md), and
//! their plugin bundle. User's racks stay.

use crate::archive::MANY;
use crate::file;
use crate::hack_json::{self, HackJson};
use crate::places::Places;
use crate::web::Say;
use flate2::read::MultiGzDecoder;
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

const MANIFEST: &str = ".livedevice-presets"; // JSON list of files that the hack wrote
const INFO: &str = "Ableton Folder Info"; // Live's cache, goes with the folder it describes
/// Of a rack, unpacked.
const RACK: u64 = 16 << 20;
/// Folders in folders. Deeper ones stay.
const DEPTH: usize = 64;

const CLASSES: &str = "Contents/Resources/livedevice.json";

/// The plugin of the hack's devices. A folder of another kind is not ours, and a link never is.
pub fn bundle(p: &Places, hack: &HackJson) -> Option<PathBuf> {
    let name = hack.get("live_devices").and_then(Value::as_str)?;
    let fits = |b: u8| b.is_ascii_alphanumeric() || b" ._-".contains(&b);
    let good = name.bytes().all(fits) && name.starts_with(|c: char| c.is_ascii_alphanumeric());
    let bundle = p.vst3.join(format!("{name}.vst3"));
    let real = fs::symlink_metadata(&bundle).is_ok_and(|m| m.is_dir());
    (good && real && bundle.join(CLASSES).is_file()).then_some(bundle)
}

/// The browser folders that the plugin bundle of the hack lists. Only ones right in Instruments
/// or Audio Effects: a bad list must not remove anything else.
fn folders(p: &Places, hack: &HackJson) -> Vec<PathBuf> {
    let Some(bundle) = bundle(p, hack) else {
        return Vec::new();
    };
    let list = hack_json::read(&bundle.join(CLASSES));
    let list = list.as_ref().and_then(|v| v.get("presets")?.as_array());
    let Ok(root) = fs::canonicalize(&p.presets) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for folder in list.into_iter().flatten().filter_map(Value::as_str) {
        let Ok(real) = fs::canonicalize(folder) else {
            continue; // not there
        };
        let kind = real.parent().and_then(|k| k.strip_prefix(&root).ok());
        let kind = kind.and_then(Path::to_str);
        if matches!(kind, Some("Instruments" | "Audio Effects"))
            && real.is_dir()
            && !out.contains(&real)
        {
            out.push(real);
        }
    }
    out
}

/// In the order they are to be removed.
#[derive(Default)]
struct Plan {
    files: Vec<PathBuf>,
    infos: Vec<PathBuf>,
    folders: Vec<PathBuf>, // deepest first
}

/// Only what the hack wrote: files that a manifest lists, or, in a folder from before there were
/// manifests, racks without plugin state. Then folders that are empty but for INFO.
pub fn remove(p: &Places, hack: &HackJson, say: Say) -> io::Result<()> {
    let mut plan = Plan::default();
    for top in folders(p, hack) {
        look(&top, 0, &mut plan);
    }
    plan.carry_out(say)
}

impl Plan {
    fn carry_out(&self, say: Say) -> io::Result<()> {
        let at = |path: &Path, e: io::Error| io::Error::other(format!("{}: {e}", path.display()));
        let gone = |done: io::Result<()>, path| match done {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(at(path, e)),
            _ => Ok(()),
        };
        for file in &self.files {
            gone(fs::remove_file(file), file)?;
        }
        for info in &self.infos {
            gone(fs::remove_dir_all(info), info)?;
        }
        for folder in &self.folders {
            if fs::remove_dir(folder).is_ok() {
                let line = format!(">> removed browser entries {}", folder.display());
                say(&crate::fetch::one_line(&line)); // named in hack.json
            }
        }
        let all = [&self.files, &self.infos, &self.folders];
        let changed: BTreeSet<_> = all
            .into_iter()
            .flatten()
            .filter_map(|p| p.parent())
            .collect();
        if changed.len() > MANY
            && let Some((on, folder)) = changed
                .iter()
                .find_map(|f| Some((file::open_folder(f).ok()?, f)))
        {
            return file::sync_disk(&on).map_err(|e| at(folder, e)); // all are below Live's presets
        }
        for folder in changed {
            gone(file::sync_folder(folder), folder)?;
        }
        Ok(())
    }
}

/// true: nothing in it will be left. Links are never followed and always stay.
fn look(dir: &Path, depth: usize, plan: &mut Plan) -> bool {
    let entries = fs::read_dir(dir).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    let Ok(entries) = entries else {
        return false;
    };
    let listed = manifest(dir);
    let (mut empty, mut info) = (true, None);
    for entry in entries {
        let (name, path) = (entry.file_name(), entry.path());
        let Ok(kind) = entry.file_type() else {
            empty = false;
            continue;
        };
        if kind.is_dir() {
            if name == INFO {
                info = Some(path);
            } else {
                empty &= depth < DEPTH && look(&path, depth + 1, plan);
            }
            continue;
        }
        let ours = !kind.is_symlink()
            && match &listed {
                Some(names) => name == MANIFEST || name.to_str().is_some_and(|n| names.contains(n)),
                None => {
                    depth == 0
                        && kind.is_file()
                        && path.extension() == Some(OsStr::new("adg"))
                        && no_state(&path)
                }
            };
        if ours {
            plan.files.push(path);
        }
        empty &= ours;
    }
    if empty {
        plan.infos.extend(info);
        plan.folders.push(dir.into());
    }
    empty
}

/// None: there is none. Cannot be read: empty, so nothing is ours.
fn manifest(dir: &Path) -> Option<HashSet<String>> {
    let path = dir.join(MANIFEST);
    path.exists().then(|| {
        let list = hack_json::read(&path);
        let names = list
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        let names = names.filter_map(Value::as_str);
        let names = names.filter(|n| !n.contains(['/', '\\']));
        names.map(String::from).collect()
    })
}

/// A rack as push-device writes it. One that Live saved has the plugin's state: the user's.
fn no_state(rack: &Path) -> bool {
    let mut xml = Vec::new();
    let read = file::open(rack).and_then(|f| {
        MultiGzDecoder::new(io::BufReader::new(f))
            .take(RACK)
            .read_to_end(&mut xml)
    });
    let has = |what: &[u8]| xml.windows(what.len()).any(|w| w == what);
    read.is_ok() && has(b"<ProcessorState />") && !has(b"<ProcessorState>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::tests::{synced, watch};
    use crate::lock::tests::Folder;
    use crate::places::tests::below;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use serde_json::{Value, json};
    use std::io::Write;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    const BARE: &[u8] = b"<Ableton><ProcessorState /></Ableton>";
    const FULL: &[u8] = b"<Ableton><ProcessorState>\n0A000000\n</ProcessorState></Ableton>";

    fn write(path: &Path, data: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn rack(path: &Path, xml: &[u8]) {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(xml).unwrap();
        write(path, &gz.finish().unwrap());
    }

    fn hack(t: &Folder, live_devices: Value) -> HackJson {
        let json = json!({"id": "my-hack", "live_devices": live_devices});
        write(&t.0.join("hack.json"), json.to_string().as_bytes());
        HackJson::load(&t.0).unwrap()
    }

    fn put_bundle(p: &Places, json: &Value) {
        let file = "My Hack.vst3/Contents/Resources/livedevice.json";
        write(&p.vst3.join(file), json.to_string().as_bytes());
    }

    fn removed(p: &Places, hack: &HackJson) -> Vec<String> {
        let mut said = Vec::new();
        remove(p, hack, &mut |line| said.push(line.to_string())).unwrap();
        said
    }

    fn there(path: PathBuf) -> bool {
        fs::symlink_metadata(path).is_ok()
    }

    #[test]
    fn what_is_gone_already_does_not_stop_it() {
        let t = Folder::new();
        let dir = t.0.join("dir");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("last"), "").unwrap();
        let plan = Plan {
            files: vec![dir.join("gone"), t.0.join("gone/file"), dir.join("last")],
            infos: vec![dir.join(INFO)],
            folders: vec![dir.clone()],
        };
        plan.carry_out(&mut |_| ()).unwrap();
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        let files = vec![dir]; // a real failure still is one
        let plan = Plan {
            files,
            ..Plan::default()
        };
        assert!(plan.carry_out(&mut |_| ()).is_err());
    }

    #[test]
    fn what_it_deletes_is_gone_from_the_disk_too() {
        let t = Folder::new();
        let p = below(&t.0);
        let dir = p.presets.join("Instruments/My Hack");
        put_bundle(&p, &json!({"presets": [dir]}));
        rack(&dir.join("Bare.adg"), BARE);
        rack(&dir.join("Saved.adg"), FULL);
        rack(&dir.join("Sounds/Pad.adg"), BARE);
        write(&dir.join("Sounds/.livedevice-presets"), br#"["Pad.adg"]"#);
        let root = fs::canonicalize(&t.0).unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        assert_eq!(removed(&p, &hack(&t, json!("My Hack"))).len(), 1);
        assert!(synced(&root).contains(&dir));
        fs::remove_file(dir.join("Saved.adg")).unwrap();
        rack(&dir.join("Bare.adg"), BARE);
        assert_eq!(removed(&p, &hack(&t, json!("My Hack"))).len(), 1);
        assert!(synced(&root).contains(dir.parent().unwrap()));
    }

    #[test]
    fn many_folders_are_one_sync() {
        // with root it is one more
        for (n, want) in [(MANY - 1, vec![false; MANY]), (MANY, vec![true])] {
            for works in [true, false] {
                let t = Folder::new();
                let root = t.0.join("root");
                let folders: Vec<_> = (0..n).map(|n| root.join(n.to_string())).collect();
                let files: Vec<_> = folders.iter().map(|f| f.join("x")).collect();
                files.iter().for_each(|f| write(f, b""));
                let plan = Plan {
                    files,
                    folders: vec![folders[0].clone()], // so root changes too
                    ..Plan::default()
                };
                let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
                let to = seen.clone();
                watch(Some(Box::new(move |whole| {
                    to.borrow_mut().push(whole);
                    works
                        .then_some(())
                        .ok_or_else(|| io::Error::other("no disk"))
                })));
                let done = plan.carry_out(&mut |_| ());
                watch(None);
                if works {
                    done.unwrap();
                    assert_eq!(seen.take(), want);
                } else {
                    let why = done.unwrap_err().to_string();
                    assert!(why.ends_with(": no disk"), "{why}");
                }
            }
        }
    }

    #[test]
    fn only_a_bundle_of_devices() {
        let t = Folder::new();
        let p = below(&t.0);
        let ours = p.vst3.join("My Hack.vst3");
        write(&ours.join("Contents/x.so"), b"");
        assert_eq!(bundle(&p, &hack(&t, json!("My Hack"))), None); // somebody's plugin
        write(&ours.join(CLASSES), b"{}");
        for (name, want) in [
            (json!("My Hack"), Some(ours.clone())),
            (json!("Other"), None),
            (json!("../vst3/My Hack"), None),
            (json!(""), None),
            (json!(null), None),
        ] {
            assert_eq!(bundle(&p, &hack(&t, name)), want);
        }
        symlink(&ours, p.vst3.join("Link.vst3")).unwrap();
        assert_eq!(bundle(&p, &hack(&t, json!("Link"))), None);
    }

    // self-test 4
    #[test]
    fn live_device_folders() {
        let t = Folder::new();
        let p = below(&t.0);
        let (inst, afx) = (
            p.presets.join("Instruments"),
            p.presets.join("Audio Effects"),
        );
        for dir in [
            inst.join("My Hack"),
            afx.join("My Hack"),
            inst.join("Other"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        let keep = t.0.join("keep");
        fs::create_dir_all(p.presets.join("Drums/x")).unwrap();
        fs::create_dir_all(&keep).unwrap();
        symlink(&keep, inst.join("link")).unwrap();
        let presets = json!([
            inst.join("My Hack"),
            afx.join("My Hack"),
            inst.join("My Hack"),
            keep,
            inst,
            p.presets,
            inst.join("My Hack/../../../keep"),
            inst.join("link"),
            inst.join("not there"),
            p.presets.join("Drums/x"),
            5,
            "",
            "\0"
        ]);
        put_bundle(&p, &json!({"socket": "/s", "presets": presets}));
        let real = |dir: PathBuf| fs::canonicalize(dir).unwrap();
        assert_eq!(
            folders(&p, &hack(&t, json!("My Hack"))),
            [real(inst.join("My Hack")), real(afx.join("My Hack"))]
        );
        for bad in [
            json!("../vst3/My Hack"),
            json!(".My Hack"),
            json!(""),
            json!("Nobody"),
            json!(["My Hack"]),
            json!(5),
            Value::Null,
        ] {
            assert!(folders(&p, &hack(&t, bad.clone())).is_empty(), "{bad}");
        }
        for bad in [
            json!([]),
            json!({}),
            json!({"presets": "x"}),
            json!({"presets": {"x": 1}}),
        ] {
            put_bundle(&p, &bad);
            assert!(folders(&p, &hack(&t, json!("My Hack"))).is_empty(), "{bad}");
        }
    }

    // self-test 5
    #[test]
    fn remove_takes_only_what_the_hack_wrote() {
        let t = Folder::new();
        let p = below(&t.0);
        let inst = p.presets.join("Instruments/My Hack");
        let afx = p.presets.join("Audio Effects/My Hack");
        put_bundle(&p, &json!({"socket": "/s", "presets": [inst, afx]}));
        for (path, xml) in [
            (inst.join("Synth.adg"), BARE),
            (inst.join("Saved.adg"), FULL),
            (inst.join("Unlisted.adg"), BARE),
            (inst.join("Sounds/Pad.adg"), FULL),
            (inst.join("Mine/Bare.adg"), BARE),
            (afx.join("Verb.adg"), BARE),
            (afx.join("Old.adg"), BARE),
        ] {
            rack(&path, xml);
        }
        write(
            &inst.join(".livedevice-presets"),
            br#"["Synth.adg", "../x", "Gone.adg"]"#,
        );
        write(&inst.join("Sounds/.livedevice-presets"), br#"["Pad.adg"]"#);
        for dir in [&inst, &inst.join("Sounds"), &afx] {
            write(&dir.join("Ableton Folder Info/cache"), b"x");
        }
        let real = |dir: &Path| fs::canonicalize(dir).unwrap();
        let want = [real(&inst.join("Sounds")), real(&afx)]
            .map(|d| format!(">> removed browser entries {}", d.display()));
        assert_eq!(removed(&p, &hack(&t, json!("My Hack"))), want);
        for kept in [
            "Saved.adg",
            "Unlisted.adg",
            "Mine/Bare.adg",
            "Ableton Folder Info/cache",
        ] {
            assert!(there(inst.join(kept)), "took {kept}");
        }
        for gone in ["Synth.adg", ".livedevice-presets", "Sounds"] {
            assert!(!there(inst.join(gone)), "left {gone}");
        }
        assert!(!there(afx));
        assert!(there(p.presets.join("Audio Effects")));
    }

    #[test]
    fn links_and_odd_files_stay() {
        let t = Folder::new();
        let p = below(&t.0);
        let dir = p.presets.join("Instruments/My Hack");
        put_bundle(&p, &json!({"presets": [dir]}));
        let keep = t.0.join("keep");
        rack(&keep.join("Bare.adg"), BARE);
        rack(&dir.join("Bare.adg"), BARE);
        write(&dir.join("NoGzip.adg"), b"<ProcessorState />");
        rack(&dir.join("Other.txt"), BARE);
        symlink(keep.join("Bare.adg"), dir.join("File link.adg")).unwrap();
        symlink(&keep, dir.join("Folder link")).unwrap();
        let mut deep = dir.join("deep");
        for _ in 0..100 {
            deep.push("d");
        }
        fs::create_dir_all(&deep).unwrap();
        assert!(
            Command::new("mkfifo")
                .arg(dir.join("Pipe.adg"))
                .status()
                .unwrap()
                .success()
        );
        // state after the first 16 MiB is not seen, as before
        let mut long = BARE.to_vec();
        long.resize(16 << 20, b' ');
        long.extend(FULL);
        rack(&dir.join("Long.adg"), &long);
        assert_eq!(removed(&p, &hack(&t, json!("My Hack"))), [""; 0]);
        for kept in [
            "NoGzip.adg",
            "Other.txt",
            "File link.adg",
            "Folder link",
            "Pipe.adg",
        ] {
            assert!(there(dir.join(kept)), "took {kept}");
        }
        assert!(there(deep) && there(keep.join("Bare.adg")));
        assert!(!there(dir.join("Bare.adg")) && !there(dir.join("Long.adg")));

        // manifest that cannot be read: nothing is ours. one that names a link: link stays
        for text in [
            "broken",
            r#"{"x":1}"#,
            r#"["File link.adg", "Folder link", "a\\b", 5]"#,
        ] {
            rack(&dir.join("Bare.adg"), BARE);
            write(&dir.join("a\\b"), b"x");
            write(&dir.join(".livedevice-presets"), text.as_bytes());
            assert_eq!(removed(&p, &hack(&t, json!("My Hack"))), [""; 0]);
            for kept in ["Bare.adg", "a\\b", "File link.adg", "Folder link"] {
                assert!(there(dir.join(kept)), "{text}: took {kept}");
            }
            assert!(!there(dir.join(".livedevice-presets")));
        }
    }
}
