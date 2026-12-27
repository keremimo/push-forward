//! The programs of a window, in plugin-window/ beside our folder: Xvnc from its maker, fetched on
//! first use, and our own, built into us.

use super::super::disk::{Done, enter, fault, read, there, top};
use super::super::fetch::{Wanted, fetch};
use super::super::store::Store;
use super::run::Report;
use crate::files::place::Folder;
use crate::https::advice;
use crate::link::Link;
use crate::run::Stop;
use flate2::read::GzDecoder;
use std::ffi::OsStr;
use std::fs::{File, Permissions};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// TigerVNC's own build for Linux. GPL 2: a program of its own, never part of ours.
const XVNC: Wanted = Wanted {
    url: "https://sourceforge.net/projects/tigervnc/files/stable/1.16.2/tigervnc-1.16.2.x86_64.tar.gz/download",
    sha256: "5b70c84baefc09a030cfc78315c34ccb55b2a0dde4092b7da67a1962c5f0dea6",
    size: 15_042_988,
};
/// Path in the archive, name here.
const FILES: [(&str, &str); 3] = [
    ("tigervnc-1.16.2.x86_64/usr/bin/Xvnc", "Xvnc"),
    (
        "tigervnc-1.16.2.x86_64/usr/lib64/swrast_dri.so",
        "swrast_dri.so",
    ),
    (
        "tigervnc-1.16.2.x86_64/usr/share/doc/tigervnc/LICENCE.TXT",
        "LICENCE.TXT",
    ),
];
const FOLDER: &str = "xvnc-1.16.2";
/// Where Linux programs look for their loader, and where the Push has it. Same length.
const LOADER: &[u8] = b"/lib64/ld-linux-x86-64.so.2\0";
const OUR_LOADER: &[u8] = b"/lib/ld-linux-x86-64.so.2\0\0\0";
/// Of one file in the archive.
const MOST: u64 = 64 << 20;

const PROGRAM: &str = "plugin-window";
static OURS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/plugin-window"));

pub struct Programs {
    /// Xvnc, swrast_dri.so. lib/ in it: libraries that this Push lacks, put there by hand.
    pub xvnc: PathBuf,
    pub ours: PathBuf,
    /// The folder of both.
    pub home: PathBuf,
}

/// Fetches what is not there.
pub fn ready(store: &Store, link: &Link, stop: &Stop, report: &Report) -> Result<Programs, String> {
    if OURS.is_empty() {
        return Err("This build of Push Manager cannot open windows.".into());
    }
    let parent = store.paths.dir.parent().ok_or("no folder")?;
    let home = parent.join("plugin-window");
    let folder = store.disk.make(&top(parent)?, "plugin-window")?;
    let run = |name: &OsStr, folder: &Folder| -> Done { mode(folder, name, 0o755) };
    if !there(&folder, FOLDER)? {
        let cannot = |e: String| match stop.stopped() {
            true => String::new(),
            false => format!(
                "The screen program could not be fetched: {e}.{}",
                advice(&e)
            ),
        };
        get(store, link, stop, report, &folder).map_err(cannot)?;
    }
    if !read(&folder, PROGRAM.as_ref()).is_ok_and(|now| now == OURS) {
        store.disk.write(&folder, PROGRAM, OURS)?;
    }
    run(PROGRAM.as_ref(), &folder)?;
    Ok(Programs {
        xvnc: home.join(FOLDER),
        ours: home.join(PROGRAM),
        home,
    })
}

fn mode(folder: &Folder, name: &OsStr, mode: u32) -> Done {
    let file = folder.plain(name)?;
    let set = file.set_permissions(Permissions::from_mode(mode));
    set.map_err(|e| super::super::disk::Fault::Failed(e.to_string()))
}

fn get(
    store: &Store,
    link: &Link,
    stop: &Stop,
    report: &Report,
    folder: &Folder,
) -> Result<(), String> {
    let (archive, new) = (OsStr::new("download.tmp"), OsStr::new("new.tmp"));
    for left in [archive, new] {
        store.disk.remove_tree(folder, left)?; // of a cut before
    }
    let step = "Fetching the screen program (only the first time)";
    report(step, 0, XVNC.size);
    let done = (|| {
        let told = |done| report(step, done, XVNC.size);
        fetch(
            (link, stop),
            store.disk.steps(),
            XVNC,
            folder,
            archive,
            told,
        )?;
        report("Unpacking the screen program", 0, 0);
        let to = store.disk.make_new(folder, new)?;
        let from = folder.plain(archive).map_err(|e| e.text)?;
        unpack(from, |name, data| {
            store.disk.write(&to, name, data)?;
            Ok(mode(
                &to,
                name.as_ref(),
                if name == "Xvnc" { 0o755 } else { 0o644 },
            )?)
        })?;
        drop(enter(folder, new)?);
        store.disk.rename(folder, new, folder, FOLDER)?;
        Ok(store.disk.sync(folder)?)
    })();
    let _ = folder.unlink(archive).map_err(|e| fault(archive, e));
    if done.is_err() {
        let _ = store.disk.remove_tree(folder, new);
    }
    done
}

/// Only the files that we know. The archive is the one we tested, by its hash.
fn unpack(
    archive: File,
    mut put: impl FnMut(&str, &[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let mut archive = tar::Archive::new(GzDecoder::new(archive));
    let mut left = FILES.to_vec();
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let Some(i) = left.iter().position(|(from, _)| Path::new(from) == path) else {
            continue;
        };
        let (_, name) = left.remove(i);
        let mut data = Vec::new();
        let size = entry.by_ref().take(MOST).read_to_end(&mut data);
        size.map_err(|e| e.to_string())?;
        loader(&mut data);
        put(name, &data)?;
        if left.is_empty() {
            return Ok(());
        }
    }
    Err(format!("{} is not in the archive", left[0].0))
}

/// In the head of a program. A library has none.
pub(crate) fn loader(data: &mut [u8]) {
    let head = data.len().min(4096);
    let at = data[..head].windows(LOADER.len()).position(|w| w == LOADER);
    if let Some(at) = at {
        data[at..at + LOADER.len()].copy_from_slice(OUR_LOADER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gets_the_loader_of_the_push() {
        let mut data = [b"\x7fELF..", LOADER, b"rest"].concat();
        loader(&mut data);
        assert_eq!(data, [b"\x7fELF..", OUR_LOADER, b"rest"].concat());
        let mut other = b"/lib64/other".to_vec();
        loader(&mut other);
        assert_eq!(other, b"/lib64/other");
    }
}
