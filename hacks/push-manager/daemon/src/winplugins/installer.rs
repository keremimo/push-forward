//! Runs a plugin's installer in Wine, silently, and collects what it added.

use super::run::{Runner, Wine};
use crate::files::place::{Folder, Kind, Owner, rename_new};
use crate::files::steps::Steps;
use crate::plugins::disk::{enter, fault, plain, there, top};
use crate::run::{RunError, Stop};
use rustix::fs::Stat;
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

pub const KIND: &str = "Push cannot run this kind of installer. Look for a .zip or .vst3 download.";
pub const WAITS: &str =
    "the installer did not finish. It may wait for a click, and Push cannot show its window";

const LIMIT: Duration = Duration::from_secs(180);
/// Copied from one installer.
const BYTES: u64 = 2 << 30;
const FILES: u32 = 20_000;
/// Folders inside each other.
const DEEP: usize = 60;
const BUFFER: usize = 256 << 10;

const INNO: &[u8] = b"Inno Setup Setup Data";
const NSIS: &[u8] = b"NullsoftInst";

/// So that it asks nothing. Err: no kind that we know.
pub fn arguments(exe: &Path) -> Result<&'static [&'static str], String> {
    let own = |e: std::io::Error| format!("{}: {e}", exe.display());
    // no link, and no pipe that holds us: user ableton can write there
    let (Some(folder), Some(name)) = (exe.parent(), exe.file_name()) else {
        return Err(KIND.into());
    };
    let mut file = plain(&top(folder)?, name)?;
    let (mut data, mut piece) = (Vec::new(), vec![0; BUFFER]);
    let (mut first, mut nsis) = (true, false);
    let has = |data: &[u8], text: &[u8]| data.windows(text.len()).any(|w| w == text);
    loop {
        let n = match file.read(&mut piece) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(own(e)),
        };
        if n == 0 {
            break;
        }
        data.extend(&piece[..n]);
        if std::mem::take(&mut first) && !data.starts_with(b"MZ") {
            return Err(KIND.into());
        }
        if has(&data, INNO) {
            return Ok(&["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"]);
        }
        nsis |= has(&data, NSIS);
        // a text can begin at the end of this piece
        data.drain(..data.len().saturating_sub(INNO.len()));
    }
    match nsis {
        true => Ok(&["/S"]),
        false => Err(KIND.into()),
    }
}

pub struct Install<'a> {
    pub runner: &'a dyn Runner,
    pub wine: Wine,
    /// Of the Windows drive, for a file that tells us the time of its disk.
    pub dir: &'a Folder,
    pub steps: &'a Steps,
    /// root
    pub owner: Owner,
    pub stop: &'a Stop,
}

/// What is new on the drive.
#[derive(Default)]
struct Found {
    /// Folder it is in, name.
    plugins: Vec<(Folder, OsString)>,
    /// Folder it is in, the names from drive_c, size.
    files: Vec<(Folder, Vec<OsString>, u64)>,
}

/// Seconds and nanoseconds.
type Time = (i64, i64);

/// The last change of the file or of its name: an installer can set the other times.
fn changed(s: &Stat) -> Time {
    (s.st_ctime, s.st_ctime_nsec as _)
}

impl Install<'_> {
    pub fn go(&self, exe: &Path, out: &Path) -> Result<(), String> {
        let arguments = arguments(exe)?;
        let since = self.now()?;
        let mut args = vec![exe.as_os_str()];
        args.extend(arguments.iter().map(OsStr::new));
        let ran = self.runner.run(&self.wine, LIMIT, true, &args, self.stop);
        let found = self.find(since);
        let done = match ran {
            Ok(_) => found
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|found| self.take(found, out)),
            Err(RunError::Stopped) => Err("stopped".into()),
            Err(RunError::Late(_)) => Err(WAITS.into()),
            Err(e) => Err(format!("the installer failed: {e}")),
        };
        // no plugin stays there: the next installer would bring it too
        for (folder, name) in found.iter().flat_map(|found| &found.plugins) {
            if there(folder, name) == Ok(true) {
                let _ = folder.remove_tree(name);
            }
        }
        done
    }

    /// As the disk counts it.
    fn now(&self) -> Result<Time, String> {
        let name = crate::files::place::temporary();
        let own = |e| String::from(fault(&name, e));
        self.dir.new_file(&name).map_err(own)?;
        let s = self.dir.look(&name).map_err(own);
        let _ = self.dir.unlink(&name);
        let s = s?;
        Ok(changed(&s))
    }

    fn find(&self, since: Time) -> Result<Found, String> {
        let mut found = Found::default();
        // user ableton can put a link there, and we are root
        let drive = enter(&top(&self.wine.prefix)?, "drive_c")?;
        self.look(&drive, &mut Vec::new(), since, &mut found)?;
        Ok(found)
    }

    /// Goes through no link: a program of the installer can have made one to anywhere.
    fn look(
        &self,
        folder: &Folder,
        at: &mut Vec<OsString>,
        since: Time,
        found: &mut Found,
    ) -> Result<(), String> {
        if at.len() > DEEP {
            return Err("the installer made too many folders inside each other".into());
        }
        // in order: "Program Files" comes before "Program Files (x86)", so 64 bits before 32
        let names = folder.names().map_err(|e| e.to_string())?;
        for (name, kind) in names {
            let again = || folder.again().map_err(|e| e.to_string());
            if !matches!(kind, Kind::File | Kind::Folder) {
                continue;
            }
            if is_plugin(&name) {
                if is_new(folder, &name, since, 0)? {
                    found.plugins.push((again()?, name));
                }
                continue;
            }
            at.push(name);
            let name = &at[at.len() - 1];
            if kind == Kind::Folder {
                if !skipped(at) {
                    match folder.open(name) {
                        Ok(next) => self.look(&next, at, since, found)?,
                        Err(Errno::NOENT) => {}
                        Err(e) => return Err(fault(name, e).into()),
                    }
                }
            } else if at.len() > 1 && matches!(&*lower(&at[0]), "programdata" | "users") {
                let s = folder
                    .look(name)
                    .map_err(|e| String::from(fault(name, e)))?;
                if changed(&s) >= since {
                    found.files.push((again()?, at.clone(), s.st_size as u64));
                }
            }
            at.pop();
        }
        Ok(())
    }

    fn take(&self, found: &Found, out: &Path) -> Result<(), String> {
        let bytes: u64 = found.files.iter().map(|(_, _, size)| size).sum();
        if bytes > BYTES || found.files.len() > FILES as usize {
            return Err("the installer brings more than 2 GB or 20,000 files of data".into());
        }
        let vst3 = self.folder(out, &["vst3".into()])?;
        for (folder, name) in &found.plugins {
            match rename_new(folder, name, &vst3, name) {
                // the same for 32 bits
                Ok(()) | Err(Errno::EXIST) => {}
                Err(e) => return Err(fault(name, e).into()),
            }
        }
        let batch = self.steps.batch();
        for (folder, path, _) in &found.files {
            if self.stop.stopped() {
                return Err("stopped".into());
            }
            let Some((name, parents)) = path.split_last() else {
                continue;
            };
            let own = |e| String::from(fault(name, e));
            let from = folder.plain(name).map_err(|e| e.text)?;
            let to = [&["files".into()], parents].concat();
            let to = self.folder(out, &to)?.new_file(name).map_err(own)?;
            let room = self.steps.one_more(name, &to);
            room.map_err(|e| e.text)?;
            // it can grow: not above the limit
            let copied = self.steps.copy(&batch, name, &from, &to, BYTES);
            copied.map_err(|e| e.text)?;
            let whole = self.steps.whole(&batch, name, &to);
            whole.map_err(|e| e.text)?;
            self.owner.give(&to, 0o644);
        }
        // no sync: all of `out` is for the job that asked, a cut ends it too
        batch.good_if_big().map_err(|e| e.text)
    }

    fn folder(&self, out: &Path, names: &[OsString]) -> Result<Folder, String> {
        let (Some(job), Some(name)) = (out.parent(), out.file_name()) else {
            return Err(format!("{} is not a folder", out.display()));
        };
        let mut at = enter(&top(job)?, name)?;
        for name in names {
            at = match at.make_hidden(name, 0o755, self.owner) {
                Ok(new) => new,
                Err(Errno::EXIST) => enter(&at, name)?,
                Err(e) => return Err(fault(name, e).into()),
            };
        }
        Ok(at)
    }
}

fn lower(name: &OsStr) -> String {
    name.to_string_lossy().to_ascii_lowercase()
}

fn is_plugin(name: &OsStr) -> bool {
    let name = lower(name);
    name.len() > 5 && name.ends_with(".vst3")
}

/// Wine's own files, and what installers leave in their work folder.
fn skipped(path: &[OsString]) -> bool {
    let path: Vec<_> = path.iter().map(|name| lower(name)).collect();
    let path: Vec<_> = path.iter().map(String::as_str).collect();
    matches!(
        path[..],
        ["windows"] | ["users", _, "temp"] | ["users", _, "appdata", "local", "temp"]
    )
}

/// It, or something in it. A file that is unpacked keeps an old time of its data, so the other one counts.
fn is_new(folder: &Folder, name: &OsStr, since: Time, deep: usize) -> Result<bool, String> {
    let own = |e| String::from(fault(name, e));
    let s = folder.look(name).map_err(own)?;
    if changed(&s) >= since {
        return Ok(true);
    }
    if crate::files::place::kind(&s) != Kind::Folder || deep > DEEP {
        return Ok(false);
    }
    let next = folder.open(name).map_err(own)?;
    for (name, _) in next.names().map_err(own)? {
        if is_new(&next, &name, since, deep + 1)? {
            return Ok(true);
        }
    }
    Ok(false)
}
