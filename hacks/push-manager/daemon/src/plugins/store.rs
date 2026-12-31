//! What we installed: the state file, and all that changes with it. One at a time.

use super::disk::{self, Clock, Disk, Done, Fault, below, enter, new_name, path_in, text, top};
use super::recipe::Recipe;
use super::state::{READY, REMOVING, State};
use super::windows;
use crate::files::place::{Folder, Owner};
use crate::files::steps::{RESERVE, Steps};
use crate::helpers::Info;
use crate::link::{Link, Paths};
use crate::run::User;
use crate::winplugins::Windows;
use rustix::fs::{OFlags, fstatvfs};
use rustix::process::{getegid, geteuid};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{DirBuilder, File, OpenOptions, TryLockError, symlink_metadata};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

const STATE: &str = "state.json";
const LOCK: &str = "owner.lock";
/// Between two tries to get it.
const LOCK_WAIT: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 1000 });
/// Bytes that must be free before each big write.
pub(super) const FREE: u64 = 3 << 30;

/// Loads a bundle. The job gets one, so another kind of plugin brings its own.
pub trait Check: Send + Sync {
    fn info(&self, bundle: &Path) -> Result<Info, String>;
}

/// Takes one thing back. Belongs to the job, which runs them from last to first.
#[must_use = "run it if the job fails, or keep what was done"]
pub struct Undo(Box<dyn FnOnce() -> Result<(), String> + Send>);

impl Undo {
    pub fn new(back: impl FnOnce() -> Result<(), String> + Send + 'static) -> Undo {
        Undo(Box::new(back))
    }

    pub fn run(self) -> Result<(), String> {
        (self.0)()
    }

    /// It stays done.
    pub fn keep(self) {}
}

pub struct Store {
    pub(super) paths: Paths,
    /// Folders of bundles, as the state has them.
    pub(super) vst3: String,
    pub(super) staged: String,
    pub(super) recipes: Vec<Recipe>,
    /// See windows.rs. Not there: no Windows plugins.
    pub(super) wine: OnceLock<Arc<dyn Windows>>,
    /// Shows an installer to the user.
    pub(super) shows: OnceLock<Arc<dyn windows::Shows>>,
    /// The window of a Windows plugin has it.
    pub(super) wine_used: Mutex<()>,
    pub(super) disk: Disk,
    taken: Taken,
    /// The state file at the last look of the page, and what it says.
    seen: Mutex<Option<(Vec<u8>, Arc<State>)>>,
    /// Bundles of the user: time of the last change, and what they hold.
    pub(super) infos: Mutex<HashMap<PathBuf, (i64, Info)>>,
    /// Until we end, or are killed.
    _owner: File,
}

pub enum Change<T> {
    Save(T),
    /// Nothing to save.
    Same(T),
}

/// The store while Live is stopped: nobody else has it, no cut set is left. Free again when dropped.
/// Goes into `stopped` of `live::Work`, never into `after`: `tidy` there waits for the store.
pub struct Steady {
    pub(super) store: Arc<Store>,
    /// Why no plugin may change. Live can restart all the same.
    pub(super) trouble: Option<String>,
}

/// What a restart or a clean-up did.
#[must_use = "the user must see its notes and its error"]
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

/// Somebody has the store.
#[derive(Default)]
struct Taken {
    now: Mutex<bool>,
    free: Condvar,
}

/// The store is ours until this is dropped.
pub(super) struct Mine<'a>(&'a Taken);

impl Taken {
    /// false: not in this time. None: waits however long.
    fn take(&self, wait: Option<Duration>) -> bool {
        let end = wait.map(|wait| Instant::now() + wait);
        let mut now = self.lock();
        while *now {
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            now = match left {
                Some(Duration::ZERO) => return false,
                Some(left) => match self.free.wait_timeout(now, left) {
                    Ok((now, _)) => now,
                    Err(e) => e.into_inner().0,
                },
                None => self.free.wait(now).unwrap_or_else(PoisonError::into_inner),
            };
        }
        *now = true;
        true
    }

    fn give(&self) {
        *self.lock() = false;
        self.free.notify_one();
    }

    fn lock(&self) -> MutexGuard<'_, bool> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Mine<'_> {
    fn drop(&mut self) {
        self.0.give();
    }
}

impl Drop for Steady {
    fn drop(&mut self) {
        self.store.disk.at_once.store(false, Ordering::Relaxed);
        self.store.taken.give();
    }
}

/// P/owner.lock. Older releases take the same one. Waits until its owner has ended.
fn own(dir: &Path, link: &Link) -> io::Result<File> {
    DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
    let path = dir.join(LOCK);
    let named = |why: String| io::Error::other(format!("{}: {why}", path.display()));
    if symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err(named("not a plain file".into()));
    }
    let mut open = OpenOptions::new();
    open.read(true).write(true).create(true).mode(0o644);
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
    let file = open.custom_flags(flags).open(&path);
    let file = file.map_err(|e| named(e.to_string()))?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::Error(e)) if e.kind() != ErrorKind::Interrupted => {
                return Err(named(e.to_string()));
            }
            Err(_) if !link.open() => return Err(named("Push Manager has ended".into())),
            Err(_) => sleep(LOCK_WAIT),
        }
    }
}

impl Store {
    /// Waits for P/owner.lock, however long. Changes nothing yet. Err: it can never work here.
    pub fn open(
        paths: &Paths,
        recipes: Vec<Recipe>,
        link: &Link,
        steps: Arc<Steps>,
    ) -> io::Result<Arc<Store>> {
        let (uid, gid) = match User::find("ableton") {
            Err(_) if cfg!(test) => (geteuid().as_raw(), getegid().as_raw()),
            user => user.map(|user| (user.uid, user.gid))?,
        };
        let user = Owner {
            uid,
            gid,
            setgid: false,
        };
        Store::open_for(user, paths, recipes, link, steps)
    }

    pub(super) fn open_for(
        user: Owner,
        paths: &Paths,
        recipes: Vec<Recipe>,
        link: &Link,
        steps: Arc<Steps>,
    ) -> io::Result<Arc<Store>> {
        Ok(Arc::new(Store {
            vst3: text(&paths.vst3),
            staged: text(&paths.dir.join("staged")),
            paths: paths.clone(),
            recipes,
            wine: OnceLock::new(),
            shows: OnceLock::new(),
            wine_used: Mutex::default(),
            disk: Disk::new(link, steps, user),
            taken: Taken::default(),
            seen: Mutex::default(),
            infos: Mutex::default(),
            _owner: own(&paths.dir, link)?,
        }))
    }

    /// No file: empty. A bad file is an error. Waits for nobody.
    pub fn load(&self) -> Result<State, String> {
        match self.read()? {
            None => Ok(State::default()),
            Some(text) => State::read(&text).map_err(|e| self.named(e)),
        }
    }

    /// The same for the page, which asks often: reads the file each time, but the same bytes are
    /// understood only once.
    pub fn look(&self) -> Result<Arc<State>, String> {
        let Some(text) = self.read()? else {
            return Ok(Arc::default());
        };
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, state)) = seen.as_ref().filter(|(before, _)| *before == text) {
            return Ok(state.clone());
        }
        let state = Arc::new(State::read(&text).map_err(|e| self.named(e))?);
        *seen = Some((text, state.clone()));
        Ok(state)
    }

    /// None: no file.
    fn read(&self) -> Result<Option<Vec<u8>>, String> {
        let read = top(&self.paths.dir).and_then(|dir| disk::read(&dir, STATE.as_ref()));
        match read {
            Err(Fault::Gone(_)) => Ok(None),
            read => read.map(Some).map_err(|e| self.named(e.into())),
        }
    }

    fn named(&self, why: String) -> String {
        format!("{}: {why}", self.paths.dir.join(STATE).display())
    }

    pub(super) fn save(&self, state: &State) -> Result<(), String> {
        let dir = top(&self.paths.dir)?;
        Ok(self.disk.write(&dir, STATE, &state.write())?)
    }

    pub(super) fn take(&self) -> Mine<'_> {
        self.taken.take(None);
        Mine(&self.taken)
    }

    /// `load`, and a cut set is ended. Before each change. Who calls it has the store.
    pub(super) fn load_finished(&self) -> Result<State, String> {
        let mut state = self.load()?;
        if state.pending.is_some() {
            let done = self.finish_set(&mut state);
            done.map_err(|e| format!("a preset pack was not finished: {e}"))?;
        }
        Ok(state)
    }

    /// Ends a cut set first, then saves what `f` changed.
    pub fn change<T>(&self, f: impl FnOnce(&mut State) -> Change<T>) -> Result<T, String> {
        let _mine = self.take();
        let mut state = self.load_finished()?;
        match f(&mut state) {
            Change::Save(value) => self.save(&state).map(|()| value),
            Change::Same(value) => Ok(value),
        }
    }

    /// Ends a cut set, or says why it cannot.
    pub fn finish(&self) -> Result<(), String> {
        let _mine = self.take();
        self.load_finished().map(drop)
    }

    /// Before Live stops: ends a cut set, and makes the live links ready. If that cannot be done, `apply` says why. Err: another change
    /// takes longer than `wait`.
    pub fn hold(self: &Arc<Self>, wait: Duration) -> Result<Steady, String> {
        if !self.taken.take(Some(wait)) {
            return Err("Push Manager is busy. Try again in a moment.".into());
        }
        let mut steady = Steady {
            store: self.clone(),
            trouble: None,
        };
        match self.load_finished() {
            Ok(state) => self.links_ready(&state),
            Err(e) => steady.trouble = Some(e),
        }
        Ok(steady)
    }

    /// Goes at the next restart. false: it is not ours.
    pub fn mark_remove(&self, id: &str) -> Result<bool, String> {
        self.change(|state| {
            let Some(i) = state.find(id, &self.recipes) else {
                return Change::Same(false);
            };
            let p = &mut state.plugins[i];
            if p.phase == REMOVING {
                return Change::Same(true);
            }
            p.was = std::mem::replace(&mut p.phase, REMOVING.into());
            Change::Save(true)
        })
    }

    /// Half a sentence when there is less than 3 GB. Else so many bytes one step may write.
    pub fn room(&self) -> Result<u64, String> {
        let free = self.free_now()?;
        enough(free)?;
        Ok(free.saturating_sub(RESERVE))
    }

    /// So many bytes an upload may have: the step after it needs `FREE` again.
    pub fn spare(&self) -> Result<u64, String> {
        Ok(self.free_now()?.saturating_sub(FREE))
    }

    fn free_now(&self) -> Result<u64, String> {
        #[cfg(test)]
        return Ok(disk::cut::free());
        #[cfg(not(test))]
        self.free()
    }

    /// Bytes.
    fn free(&self) -> Result<u64, String> {
        let disk = top(&self.paths.dir)?;
        let disk = fstatvfs(&disk).map_err(|e| format!("the free space cannot be read: {e}"))?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    /// New folder tmp/<kind>-... with work/ for user ableton in it, for a job or an upload.
    pub fn new_folder(&self, kind: &str) -> Result<PathBuf, String> {
        let cannot = |e: Fault| format!("The work folder cannot be made: {}", String::from(e));
        let tmp = self.tmp().map_err(cannot)?;
        self.room()
            .map_err(|e| format!("Push cannot do this now: {e}"))?;
        let name = new_name(&format!("{kind}-"));
        let folder = self.disk.make_new(&tmp, name.as_ref()).map_err(cannot)?;
        let work = self.disk.make_for_user(&folder, "work".as_ref(), &tmp);
        if let Err(e) = work {
            let _ = self.disk.remove_tree(&tmp, &name);
            return Err(cannot(e));
        }
        Ok(self.paths.dir.join("tmp").join(name))
    }

    /// Removes one of `new_folder`.
    pub fn drop_folder(&self, folder: &Path) {
        let names = below(&self.paths.dir.join("tmp"), folder);
        let done = names.and_then(|names| match names[..] {
            [name] => Ok(self.disk.remove_tree(&self.tmp()?, name)?),
            _ => Err("not a folder of a job".into()),
        });
        if let Err(e) = done {
            crate::log::line(&format!("plugins: {}: {e}", folder.display()));
        }
    }

    /// P/tmp. Made if it is not there.
    pub(super) fn tmp(&self) -> Done<Folder> {
        self.disk.make(&top(&self.paths.dir)?, "tmp")
    }

    /// A folder of a job, or below it. No link on the way.
    pub(super) fn in_tmp(&self, path: &Path) -> Done<Folder> {
        let names = below(&self.paths.dir.join("tmp"), path).map_err(Fault::Odd)?;
        let mut folder = enter(&top(&self.paths.dir)?, "tmp")?;
        for name in names {
            folder = enter(&folder, name)?;
        }
        Ok(folder)
    }

    pub fn recipes(&self) -> &[Recipe] {
        &self.recipes
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }
}

fn enough(free: u64) -> Result<(), String> {
    if free >= FREE {
        return Ok(());
    }
    let free = free as f64 / f64::from(1 << 30);
    Err(format!(
        "there is not enough free space, 3 GB are needed and {free:.1} GB are free"
    ))
}

/// The two folders of bundles, opened once for one change. None: not there.
pub(super) struct Homes<'a> {
    pub store: &'a Store,
    pub vst3: Option<Folder>,
    pub staged: Option<Folder>,
}

impl<'a> Homes<'a> {
    pub fn open(store: &'a Store) -> Done<Homes<'a>> {
        let (top_of, name) = store.vst3_way()?;
        let or_none = |folder| match folder {
            Err(Fault::Gone(_)) => Ok(None),
            folder => folder.map(Some),
        };
        Ok(Homes {
            vst3: or_none(top(top_of).and_then(|top| enter(&top, name)))?,
            staged: or_none(top(&store.paths.dir).and_then(|dir| enter(&dir, "staged")))?,
            store,
        })
    }

    /// Makes those that are not there.
    pub fn make(store: &'a Store) -> Done<Homes<'a>> {
        let staged = store.disk.make(&top(&store.paths.dir)?, "staged")?;
        Ok(Homes {
            staged: Some(staged),
            ..Homes::to_put_in(store)?
        })
    }

    /// Bundles go out of staged/: only the folder that they go to is made.
    pub fn to_put_in(store: &'a Store) -> Done<Homes<'a>> {
        let (top_of, name) = store.vst3_way()?;
        let hidden = store.tmp()?;
        let vst3 = store.disk.make_for_user(&top(top_of)?, name, &hidden)?;
        Ok(Homes {
            vst3: Some(vst3.0),
            ..Homes::open(store)?
        })
    }

    pub fn is_staged(&self, path: &str) -> bool {
        disk::parent(path) == self.store.staged
    }

    /// Where a staged bundle goes.
    pub fn place_of(&self, path: &str) -> String {
        path_in(&self.store.vst3, disk::base(path))
    }

    /// A path of the state: its folder and name. None: not in our folders, so we never touch it.
    pub fn at<'b>(&self, path: &'b str) -> Option<(&Folder, &'b OsStr)> {
        let name = disk::base(path);
        let folder = match disk::parent(path) {
            _ if matches!(name, "" | "." | "..") => None,
            parent if parent == self.store.staged => self.staged.as_ref(),
            parent if parent == self.store.vst3 => self.vst3.as_ref(),
            _ => None,
        };
        Some((folder?, name.as_ref()))
    }

    pub fn there(&self, path: &str) -> Done<bool> {
        self.at(path)
            .map_or(Ok(false), |(folder, name)| disk::there(folder, name))
    }

    /// The bundle is there and has this hash. Err: that cannot be known. Ours of a link is there: the
    /// maker's one behind it counts.
    pub fn same(&self, path: &str, hash: &str, clock: Clock) -> Done<bool> {
        let Some((folder, name)) = self.at(path) else {
            return Ok(false);
        };
        if !self.is_staged(path)
            && let Some(same) = self.store.same_linked(name, hash, clock)?
        {
            return Ok(same);
        }
        disk::same_tree(folder, name, hash, clock)
    }

    /// Renames are on the disk before the state tells of them.
    pub fn sync(&self) -> Done {
        let mut all = [&self.vst3, &self.staged].into_iter().flatten();
        all.try_for_each(|folder| self.store.disk.sync(folder))
    }
}

impl Store {
    /// The folder that the plugin folder is in, and its name.
    fn vst3_way(&self) -> Done<(&Path, &OsStr)> {
        let path = &self.paths.vst3;
        let way = path.parent().zip(path.file_name());
        way.ok_or_else(|| Fault::Odd(format!("{} is not a folder", path.display())))
    }
}

impl Applied {
    /// Names of plugins that waited for a restart in `before` and are in place now.
    pub(super) fn set_newest(&mut self, before: &State, after: &State) {
        let waited = |p: &&super::state::Plugin| {
            p.phase == READY && {
                let mut old = before.plugins.iter();
                old.any(|q| q.id == p.id && q.phase != READY && q.phase != REMOVING)
            }
        };
        let now = after.plugins.iter().filter(waited);
        self.newest = now.map(|p| p.name.clone()).collect();
    }
}

#[cfg(test)]
pub(super) mod tests;
