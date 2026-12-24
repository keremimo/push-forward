//! The helpers in Python, and what they say. Push Manager in Go has the same files built in.
#![allow(dead_code)] // plugins and racks need it

use crate::files::place::temporary;
use crate::plugins::windows::is_windows;
use crate::run::{Run, RunError};
use crate::winplugins::run_beside;
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

pub const PLUGIN_JOB: &str = "plugin_job.py";
pub const PLUGIN_INFO: &str = "plugin_info.py";

/// plugin_job.py imports the others from its folder.
const FILES: [(&str, &str); 4] = [
    (
        "formats.py",
        include_str!("../../src/plugins/helper/formats.py"),
    ),
    (
        "unpack.py",
        include_str!("../../src/plugins/helper/unpack.py"),
    ),
    (
        PLUGIN_JOB,
        include_str!("../../src/plugins/helper/plugin_job.py"),
    ),
    (
        PLUGIN_INFO,
        include_str!("../../src/pluginracks/plugin_info.py"),
    ),
];

/// The rack around a plugin, for Push's browser.
pub const RACK: &str =
    include_str!("../../../../core/livedevice/templates/vst3-instrument.adg.xml");

/// One writes at a time. Folders that were synced since our start.
static SYNCED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Runs one of the scripts from `dir`, a folder of ours that user ableton can read. Writes what it
/// needs and is not there or differs. Gives its output, one line of JSON.
pub fn python(dir: &Path, script: &str, run: &Run, args: &[&OsStr]) -> Result<Vec<u8>, String> {
    put(dir, script).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(script);
    // -I: nothing from the user's own Python folders
    let mut all: Vec<&OsStr> = vec!["python3".as_ref(), "-I".as_ref(), path.as_ref()];
    all.extend(args);
    // it loads a Windows plugin, and that starts Wine
    let done = match args.iter().any(is_windows) {
        true => run_beside(run.clone(), true, &all),
        false => run.go(&all),
    };
    done.map_err(|e| {
        // it can say in its output why it failed
        if let RunError::Failed { said, .. } = &e
            && let Ok(said) = serde_json::from_slice::<Value>(said)
            && let Some(why) = said["error"].as_str().filter(|why| !why.is_empty())
        {
            return why.into();
        }
        e.to_string()
    })
}

fn put(dir: &Path, script: &str) -> io::Result<()> {
    let mut synced = SYNCED.lock().unwrap_or_else(PoisonError::into_inner);
    // PLUGIN_INFO needs no other one. PLUGIN_JOB needs all, PLUGIN_INFO too
    let needs = |name: &str| script != PLUGIN_INFO || name == PLUGIN_INFO;
    for (name, text) in FILES.into_iter().filter(|(name, _)| needs(name)) {
        let path = dir.join(name);
        if fs::read(&path).is_ok_and(|now| now == text.as_bytes()) {
            continue;
        }
        synced.retain(|there| there != dir);
        DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
        let new = dir.join(temporary());
        let written = (|| {
            let mut file = File::create_new(&new)?;
            file.write_all(text.as_bytes())?;
            file.set_permissions(Permissions::from_mode(0o644))?;
            file.sync_all()?;
            fs::rename(&new, &path)
        })();
        if let Err(e) = written {
            let _ = fs::remove_file(&new);
            return Err(e);
        }
    }
    // racks start a helper for each plugin, and Live waits for each sync
    if !synced.iter().any(|there| there == dir) {
        #[cfg(test)]
        tests::SYNCS.with(|n| n.set(n.get() + 1));
        File::open(dir)?.sync_all()?;
        synced.push(dir.into());
    }
    Ok(())
}

/// What `plugin_info.py info` reads from one bundle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub vendor: String,
    pub classes: Vec<Class>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Class {
    pub uid: String,
    pub name: String,
    /// instrument, effect, other
    pub kind: String,
    pub params: Vec<Param>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Param {
    pub id: u32,
    pub title: String,
    /// as in VST3
    pub flags: i32,
    pub list: bool,
}

/// One row of Live's plugin database, from `plugin_info.py db`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    pub uid: String,
    pub name: String,
    pub vendor: String,
    pub path: String,
    /// Live's word: instr, audiofx, ...
    pub kind: String,
}

/// Loads a bundle as user ableton. 20 s is enough for a plugin of Linux.
pub fn info(dir: &Path, run: &Run, bundle: &Path) -> Result<Info, String> {
    let out = python(dir, PLUGIN_INFO, run, &["info".as_ref(), bundle.as_ref()])?;
    Info::read(&json(&out)?).ok_or_else(|| BAD.into())
}

/// All plugins that Live has switched on.
pub fn listed(dir: &Path, run: &Run, database: &Path) -> Result<Vec<Listed>, String> {
    let out = python(dir, PLUGIN_INFO, run, &["db".as_ref(), database.as_ref()])?;
    let all = json(&out)?;
    let all = match &all {
        Value::Null => Some(Vec::new()),
        all => all
            .as_array()
            .and_then(|all| all.iter().map(Listed::read).collect()),
    };
    all.ok_or_else(|| BAD.into())
}

const BAD: &str = "bad helper output: other fields than expected";

/// Output of a helper.
pub fn json(out: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(out).map_err(|e| format!("bad helper output: {e}"))
}

/// Missing: empty, as in Go. Another type: None.
fn text(from: &Value, key: &str) -> Option<String> {
    match &from[key] {
        Value::Null => Some(String::new()),
        text => text.as_str().map(String::from),
    }
}

fn each<T>(from: &Value, key: &str, read: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    match &from[key] {
        Value::Null => Some(Vec::new()),
        all => all.as_array()?.iter().map(read).collect(),
    }
}

impl Info {
    pub fn read(from: &Value) -> Option<Info> {
        from.as_object()?;
        Some(Info {
            vendor: text(from, "vendor")?,
            classes: each(from, "classes", Class::read)?,
        })
    }
}

impl Class {
    pub fn read(from: &Value) -> Option<Class> {
        from.as_object()?;
        Some(Class {
            uid: text(from, "uid")?,
            name: text(from, "name")?,
            kind: text(from, "kind")?,
            params: each(from, "params", Param::read)?,
        })
    }
}

impl Param {
    pub fn read(from: &Value) -> Option<Param> {
        let number = |key| match &from[key] {
            Value::Null => Some(0),
            n => n.as_i64(),
        };
        from.as_object()?;
        Some(Param {
            id: number("id")?.try_into().ok()?,
            title: text(from, "title")?,
            flags: number("flags")?.try_into().ok()?,
            list: from["list"]
                .as_bool()
                .or(from["list"].is_null().then_some(false))?,
        })
    }
}

impl Listed {
    fn read(from: &Value) -> Option<Listed> {
        from.as_object()?;
        Some(Listed {
            uid: text(from, "uid")?,
            name: text(from, "name")?,
            vendor: text(from, "vendor")?,
            path: text(from, "path")?,
            kind: text(from, "type")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::User;
    use crate::tests::go::Folder;
    use std::os::unix::fs::MetadataExt;
    use std::time::Duration;

    thread_local! {
        /// Of folders, by this thread.
        pub static SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Only after a change, and once for each folder.
    #[test]
    fn the_folder_is_synced_once() {
        let t = Folder::new();
        let dir = t.0.join("helper");
        let syncs = |script| {
            SYNCS.set(0);
            put(&dir, script).unwrap();
            SYNCS.get()
        };
        assert_eq!([PLUGIN_INFO, PLUGIN_INFO].map(syncs), [1, 0]);
        assert_eq!([PLUGIN_JOB, PLUGIN_JOB, PLUGIN_INFO].map(syncs), [1, 0, 0]);
        fs::write(dir.join(PLUGIN_INFO), "old").unwrap();
        assert_eq!([PLUGIN_INFO, PLUGIN_INFO].map(syncs), [1, 0]);
        // there before our start: one that died can have left it unsynced
        let left = t.0.join("left");
        fs::rename(&dir, &left).unwrap();
        SYNCS.set(0);
        put(&left, PLUGIN_INFO).unwrap();
        assert_eq!(SYNCS.get(), 1);
    }

    fn as_ableton() -> Run {
        let mut run = Run::helper(Duration::from_secs(60));
        run.user = Some(User {
            name: "ableton".into(),
            uid: 1000,
            gid: 100,
            home: "/tmp".into(),
        });
        run
    }

    #[test]
    fn scripts_are_written_once_and_again_when_changed() {
        let t = Folder::new();
        let dir = t.0.join("helper");
        put(&dir, PLUGIN_JOB).unwrap();
        let path = dir.join("formats.py");
        let first = fs::metadata(&path).unwrap();
        assert_eq!(first.mode() & 0o777, 0o644);
        put(&dir, PLUGIN_JOB).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().ino(), first.ino());
        fs::write(&path, "old").unwrap();
        put(&dir, PLUGIN_JOB).unwrap();
        assert_eq!(fs::read(&path).unwrap(), FILES[0].1.as_bytes());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 4); // no temporary one
        let racks = t.0.join("racks");
        put(&racks, PLUGIN_INFO).unwrap();
        let names = fs::read_dir(&racks)
            .unwrap()
            .map(|e| e.unwrap().file_name());
        assert_eq!(names.collect::<Vec<_>>(), [PLUGIN_INFO]);
    }

    #[test]
    fn a_helper_runs_and_says_why_it_failed() {
        let t = Folder::new();
        let dir = t.0.join("helper");
        let missing = t.0.join("missing");
        let scan = ["scan".as_ref(), missing.as_ref()];
        let e = python(&dir, PLUGIN_JOB, &as_ableton(), &scan).unwrap_err();
        assert!(
            !e.starts_with("exit status") && e.contains("missing"),
            "{e}"
        );
        // needs plugin_info.py beside it
        let sets = t.0.join("sets");
        fs::create_dir(&sets).unwrap();
        fs::write(sets.join("one.vstpreset"), "x").unwrap();
        let class = "0".repeat(32);
        let tried = [
            "try".as_ref(),
            missing.as_ref(),
            class.as_ref(),
            sets.as_ref(),
        ];
        let e = python(&dir, PLUGIN_JOB, &as_ableton(), &tried).unwrap_err();
        assert!(
            e.contains("did not load") && !e.contains("No module"),
            "{e}"
        );
        let e = info(&dir, &as_ableton(), &t.0.join("no.vst3")).unwrap_err();
        assert!(e.starts_with("exit status 1: "), "{e}");
    }

    #[test]
    fn output_is_read_as_go_reads_it() {
        let info = Info::read(
            &json(br#"{"vendor":"V","classes":[{"uid":"A","name":"N","kind":"effect","params":[{"id":4294967295,"title":"T","flags":-1,"list":true}]},{"uid":"B","params":null}],"more":1}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(info.classes[0].params[0].id, u32::MAX);
        assert_eq!(info.classes[0].params[0].flags, -1);
        assert!(info.classes[0].params[0].list && info.classes[1].params.is_empty());
        assert_eq!(Info::read(&json(b"[]").unwrap()), None);
        assert_eq!(Info::read(&json(br#"{"vendor":1}"#).unwrap()), None);
        assert!(json(b"no").unwrap_err().starts_with("bad helper output: "));
    }

    #[test]
    fn the_rack_is_a_rack() {
        assert!(RACK.contains("<InstrumentGroupDevice"));
    }
}
