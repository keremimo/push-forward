//! What we installed: the state file, and all that changes with it. One at a time.

use super::job::Job;
use super::recipe::Recipe;
use super::rows::Row;
use super::state::{Pack, Plugin, State};
use crate::helpers::Info;
use crate::link::{Link, Paths};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Loads a bundle. The job gets one, so another kind of plugin brings its own.
pub trait Check: Send + Sync {
    fn info(&self, bundle: &Path) -> Result<Info, String>;
}

/// Takes one thing back. Belongs to the job, which runs them from last to first.
pub type Undo = Box<dyn FnOnce() -> Result<(), String> + Send>;

pub struct Store {
    paths: Paths,
    recipes: Vec<Recipe>,
    link: Link, // closed: no new step begins
}

pub enum Change<T> {
    Save(T),
    /// Nothing to save.
    Same(T),
    No(String),
}

/// The store while Live is stopped: nobody else has it, no cut set is left. Free again when dropped.
/// Goes into `stopped` of `live::Work`, never into `after`: `tidy` there waits for the store.
pub struct Steady {
    store: Arc<Store>,
}

/// What a restart did.
#[derive(Debug, Default, PartialEq)]
pub struct Applied {
    pub notes: Vec<String>,
    /// for the user. "": nothing went wrong
    pub error: String,
    /// names of plugins that Live did not have before
    pub newest: Vec<String>,
}

/// Where a plugin is that takes presets.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub name: String,
    pub bundle: PathBuf,
}

impl Store {
    /// Waits for P/owner.lock, however long. Changes nothing yet. Err: it can never work here.
    pub fn open(paths: &Paths, recipes: Vec<Recipe>, link: &Link) -> io::Result<Arc<Store>> {
        todo!("Task 6")
    }

    /// No file: empty. A bad file is an error. Waits for nobody.
    pub fn load(&self) -> Result<State, String> {
        todo!("Task 6")
    }

    /// Ends a cut set first, then saves what `f` changed.
    pub fn change<T>(&self, f: impl FnOnce(&mut State) -> Change<T>) -> Result<T, String> {
        todo!("Task 6")
    }

    /// Ends a cut set, or says why it cannot.
    pub fn finish(&self) -> Result<(), String> {
        todo!("Task 6")
    }

    /// Before Live stops. Err: another change takes longer than `wait`.
    pub fn hold(self: &Arc<Self>, wait: Duration) -> Result<Steady, String> {
        todo!("Task 6")
    }

    /// Copies checked bundles and puts them in, or into staged/ when something is there already.
    /// `from`: finished folders, wherever they come from.
    pub fn place(self: &Arc<Self>, job: &Job, p: Plugin, from: &[PathBuf]) -> Result<Undo, String> {
        todo!("Task 6")
    }

    /// `from`: folder with .vstpreset files. `Pack.files` and its free name come back.
    pub fn add_pack(
        self: &Arc<Self>,
        job: &Job,
        p: Pack,
        from: &Path,
    ) -> Result<(Pack, Undo), String> {
        todo!("Task 6")
    }

    /// The user takes a set away. Some: files that they had changed, and that stay. None: no such
    /// set of ours.
    pub fn remove_pack(&self, plugin: &str, name: &str) -> Result<Option<u64>, String> {
        todo!("Task 6")
    }

    /// Goes at the next restart. false: it is not ours.
    pub fn mark_remove(&self, id: &str) -> Result<bool, String> {
        todo!("Task 6")
    }

    /// Paths in Live's own list. `live`: when it started. A bundle that got its place before is ready.
    pub fn seen_by_live(&self, paths: &[String], live: SystemTime) -> Result<(), String> {
        todo!("Task 6")
    }

    /// All bundles of `r` are where we put them. Some: the phase, a removal taken back.
    /// `hash`: also unchanged.
    pub fn intact(&self, p: &Plugin, r: &Recipe, hash: bool) -> Option<String> {
        todo!("Task 6")
    }

    /// The plugin of ours with this class. "" as `id`: any.
    pub fn managed(&self, state: &State, id: &str, class: &str) -> Option<Target> {
        todo!("Task 6")
    }

    /// A plugin of the user with this class. Loads bundles.
    pub fn on_disk(&self, state: &State, class: &str, check: &dyn Check) -> Option<Target> {
        todo!("Task 6")
    }

    /// Half a sentence when there is less than 3 GB.
    pub fn room(&self) -> Result<(), String> {
        todo!("Task 6")
    }

    /// New folder tmp/<kind>-... with work/ for user ableton in it, for a job or an upload.
    pub fn new_folder(&self, kind: &str) -> Result<PathBuf, String> {
        todo!("Task 6")
    }

    /// Removes one of `new_folder`.
    pub fn drop_folder(&self, folder: &Path) {
        todo!("Task 6")
    }

    /// For the page. Writes nothing, waits for nobody, hashes nothing.
    pub fn rows(&self, state: &State) -> Vec<Row> {
        todo!("Task 6")
    }

    /// Bundles with an empty place, from staged/ or replaced/. Limit of 20 s. Gives notes.
    pub fn fill_empty(&self) -> Result<Vec<String>, String> {
        todo!("Task 6")
    }

    /// After a restart: old bundles, sets of plugins that are gone.
    pub fn tidy(&self) -> Result<(), String> {
        todo!("Task 6")
    }

    /// At the start, after `fill_empty`: all that a cut left. No helper of a job may run any more.
    pub fn clean_up(&self) -> Result<Vec<String>, String> {
        todo!("Task 6")
    }

    pub fn recipes(&self) -> &[Recipe] {
        &self.recipes
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }
}

impl Steady {
    /// While Live is stopped. No rename begins after `until`.
    pub fn apply(self, until: Instant) -> Applied {
        todo!("Task 6")
    }
}
