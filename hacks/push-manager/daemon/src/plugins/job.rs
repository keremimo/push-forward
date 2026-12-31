//! One install or one add: its folder, its steps, how it stops.

use super::bundles::{exists, has_live_device};
use super::disk::base;
use super::fetch::Wanted;
use super::helper::{Tools, number};
use super::state::Plugin;
use super::store::{Change, Check, Store, Undo};
use crate::helpers::Info;
use crate::log;
use crate::run::Stop;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Step, bytes done, bytes in all. 0: not known.
pub type Report = Box<dyn Fn(&str, u64, u64) + Send>;

pub struct Job {
    /// in tmp/, only root writes: downloads, bundles to place
    pub dir: PathBuf,
    /// in `dir`, user ableton writes: unpacked, converted
    pub work: PathBuf,
    pub stop: Stop,
    report: Report,
    names: Cell<u32>,
    notes: RefCell<Vec<String>>,
}

impl Job {
    /// The folders are there already.
    pub fn new(dir: PathBuf, stop: Stop, report: Report) -> Job {
        Job {
            work: dir.join("work"),
            dir,
            stop,
            report,
            names: Cell::new(0),
            notes: RefCell::default(),
        }
    }

    /// The next part begins. Err: the job was stopped.
    pub fn step(&self, name: &str) -> Result<(), String> {
        self.stopped()?;
        self.report(name, 0, 0);
        Ok(())
    }

    pub fn report(&self, step: &str, done: u64, total: u64) {
        (self.report)(step, done, total);
    }

    pub fn stopped(&self) -> Result<(), String> {
        if self.stop.stopped() {
            return Err("The job was stopped.".into());
        }
        Ok(())
    }

    /// A new name in this folder of the job.
    pub fn path(&self, dir: &Path, kind: &str) -> PathBuf {
        self.names.set(self.names.get() + 1);
        dir.join(format!("{kind}-{}", self.names.get()))
    }

    /// For the user, each only once.
    pub fn note(&self, text: &str) {
        let (text, mut all) = (one_line(text), self.notes.borrow_mut());
        if !all.contains(&text) {
            all.push(text);
        }
    }

    pub fn has_notes(&self) -> bool {
        !self.notes.borrow().is_empty()
    }

    pub fn notes(self) -> Vec<String> {
        self.notes.into_inner()
    }
}

/// Takes back what a job did, the last first. "" or what could not be taken back.
pub fn take_back(undos: Vec<Undo>) -> String {
    let failed: Vec<_> = undos
        .into_iter()
        .rev()
        .filter_map(|undo| undo.run().err())
        .collect();
    failed.join("; ")
}

/// Lines of a helper as one sentence.
pub fn one_line(text: &str) -> String {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.collect::<Vec<_>>().join("; ")
}

/// What all archives of one job may unpack together. Never more than `Store::room`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub bytes: u64,
    pub files: u64,
}

pub const LIMITS: Limits = Limits {
    bytes: u64::MAX,
    files: 20_000,
};

/// What a job did. Names, and sentences for the user.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Did {
    pub plugins: Vec<String>,
    pub packs: Vec<String>,
    pub notes: Vec<String>,
}

/// A job at work. Errors and notes are for the user: one sentence, the detail after a colon.
pub struct Work<'a> {
    pub store: &'a Arc<Store>,
    pub job: Job,
    pub tools: Tools,
    pub undos: Vec<Undo>,
    pub plugins: Vec<String>,
    pub packs: Vec<String>,
    /// Digests of the User Library, with what this job added. None: not read yet.
    pub have: Option<HashMap<String, String>>,
    left: Limits,
    /// Bundles that failed their check.
    no_info: Mutex<HashSet<PathBuf>>,
}

/// What `run` needs.
pub struct Order<'a> {
    pub store: &'a Arc<Store>,
    pub tools: Tools,
    pub stop: Stop,
    pub report: Report,
    pub limits: Limits,
}

/// Goes with its folder.
struct Room<'a>(&'a Store, PathBuf);

impl Drop for Room<'_> {
    fn drop(&mut self) {
        self.0.drop_folder(&self.1);
    }
}

/// Runs `f` with `folder`, one of `new_folder`, or a new one. The folder goes in any case. An error,
/// also a stop or a panic, takes back what `f` did.
pub fn run(
    order: Order,
    folder: Option<PathBuf>,
    f: impl FnOnce(&mut Work) -> Result<(), String>,
) -> Result<Did, String> {
    let Order { store, .. } = order;
    let folder = folder.map_or_else(|| store.new_folder("job"), Ok);
    let room = Room(store, folder.map_err(|e| one_line(&e))?);
    let mut work = Work {
        store,
        job: Job::new(room.1.clone(), order.stop, order.report),
        tools: order.tools,
        undos: Vec::new(),
        plugins: Vec::new(),
        packs: Vec::new(),
        have: None,
        left: order.limits,
        no_info: Mutex::default(),
    };
    let done = catch_unwind(AssertUnwindSafe(|| {
        f(&mut work)?;
        work.job.stopped() // after this it is done
    }));
    match done.unwrap_or_else(|panic| Err(panicked(&*panic))) {
        Ok(()) => {
            work.undos.into_iter().for_each(Undo::keep);
            Ok(Did {
                plugins: work.plugins,
                packs: work.packs,
                notes: work.job.notes(),
            })
        }
        Err(mut e) => {
            let left = take_back(work.undos);
            if !left.is_empty() {
                e = format!("{e} (not all of it could be taken back: {left})");
            }
            Err(one_line(&e))
        }
    }
}

pub fn panicked(what: &(dyn Any + Send)) -> String {
    let text = what.downcast_ref::<String>().map(String::as_str);
    let text = text.or(what.downcast_ref::<&str>().copied());
    format!("panic: {}", text.unwrap_or("a bug, see the log"))
}

/// Looks into each bundle once, and into none after a stop.
struct Once<'a> {
    check: &'a dyn Check,
    job: &'a Stop,
    failed: &'a Mutex<HashSet<PathBuf>>,
}

impl Check for Once<'_> {
    fn info(&self, bundle: &Path) -> Result<Info, String> {
        let failed = || self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if self.job.stopped() || failed().contains(bundle) {
            return Err("not again".into());
        }
        self.check
            .info(bundle)
            .inspect_err(|_| _ = failed().insert(bundle.into()))
    }
}

impl Work<'_> {
    /// What went wrong, or that the job was stopped.
    pub fn failed(&self, what: impl std::fmt::Display, e: String) -> String {
        match self.job.stopped() {
            Err(stopped) => stopped,
            Ok(()) => format!("{what}: {e}"),
        }
    }

    /// Fetches and unpacks, only these patterns. Gives the folder. `what` begins the error.
    pub fn download(
        &mut self,
        what: &str,
        name: &str,
        file: Wanted,
        only: &[String],
    ) -> Result<PathBuf, String> {
        let step = format!("Downloading {name}");
        self.job.step(&step)?;
        let path = self.job.path(&self.job.dir, "download");
        let folder = self.store.in_tmp(&self.job.dir)?;
        let as_name = path.file_name().unwrap_or_default();
        self.fetch(file, &folder, as_name, |done| {
            self.job.report(&step, done, file.size);
        })
        .map_err(|e| self.failed(format!("{what} could not be downloaded"), e))?;
        let unpacked = self.unpack(name, &path, only);
        let _ = folder.unlink(as_name);
        unpacked.map_err(|e| self.failed(format!("{what} could not be unpacked"), e))
    }

    pub fn unpack(&mut self, name: &str, file: &Path, only: &[String]) -> Result<PathBuf, String> {
        self.job.step(&format!("Unpacking {name}"))?;
        // also against a bomb: a small archive that never ends
        let bytes = self.left.bytes.min(self.store.room()?);
        let folder = self.job.path(&self.job.work, "in");
        let bytes = format!("--max-bytes={bytes}");
        let files = format!("--max-files={}", self.left.files);
        let only: Vec<_> = only.iter().map(|glob| format!("--only={glob}")).collect();
        let mut args: Vec<&OsStr> = vec!["unpack".as_ref(), file.as_ref(), folder.as_ref()];
        args.extend([bytes.as_ref(), files.as_ref()] as [&OsStr; 2]);
        args.extend(only.iter().map(OsStr::new));
        let said = self.ask(&args)?;
        self.left.bytes = self.left.bytes.saturating_sub(number(&said, "bytes")?);
        self.left.files = self.left.files.saturating_sub(number(&said, "files")?);
        Ok(folder)
    }

    /// Loads these bundles. Gives class -> name of its bundle. `want`: one of them must be there.
    pub fn check(
        &mut self,
        name: &str,
        bundles: &[PathBuf],
        want: &[String],
    ) -> Result<BTreeMap<String, String>, String> {
        let mut classes = BTreeMap::new();
        for bundle in bundles {
            self.job.step(&format!("Checking {name}"))?;
            let path = bundle.to_string_lossy();
            let file = base(&path);
            if !exists(bundle) {
                return Err(format!("The package of {name} does not hold {file}."));
            }
            let info = self.tools.check.info(bundle);
            let info = info.and_then(|info| match info.classes.is_empty() {
                true => Err("no plugin inside".into()),
                false => Ok(info),
            });
            let info = info.map_err(|e| self.failed(format!("{name} does not work on Push"), e))?;
            self.check_link(name, bundle, &info)?;
            classes.extend(info.classes.into_iter().map(|c| (c.uid, file.to_owned())));
        }
        if !want.is_empty() && !want.iter().any(|class| classes.contains_key(class)) {
            return Err(format!("The package of {name} holds another plugin."));
        }
        Ok(classes)
    }

    /// Loads the bundle once more, through our live link. It does not work: the link is off for it, and
    /// the plugin goes in without. Err: only a stop.
    fn check_link(&mut self, name: &str, bundle: &Path, alone: &Info) -> Result<(), String> {
        if has_live_device(bundle) {
            return Ok(());
        }
        let path = self.job.path(&self.job.dir, "link").with_extension("vst3");
        let own = path.file_name().unwrap_or_default().to_string_lossy();
        if let Err(e) = self.store.try_link(bundle, &self.job.dir, &own) {
            log::line(&format!("plugins: {name}: no live link: {e}"));
            return self.job.stopped();
        }
        let ids = |info: &Info| -> HashSet<_> {
            let ids = info.classes.iter().map(|c| c.uid.clone());
            ids.collect()
        };
        let linked = self.tools.check.info(&path);
        self.job.stopped()?;
        let why = match linked {
            Ok(linked) if ids(&linked) == ids(alone) => return Ok(()),
            Ok(_) => "other plugins inside".into(),
            Err(e) => e,
        };
        log::line(&format!("plugins: {name}: not with the live link: {why}"));
        let text = bundle.to_string_lossy();
        let file = base(&text).to_owned();
        match self.store.link_off(&file, true) {
            Ok(true) => {
                let store = self.store.clone();
                let undo = move || store.link_off(&file, false).map(drop);
                self.undos.push(Undo::new(undo));
            }
            Ok(false) => {}
            Err(e) => log::line(&format!("plugins: {name}: {e}")),
        }
        self.job.note(&format!(
            "{name} does not work with Edit live, so that is off. Its window does not change your Set."
        ));
        Ok(())
    }

    /// For bundles of the user.
    pub fn once(&self) -> impl Check + '_ {
        Once {
            check: &*self.tools.check,
            job: &self.job.stop,
            failed: &self.no_info,
        }
    }

    pub fn place(&mut self, p: Plugin, bundles: &[PathBuf]) -> Result<(), String> {
        let name = p.name.clone();
        self.undos.push(self.store.place(&self.job, p, bundles)?);
        self.plugins.push(name);
        Ok(())
    }

    /// A removal is taken back.
    pub fn set_phase(&mut self, id: &str, phase: &str) -> Result<(), String> {
        let set = |store: &Store, id: &str, phase: &str, was: &str| {
            store.change(|state| {
                let p = state.plugins.iter_mut().find(|p| p.id == id);
                let Some(p) = p else {
                    return Change::Same(None);
                };
                let old = std::mem::replace(&mut p.phase, phase.into());
                Change::Save(Some((old, std::mem::replace(&mut p.was, was.into()))))
            })
        };
        if let Some((phase, was)) = set(self.store, id, phase, "")? {
            let (store, id) = (self.store.clone(), id.to_owned());
            let undo = move || set(&store, &id, &phase, &was).map(drop);
            self.undos.push(Undo::new(undo));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests;
