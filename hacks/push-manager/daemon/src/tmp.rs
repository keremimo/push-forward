//! our folder for temporary files, files-tmp beside hack.json. only one Rust part has it.

use crate::log;
use rustix::fs::{OFlags, fchown};
use rustix::process::{getegid, geteuid};
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

const NAME: &str = "files-tmp";

/// Makes the folder if needed, puts its owner and mode right, and waits for the Rust part
/// before us. Lock is gone with the file. ResourceBusy: it still runs, see `web::exit`.
/// Second: names that the one before left there.
pub fn take(config_dir: &Path, wait: Duration) -> io::Result<(File, Vec<OsString>)> {
    let path = config_dir.join(NAME);
    let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()));
    match DirBuilder::new().mode(0o700).create(&path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(named(e)),
        _ => {}
    }
    let mut open = OpenOptions::new();
    open.read(true)
        .custom_flags((OFlags::DIRECTORY | OFlags::NOFOLLOW).bits() as i32);
    let folder = open.open(&path).map_err(named)?;
    // folder above can belong to user ableton, who could make this one first. or a backup came back
    // with other rights. owner first: then nobody else can take the mode back
    let (user, group) = (geteuid(), getegid());
    let found = folder.metadata().map_err(named)?;
    if (found.uid(), found.gid()) != (user.as_raw(), group.as_raw()) {
        fchown(&folder, Some(user), Some(group)).map_err(|e| named(e.into()))?;
    }
    folder
        .set_permissions(Permissions::from_mode(0o700))
        .map_err(named)?;
    let start = Instant::now();
    loop {
        match folder.try_lock() {
            Ok(()) => {
                let old = fs::read_dir(inside(&folder)).map_err(named)?;
                let old = old.flatten().map(|e| e.file_name()).collect();
                return Ok((folder, old));
            }
            Err(TryLockError::Error(e)) if e.kind() != ErrorKind::Interrupted => {
                return Err(named(e));
            }
            Err(_) if start.elapsed() >= wait => {
                let why = "the Rust part before this one still runs";
                return Err(named(io::Error::new(ErrorKind::ResourceBusy, why)));
            }
            Err(_) => sleep(Duration::from_millis(20)),
        }
    }
}

/// Links in it go, never their targets.
pub fn remove(folder: &File, names: Vec<OsString>) {
    for name in names {
        let path = inside(folder).join(&name);
        let is_dir = fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
        let gone = if is_dir {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if let Err(e) = gone {
            log::line(&format!("{NAME}/{}: {e}", name.display()));
        }
    }
}

/// The opened folder as a path: nobody can put another one there.
fn inside(folder: &File) -> PathBuf {
    format!("/proc/self/fd/{}", folder.as_raw_fd()).into()
}
