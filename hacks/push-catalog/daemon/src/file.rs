//! Files that user ableton or an archive can put there: also a pipe, a link to a device, a very
//! big one. None of them may stop or fill this program, it is root and has the lock.

use rustix::fs::OFlags;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn plain(is: fs::Metadata) -> io::Result<()> {
    is.is_file()
        .then_some(())
        .ok_or_else(|| io::Error::other("no plain file"))
}

/// Only a plain file, or a link to one.
pub fn open(path: &Path) -> io::Result<File> {
    plain(fs::metadata(path)?)?; // first: to open some devices does something
    open_now(path)
}

/// Something else can be there by now: does not wait for the other end of a pipe, looks again.
fn open_now(path: &Path) -> io::Result<File> {
    let file = with(path, OFlags::NONBLOCK)?;
    plain(file.metadata()?)?;
    Ok(file)
}

fn with(path: &Path, flags: OFlags) -> io::Result<File> {
    let mut open = OpenOptions::new();
    open.read(true).custom_flags(flags.bits() as i32).open(path)
}

/// All of it. Err: more than the limit.
pub fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    open(path)?.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::Error::other("too big"));
    }
    Ok(data)
}

/// A folder, not through a link in its place.
pub fn open_folder(path: &Path) -> io::Result<File> {
    with(path, OFlags::DIRECTORY | OFlags::NOFOLLOW)
}

/// Stays free on a disk, for Live and all else.
#[derive(Clone, Copy, Default)]
pub struct Reserve {
    pub bytes: u64,
    pub files: u64,
}

impl Reserve {
    /// Ok: there is space for this much more on the disk of `on`.
    pub fn allows(self, on: &File, more: u64) -> io::Result<()> {
        let disk = rustix::fs::fstatvfs(on)?;
        let free = disk.f_bavail.saturating_mul(disk.f_frsize);
        let need = self.bytes.saturating_add(more);
        if free < need {
            let [need, free] = [need.div_ceil(1 << 20), free >> 20];
            let why = format!("not enough space: {need} MiB must be free, {free} MiB are");
            return Err(io::Error::other(why));
        }
        // some disks do not count files: 0 in all
        if disk.f_files > 0 && disk.f_favail < self.files {
            let (need, free) = (self.files, disk.f_favail);
            let why = format!("not enough space: {need} more files must be possible, {free} are");
            return Err(io::Error::other(why));
        }
        Ok(())
    }
}

/// Between two changes. Tests: the n-th one ends the program, as a power cut.
pub fn cut_here() {
    #[cfg(test)]
    tests::cut_here();
}

/// All that was written on the disk of this file or folder is on it.
pub fn sync_disk(on: impl AsFd) -> io::Result<()> {
    cut_here();
    #[cfg(test)]
    tests::seen(true)?;
    #[cfg(target_os = "linux")]
    rustix::fs::syncfs(on)?;
    #[cfg(not(target_os = "linux"))]
    rustix::fs::fsync(on)?; // tests on a Mac
    Ok(())
}

/// An open folder, or the whole disk that it is on.
pub fn sync_open(folder: &OwnedFd, whole: bool) -> io::Result<()> {
    if whole {
        return sync_disk(folder);
    }
    cut_here();
    #[cfg(test)]
    tests::seen(false)?;
    Ok(rustix::fs::fsync(folder)?)
}

/// What was made, renamed or deleted in it is on disk.
pub fn sync_folder(path: &Path) -> io::Result<()> {
    cut_here();
    #[cfg(test)]
    {
        SYNCED.lock().unwrap().push(path.into());
        tests::seen(false)?;
    }
    with(path, OFlags::DIRECTORY)?.sync_all()
}

#[cfg(test)]
static SYNCED: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::lock::tests::{Folder, pipe, soon};
    use rustix::process::{Signal, getpid, kill_process};
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Folders below this one that were synced since the last call.
    pub fn synced(below: &Path) -> BTreeSet<PathBuf> {
        let mut all = SYNCED.lock().unwrap();
        all.extract_if(.., |p| p.starts_with(below)).collect()
    }

    thread_local! {
        static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
    }
    type Watch = Box<dyn FnMut(bool) -> io::Result<()>>;

    /// Called before each sync of this thread. true: of a whole disk. Err: the sync fails.
    pub fn watch(with: Option<Watch>) {
        WATCH.set(with);
    }

    pub fn seen(whole: bool) -> io::Result<()> {
        WATCH.with_borrow_mut(|w| w.as_mut().map_or(Ok(()), |w| w(whole)))
    }

    pub fn cut_here() {
        static COME: AtomicUsize = AtomicUsize::new(1);
        let Ok(at) = std::env::var("TEST_CUT") else {
            return;
        };
        if COME.fetch_add(1, Ordering::Relaxed).to_string() == at {
            let _ = kill_process(getpid(), Signal::KILL);
        }
    }

    #[test]
    fn only_a_plain_file_is_opened() {
        let t = Folder::new();
        let (file, link, fifo) = (t.0.join("file"), t.0.join("link"), t.0.join("fifo"));
        fs::write(&file, "text").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        pipe(&fifo);
        assert_eq!(read(&file, 4).unwrap(), b"text");
        assert_eq!(read(&link, 4).unwrap(), b"text");
        assert_eq!(read(&file, 3).unwrap_err().to_string(), "too big");
        for bad in [&t.0, &fifo, Path::new("/dev/zero"), &t.0.join("gone")] {
            let bad = bad.to_path_buf();
            soon(move || assert!(read(&bad, 9).is_err(), "{bad:?}"));
        }
        // swapped after the first look
        soon(move || assert!(open_now(&fifo).is_err()));
        assert!(open_now(Path::new("/dev/null")).is_err());
    }

    #[test]
    fn a_folder_is_opened_a_link_to_one_is_not() {
        let t = Folder::new();
        let link = t.0.join("link");
        std::os::unix::fs::symlink(&t.0, &link).unwrap();
        sync_disk(open_folder(&t.0).unwrap()).unwrap();
        assert!(open_folder(&link).is_err());
        fs::write(t.0.join("file"), "").unwrap();
        assert!(open_folder(&t.0.join("file")).is_err());
    }

    #[test]
    fn a_folder_is_synced_and_nothing_else() {
        let t = Folder::new();
        sync_folder(&t.0).unwrap();
        let fifo = t.0.join("fifo");
        pipe(&fifo);
        soon(move || assert!(sync_folder(&fifo).is_err()));
    }
}
