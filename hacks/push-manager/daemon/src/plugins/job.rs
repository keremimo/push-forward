//! One install or one add: its folder, its steps, how it stops.

use super::store::Undo;
use crate::run::Stop;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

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
