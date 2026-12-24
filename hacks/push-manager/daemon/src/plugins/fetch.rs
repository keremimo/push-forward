//! Downloads. Go gets the bytes, we decide what is good.

use super::disk::{Done, Fault, fault, hex};
use super::helper::Source;
use super::job::Work;
use crate::files::place::Folder;
use crate::files::steps::Steps;
use crate::run::Stop;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::Permissions;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

const BUFFER: usize = 256 << 10;
/// Between two reports.
const REPORT: Duration = Duration::from_millis(250);

/// One file on the net, exactly this one.
#[derive(Clone, Copy)]
pub struct Wanted<'a> {
    pub url: &'a str,
    pub sha256: &'a str,
    pub size: u64,
}

impl Work<'_> {
    /// Into the new file `name`. A bad one does not stay. Errors are half sentences, for after a colon.
    /// `told` gets the bytes so far, not often.
    pub fn fetch(
        &self,
        what: Wanted,
        folder: &Folder,
        name: &OsStr,
        told: impl FnMut(u64),
    ) -> Result<(), String> {
        let from = (&*self.tools.source, &self.job.stop);
        fetch(from, self.store.disk.steps(), what, folder, name, told)
    }
}

/// The same without a job.
pub fn fetch(
    (source, stop): (&dyn Source, &Stop),
    steps: &Steps,
    what: Wanted,
    folder: &Folder,
    name: &OsStr,
    told: impl FnMut(u64),
) -> Result<(), String> {
    let source = source.open(what.url, what.size, stop);
    let source = source.map_err(|e| e.to_string())?;
    let batch = steps.batch();
    let file = folder.new_file(name).map_err(|e| fault(name, e))?;
    let done: Done = (|| {
        steps.one_more(name, &file)?;
        let sum = pour(source, what.size, told, |piece| {
            Ok(steps.write(&batch, name, &file, piece)?)
        })?;
        if sum != what.sha256 {
            let why = "the file is not the one we tested (wrong SHA-256)";
            return Err(Fault::Failed(why.into()));
        }
        let mode = file.set_permissions(Permissions::from_mode(0o644)); // the helper reads it
        mode.map_err(|e| Fault::Failed(e.to_string()))?;
        steps.whole(&batch, name, &file)?;
        Ok(batch.good_if_big()?)
    })();
    if done.is_err() {
        let _ = folder.unlink(name);
        batch.forget();
    }
    Ok(done?)
}

/// Reads exactly `size` bytes. Gives their hash.
fn pour(
    mut from: impl Read,
    size: u64,
    mut told: impl FnMut(u64),
    mut write: impl FnMut(&[u8]) -> Done,
) -> Done<String> {
    let (mut sum, mut buffer) = (Sha256::new(), vec![0; BUFFER]);
    let (mut done, mut last) = (0, Instant::now());
    loop {
        let n = match from.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(Fault::Failed(e.to_string())),
        };
        done += n as u64;
        if done > size {
            let why = format!("the file changed: it has more than {size} bytes");
            return Err(Fault::Failed(why));
        }
        if n == 0 {
            break;
        }
        write(&buffer[..n])?;
        sum.update(&buffer[..n]);
        if last.elapsed() >= REPORT {
            last = Instant::now();
            told(done);
        }
    }
    if done < size {
        let why = format!("the download ended early, at {done} of {size} bytes");
        return Err(Fault::Failed(why));
    }
    Ok(hex(sum))
}

#[cfg(test)]
mod tests;
