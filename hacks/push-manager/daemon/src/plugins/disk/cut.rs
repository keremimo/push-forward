//! Ends the work of this thread before any step of `Disk`, like a kill or a power cut. For tests.

use super::{Done, Fault};
use crate::files::place::{Folder, Kind};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// The process ends.
    Kill,
    /// The same, and files that nobody synced are empty.
    Power,
    /// Go ends: this step and all after it say no.
    Closed,
    /// Only this step goes wrong.
    Fail,
}

type On = Box<dyn FnMut(&str)>;

#[derive(Default)]
struct Now {
    cut: Option<(How, usize)>,
    /// Name of a step.
    kill: Option<String>,
    /// All steps so far: what, and the name.
    steps: Vec<String>,
    /// Written, not synced.
    files: Vec<File>,
    on: Option<On>,
    /// Looks at the clock that are still in time.
    looks: Option<usize>,
    late: bool,
    free: Option<Box<dyn FnMut() -> u64>>,
    hash_time: Option<Duration>,
    /// Number of a file or folder that gives an error when it is read.
    broken: Option<u64>,
}

thread_local!(static NOW: RefCell<Now> = RefCell::default());

struct Cut;

fn now<T>(f: impl FnOnce(&mut Now) -> T) -> T {
    NOW.with_borrow_mut(f)
}

/// Runs `f` and cuts it before step `at`, from 1 on. None: it was killed. Gives all steps too.
pub fn at<T>(how: How, at: usize, f: impl FnOnce() -> T) -> (Option<T>, Vec<String>) {
    now(|n| {
        n.cut = Some((how, at));
        n.steps.clear();
        n.files.clear();
    });
    let done = catch_unwind(AssertUnwindSafe(f));
    let steps = now(|n| {
        n.cut = None;
        n.files.clear();
        std::mem::take(&mut n.steps)
    });
    match done {
        Ok(done) => (Some(done), steps),
        Err(cut) if cut.is::<Cut>() => (None, steps),
        Err(other) => resume_unwind(other),
    }
}

/// Killed before the first step of this name.
pub fn kill_at<T>(step: &str, f: impl FnOnce() -> T) -> Option<T> {
    now(|n| n.kill = Some(step.into()));
    let (done, _) = at(How::Kill, usize::MAX, f);
    now(|n| n.kill = None);
    done
}

/// Its steps, without a cut.
pub fn steps<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let (done, steps) = at(How::Fail, usize::MAX, f);
    (done.unwrap(), steps)
}

/// `on` hears of each step right before it, while `f` runs.
pub fn with<T>(on: impl FnMut(&str) + 'static, f: impl FnOnce() -> T) -> T {
    now(|n| n.on = Some(Box::new(on)));
    let done = f();
    now(|n| n.on = None);
    done
}

/// The end of the time comes after so many looks. Gives if it came.
pub fn in_looks<T>(looks: usize, f: impl FnOnce() -> T) -> (T, bool) {
    now(|n| (n.looks, n.late) = (Some(looks), false));
    let done = f();
    (done, now(|n| (n.looks = None, n.late).1))
}

/// So many bytes are free, asked anew each time.
pub fn with_free<T>(free: impl FnMut() -> u64 + 'static, f: impl FnOnce() -> T) -> T {
    now(|n| n.free = Some(Box::new(free)));
    let done = f();
    now(|n| n.free = None);
    done
}

pub fn with_hash_time<T>(time: Duration, f: impl FnOnce() -> T) -> T {
    now(|n| n.hash_time = Some(time));
    let done = f();
    now(|n| n.hash_time = None);
    done
}

/// Reading this file or bundle is an error.
pub fn unreadable<T>(path: impl AsRef<Path>, f: impl FnOnce() -> T) -> T {
    let number = std::fs::metadata(path).unwrap().ino();
    now(|n| n.broken = Some(number));
    let done = f();
    now(|n| n.broken = None);
    done
}

pub fn read(what: impl AsFd) -> Done {
    let number = rustix::fs::fstat(what).unwrap().st_ino;
    match now(|n| n.broken) == Some(number) {
        true => Err(Fault::Failed("Input/output error".into())),
        false => Ok(()),
    }
}

/// Tests run on small disks: enough, but for `with_free`.
pub fn free() -> u64 {
    now(|n| n.free.as_mut().map_or(u64::MAX, |free| free()))
}

pub fn hash_time() -> Option<Duration> {
    now(|n| n.hash_time)
}

pub fn late() -> Done {
    now(|n| match &mut n.looks {
        None => Ok(()),
        Some(0) => {
            n.late = true;
            Err(Fault::Late)
        }
        Some(looks) => {
            *looks -= 1;
            Ok(())
        }
    })
}

pub fn wrote(file: &File) {
    now(|n| n.files.push(file.try_clone().unwrap()));
}

/// None: all.
pub fn synced(file: Option<&File>) {
    let number = |file: &File| file.metadata().unwrap().ino();
    now(|n| match file.map(number) {
        Some(one) => n.files.retain(|file| number(file) != one),
        None => n.files.clear(),
    });
}

/// `new`: a step that does not begin when Go has ended.
pub fn step(what: &str, folder: &Folder, name: &OsStr, new: bool) -> Done {
    let label = format!("{what} {}", name.display());
    if let Some(mut on) = now(|n| n.on.take()) {
        on(&label);
        now(|n| n.on = Some(on));
    }
    let (cut, number) = now(|n| {
        let number = n.steps.len() + 1;
        if n.kill.as_ref() == Some(&label) {
            n.cut = Some((How::Kill, number));
        }
        n.steps.push(label);
        (n.cut, number)
    });
    let said = |text: &str| Err(Fault::Failed(text.into()));
    match cut {
        Some((How::Closed, at)) if number >= at && new => said("Push Manager has ended"),
        Some((How::Fail, at)) if number == at => said("no luck"),
        Some((how @ (How::Kill | How::Power), at)) if number == at => {
            if what == "remove tree" {
                remove_one(folder, name); // in the middle of it
            }
            if how == How::Power {
                now(|n| n.files.iter().for_each(|file| file.set_len(0).unwrap()));
            }
            resume_unwind(Box::new(Cut)) // without a line about a panic
        }
        _ => Ok(()),
    }
}

/// One file of this tree.
fn remove_one(folder: &Folder, name: &OsStr) -> bool {
    let Ok(folder) = folder.open(name) else {
        return false;
    };
    let mut all = folder.names().unwrap().into_iter();
    all.any(|(name, kind)| match kind {
        Kind::Folder => remove_one(&folder, &name),
        _ => folder.unlink(&name).is_ok(),
    })
}
