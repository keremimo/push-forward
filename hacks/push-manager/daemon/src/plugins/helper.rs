//! What a job asks others for: the helper in Python, the look into a bundle, the download. They are
//! values, so tests and another kind of plugin bring their own.

use super::disk::Fault;
use super::install::Made;
use super::job::Work;
use super::store::{Check, Store};
use crate::files::place::Folder;
use crate::helpers::{self, Info, PLUGIN_INFO, PLUGIN_JOB};
use crate::link::{Link, Paths};
use crate::log;
use crate::run::{Run, Stop};
use rustix::fs::{fstatvfs, syncfs};
use rustix::process::{Pid, Signal, getpgrp, kill_process_group};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

/// Of one command, and of one look into a bundle.
const LIMIT: Duration = Duration::from_secs(5 * 60);
const INFO_LIMIT: Duration = Duration::from_secs(20);
/// A helper writes by itself. So often we look how much, and after so much the disk gets it.
const LOOK: Duration = Duration::from_millis(100);
const MUCH: u64 = 16 << 20;
/// Left-over helpers get this long to go.
const GONE: Duration = Duration::from_secs(1);

/// One command of plugin_job.py. Gives its output.
pub trait Helper {
    fn run(&self, args: &[&OsStr]) -> Result<Vec<u8>, String>;
}

/// Where downloads come from. `stop` also ends a `read`.
pub trait Source {
    fn open(&self, url: &str, size: u64, stop: &Stop) -> io::Result<Box<dyn Read>>;
}

impl Source for Link {
    fn open(&self, url: &str, size: u64, stop: &Stop) -> io::Result<Box<dyn Read>> {
        Ok(Box::new(self.fetch(url, size, stop)?))
    }
}

/// All that one job works with.
pub struct Tools {
    pub helper: Box<dyn Helper>,
    pub check: Box<dyn Check>,
    pub source: Box<dyn Source>,
}

impl Tools {
    /// `stop` ends all of them.
    pub fn new(paths: &Paths, link: &Link, stop: &Stop) -> Tools {
        let run = |limit| {
            let mut run = Run::helper(limit);
            run.stop = stop.clone();
            run
        };
        Tools {
            helper: Box::new(Python {
                dir: paths.dir.clone(),
                run: run(LIMIT),
            }),
            check: Box::new(Loads {
                dir: paths.racks.clone(), // as Go
                run: run(INFO_LIMIT),
            }),
            source: Box::new(link.clone()),
        }
    }
}

fn scripts(paths: &Paths) -> PathBuf {
    paths.dir.join("helper")
}

pub struct Python {
    /// P
    pub dir: PathBuf,
    pub run: Run,
}

impl Helper for Python {
    fn run(&self, args: &[&OsStr]) -> Result<Vec<u8>, String> {
        let go = || helpers::python(&self.dir.join("helper"), PLUGIN_JOB, &self.run, args);
        if args[0] != "unpack" {
            return go();
        }
        let disk = fs::File::open(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let free = || {
            fstatvfs(&disk)
                .ok()
                .map(|s| s.f_bavail.saturating_mul(s.f_frsize))
        };
        let sync = || _ = syncfs(&disk);
        paced(&free, &sync, go)
    }
}

struct Loads {
    dir: PathBuf,
    run: Run,
}

impl Check for Loads {
    fn info(&self, bundle: &Path) -> Result<Info, String> {
        helpers::info(&self.dir, &self.run, bundle)
    }
}

/// Calls `sync` each time that `f` has filled `MUCH` of the disk: Live records there, and must not wait
/// for all of it at once.
fn paced<T>(
    free: &(dyn Fn() -> Option<u64> + Sync),
    sync: &(dyn Fn() + Sync),
    f: impl FnOnce() -> T,
) -> T {
    thread::scope(|all| {
        let (runs, over) = channel::<()>();
        let watch = move || {
            let mut last = free().unwrap_or(0);
            while over.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                let now = free().unwrap_or(last);
                if last.saturating_sub(now) >= MUCH {
                    sync();
                    last = now;
                }
                last = last.max(now); // somebody deleted
            }
        };
        if let Err(e) = thread::Builder::new().spawn_scoped(all, watch) {
            log::line(&format!("plugins: nobody watches the helper: {e}"));
        }
        let _runs = runs; // also gone after a panic
        f()
    })
}

/// Ends helpers of a Push Manager that died: they would go on writing into tmp/.
pub fn end_left_over(paths: &Paths) {
    let ours = [&scripts(paths), &paths.racks].map(|dir| {
        [PLUGIN_JOB, PLUGIN_INFO].map(|script| dir.join(script).as_os_str().as_bytes().to_vec())
    });
    let ours = ours.concat();
    let end = Instant::now() + GONE;
    loop {
        let groups = left_over(&ours);
        for group in &groups {
            let _ = kill_process_group(*group, Signal::KILL);
        }
        if groups.is_empty() || Instant::now() >= end {
            return;
        }
        log::line("plugins: ended a helper that was left over");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Groups of processes that run one of these scripts with our limit.
fn left_over(scripts: &[Vec<u8>]) -> Vec<Pid> {
    let mut groups = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let dir = entry.path();
        let read = |name: &str| fs::read(dir.join(name)).unwrap_or_default();
        let has = |all: &[u8], good: &dyn Fn(&[u8]) -> bool| all.split(|b| *b == 0).any(good);
        if !has(&read("cmdline"), &|arg| scripts.iter().any(|s| s == arg))
            || !has(&read("environ"), &|text| {
                text.starts_with(b"PUSH_HACK_LIMIT=")
            })
        {
            continue;
        }
        // 12 (name with anything) S parent group
        let stat = String::from_utf8_lossy(&read("stat")).into_owned();
        let group = stat
            .rsplit(')')
            .next()
            .and_then(|rest| rest.split(' ').nth(3));
        let group = group.and_then(|g| Pid::from_raw(g.parse().ok()?));
        groups.extend(group.filter(|g| *g != getpgrp() && !g.is_init()));
    }
    groups
}

/// Presets of one class, ready for `add_pack`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Converted {
    /// Empty when `files` is 0.
    pub dir: PathBuf,
    pub files: u64,
    pub same: u64,
    pub bad: u64,
    /// paths of `same` files, ours or not
    pub shares: Vec<String>,
    /// name in `dir` -> digest
    pub digests: HashMap<String, String>,
}

fn is_hex(text: &str, length: usize, letters: std::ops::RangeInclusive<u8>) -> bool {
    let good = |b: u8| b.is_ascii_digit() || letters.contains(&b);
    text.len() == length && text.bytes().all(good)
}

fn is_class(text: &str) -> bool {
    is_hex(text, 32, b'A'..=b'F')
}

fn bad_output(what: impl std::fmt::Display) -> String {
    format!("bad helper output: {what}")
}

fn other() -> String {
    bad_output("other fields than expected")
}

/// Missing: 0, as in Go.
pub fn number(from: &Value, key: &str) -> Result<u64, String> {
    match &from[key] {
        Value::Null => Ok(0),
        n => n.as_u64().ok_or_else(other),
    }
}

/// Missing: "".
pub fn text(from: &Value, key: &str) -> Result<String, String> {
    match &from[key] {
        Value::Null => Ok(String::new()),
        text => text.as_str().map(String::from).ok_or_else(other),
    }
}

/// Missing: none.
pub fn each<'a>(from: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match &from[key] {
        Value::Null => Ok(&[]),
        all => all.as_array().map(Vec::as_slice).ok_or_else(other),
    }
}

/// `file` of each entry of `bad`.
fn bad_files(from: &Value) -> Result<Vec<String>, String> {
    let all = each(from, "bad")?.iter();
    all.map(|b| text(b, "file")).collect()
}

impl Work<'_> {
    pub fn ask(&self, args: &[&OsStr]) -> Result<Value, String> {
        let said = helpers::json(&self.tools.helper.run(args)?)?;
        match said.is_object() {
            true => Ok(said),
            false => Err(other()),
        }
    }

    /// Digests of all presets in the User Library, and where they are. Slow: reads all of it.
    pub fn digests(&self) -> Result<HashMap<String, String>, String> {
        // a half set there must not count as presets that the user has
        self.store.finish()?;
        let library = &self.store.paths().library;
        let said = self.ask(&["digests".as_ref(), library.as_ref()])?;
        let all = match &said["digests"] {
            Value::Null => return Ok(HashMap::new()),
            all => all.as_object().ok_or_else(other)?,
        };
        let one = |(digest, path): (&String, &Value)| {
            Ok((digest.clone(), path.as_str().ok_or_else(other)?.into()))
        };
        all.iter().map(one).collect()
    }

    /// Makes preset files in `out` of what is in `from`, by class. Not those in `have`. A file that
    /// cannot be read has no class: it counts for the only one, else under "". Gives those too.
    pub fn convert(
        &self,
        from: &Path,
        glob: &str,
        out: &Path,
        have: &HashMap<String, String>,
    ) -> Result<Made, String> {
        let known = self.write_known(have)?;
        let glob = format!("--glob={glob}");
        let known_arg = format!("--known={}", known.display());
        let mut args: Vec<&OsStr> = vec!["convert".as_ref(), from.as_ref(), out.as_ref()];
        if glob != "--glob=" {
            args.push(glob.as_ref());
        }
        args.push(known_arg.as_ref());
        let said = self.ask(&args);
        let _ = fs::remove_file(known);
        let said = said?;

        let mut all = BTreeMap::<String, Converted>::new();
        for made in each(&said, "made")? {
            let (file, class) = (text(made, "file")?, text(made, "class_id")?);
            let dir = out.join(&class);
            let name = Path::new(&file).file_name().and_then(OsStr::to_str);
            let name = name.filter(|name| is_class(&class) && dir.join(name) == Path::new(&file));
            let name = name.ok_or_else(|| bad_output(format!("file {file:?}, class {class:?}")))?;
            let c = all.entry(class).or_default();
            c.dir = dir;
            c.files += 1;
            let digest = text(made, "digest")?;
            if !digest.is_empty() {
                c.digests.insert(name.into(), digest);
            }
        }
        let same = match &said["same_ids"] {
            Value::Null => None,
            same => Some(same.as_object().ok_or_else(other)?),
        };
        for (class, n) in same.into_iter().flatten() {
            if !is_class(class) {
                return Err(bad_output(format!("class {class:?}")));
            }
            let c = all.entry(class.clone()).or_default();
            c.same = n.as_u64().ok_or_else(other)?;
            if said["known"].is_null() {
                continue;
            }
            for digest in each(&said["known"], class)? {
                let path = digest.as_str().and_then(|digest| have.get(digest));
                c.shares.extend(path.cloned());
            }
        }
        let bad = bad_files(&said)?;
        if !bad.is_empty() {
            let only = match all.len() {
                1 => all.keys().next().cloned(),
                _ => None,
            };
            all.entry(only.unwrap_or_default()).or_default().bad = bad.len() as u64;
        }
        Ok((all, bad))
    }

    /// The digests, one in a line, in a new file that user ableton can read.
    fn write_known(&self, have: &HashMap<String, String>) -> Result<PathBuf, String> {
        let mut lines = String::new();
        for digest in have.keys().filter(|d| is_hex(d, 64, b'a'..=b'f')) {
            lines.push_str(digest);
            lines.push('\n');
        }
        let path = self.job.path(&self.job.dir, "known");
        let written = fs::File::create_new(&path).and_then(|mut file| {
            file.write_all(lines.as_bytes())?;
            file.set_permissions(fs::Permissions::from_mode(0o644))
        });
        match written {
            Ok(()) => Ok(path),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Loads the files of `c` in the plugin. Bad ones are deleted and counted.
    pub fn try_in(&self, bundle: &Path, class: &str, c: &mut Converted) -> Result<(), String> {
        if c.files == 0 {
            return Ok(());
        }
        let args: [&OsStr; 4] = [
            "try".as_ref(),
            bundle.as_ref(),
            class.as_ref(),
            c.dir.as_ref(),
        ];
        let bad = bad_files(&self.ask(&args)?)?;
        if bad.is_empty() {
            return Ok(());
        }
        let folder = self.store.in_tmp(&c.dir)?;
        for name in bad {
            remove_one(self.store, &folder, &name)?;
            c.files = c.files.saturating_sub(1);
            c.bad += 1;
        }
        if c.files == 0 {
            c.dir = PathBuf::new();
        }
        Ok(())
    }
}

/// The name comes from a helper.
fn remove_one(store: &Store, folder: &Folder, name: &str) -> Result<(), String> {
    if name.contains('/') || matches!(name, "" | "." | "..") {
        return Err(bad_output(format!("file {name:?}")));
    }
    let gone: Result<(), Fault> = store.disk.remove(folder, name.as_ref());
    Ok(gone?)
}

#[cfg(test)]
mod tests;
