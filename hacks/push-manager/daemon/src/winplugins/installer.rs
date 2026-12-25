//! Runs a plugin's installer in Wine, silently or on a screen for the user, and collects what it added.

use super::run::{DESKTOP, Own, Runner, Screen, Wine};
use super::{Brought, Trouble, Wish};
use crate::files::place::{Folder, Kind, Owner, rename_new};
use crate::files::steps::Steps;
use crate::plugins::disk::{enter, fault, plain, there, top};
use crate::run::{RunError, Stop};
use rustix::fs::Stat;
#[cfg(not(test))]
use rustix::fs::statvfs;
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

pub const KIND: &str = "this is no program for Windows";
/// Why the user has to see it.
pub const WAITS: &str = "it did not finish by itself";
pub const UNKNOWN: &str = "it cannot run by itself";
pub const NOTHING: &str = "by itself it brought no VST3 plugin";

const LIMIT: Duration = Duration::from_secs(180);
/// While the user clicks: the window has its own limits.
const LONG: Duration = Duration::from_secs(24 * 3600);
/// To start Wine's server.
const START: Duration = Duration::from_secs(60);
/// While an installer runs, so much stays free on the disk for Live.
const FREE: u64 = 1536 << 20;
pub const FULL: &str = "There is less than 1.5 GB free on the Push, so the installer was ended.";
/// The page shows it larger, each point as some whole ones.
pub const DESKTOP_SIZE: (u16, u16) = (1024, 768);
/// Of a library that we look into, and how many we look into.
const LIBRARY: u64 = 256 << 20;
const LIBRARIES: usize = 200;
/// Copied from one installer.
const BYTES: u64 = 2 << 30;
const FILES: u32 = 20_000;
/// Folders inside each other.
const DEEP: usize = 60;
const BUFFER: usize = 256 << 10;

const INNO: &[u8] = b"Inno Setup Setup Data";
const NSIS: &[u8] = b"NullsoftInst";

/// A package of Windows.
const MSI: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
/// Presets that the helper reads (`formats.py`). Only these are copied: a synth brings thousands of samples.
const PRESETS: [&str; 6] = [
    ".vstpreset",
    ".vpreset",
    ".vital",
    ".vitalbank",
    ".fxp",
    ".h2p",
];
/// Each VST2 plugin has a function with this name.
const VST2: &[u8] = b"VSTPluginMain";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// With these it asks nothing.
    Silent(&'static [&'static str]),
    Msi,
    Unknown,
}

pub fn how(exe: &Path) -> Result<How, String> {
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
            return match data.starts_with(MSI) {
                true => Ok(How::Msi),
                false => Err(KIND.into()),
            };
        }
        if has(&data, INNO) {
            let silent = &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"];
            return Ok(How::Silent(silent));
        }
        nsis |= has(&data, NSIS);
        // a text can begin at the end of this piece
        data.drain(..data.len().saturating_sub(INNO.len()));
    }
    match (first, nsis) {
        (true, _) => Err(KIND.into()), // empty
        (_, true) => Ok(How::Silent(&["/S"])),
        _ => Ok(How::Unknown),
    }
}

/// `path`: on the same disk.
pub fn is_full(path: &Path) -> bool {
    #[cfg(test)]
    let free = Some(crate::plugins::disk::cut::free()).filter(|_| path.exists());
    #[cfg(not(test))]
    let free = statvfs(path).ok().map(|s| s.f_bavail * s.f_frsize);
    free.is_some_and(|free| free < FREE)
}

/// As Windows sees it.
pub fn windows_path(path: &Path) -> OsString {
    let mut all = OsString::from("Z:");
    all.push(path.to_string_lossy().replace('/', "\\"));
    all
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
    /// Presets: the names from drive_c, size. No open folder for each: there can be more than a program
    /// may have open.
    files: Vec<(Vec<OsString>, u64)>,
    /// Other plugins, for the user.
    others: Vec<String>,
    /// That we looked into.
    libraries: usize,
}

/// Seconds and nanoseconds.
type Time = (i64, i64);

/// The last change of the file or of its name: an installer can set the other times.
fn changed(s: &Stat) -> Time {
    (s.st_ctime, s.st_ctime_nsec as _)
}

impl Install<'_> {
    pub fn go(&self, exe: &Path, out: &Path) -> Result<Brought, Trouble> {
        let path = windows_path(exe);
        let args: Vec<&OsStr> = match how(exe)? {
            How::Silent(more) => {
                let more = more.iter().map(OsStr::new);
                std::iter::once(exe.as_os_str()).chain(more).collect()
            }
            How::Msi => ["msiexec", "/i"]
                .map(OsStr::new)
                .into_iter()
                .chain([&*path, "/qn".as_ref(), "/norestart".as_ref()])
                .collect(),
            How::Unknown => return Err(Trouble::Asks(UNKNOWN.into(), Vec::new())),
        };
        let since = self.now()?;
        let (runner, wine) = (self.runner, &self.wine);
        let ran = runner.run(wine, LIMIT, Screen::Push, &args, self.stop);
        let stopped = matches!(ran, Err(RunError::Stopped));
        self.collect(since, out, stopped, self.stop, |found| match ran {
            Ok(_) => match found {
                Err(e) => Err(e.clone().into()), // not "it brought nothing"
                Ok(found) if found.plugins.is_empty() => {
                    Err(Trouble::Asks(NOTHING.into(), found.others.clone()))
                }
                Ok(_) => Ok(()),
            },
            Err(RunError::Stopped) => Err(Trouble::Failed("stopped".into())),
            Err(RunError::Late(_)) => Err(Trouble::Asks(WAITS.into(), Vec::new())),
            Err(e) => {
                let why = format!("by itself it failed: {e}");
                Err(Trouble::Asks(why, Vec::new()))
            }
        })
    }

    /// `self.stop` ends it. `wish` says after that if the user is done with it.
    pub fn show(
        &self,
        exe: &Path,
        out: &Path,
        on: &Own,
        wish: &(dyn Fn() -> Wish + Sync),
    ) -> Result<Brought, String> {
        let path = windows_path(exe);
        let (width, height) = DESKTOP_SIZE;
        let desktop = format!("/desktop={DESKTOP},{width}x{height}");
        let mut args: Vec<&OsStr> = vec!["explorer".as_ref(), desktop.as_ref()];
        if how(exe)? == How::Msi {
            args.extend(["msiexec", "/i"].map(OsStr::new));
        }
        args.push(&path);
        let since = self.now()?;
        let (runner, wine) = (self.runner, &self.wine);
        // the first program starts the server, and plugins in Live use its screen after that: never the
        // one of this window, which goes away
        let ver = ["cmd", "/c", "ver"].map(OsStr::new);
        let ran = runner
            .run(wine, START, Screen::Push, &ver, self.stop)
            .and_then(|_| runner.run(wine, LONG, Screen::Own(on), &args, self.stop));
        // its own word on how it went is not better than what we find
        let cancelled = wish() == Wish::Cancel;
        self.collect(since, out, cancelled, &Stop::default(), |_| match ran {
            _ if cancelled => Err("stopped".to_string()),
            Err(RunError::Start(e)) => Err(format!("Wine does not start: {e}")),
            _ => Ok(()),
        })
    }

    /// What is new goes to `out` if `good` says so. `cancelled`: nobody wants to know what else is there.
    fn collect<E: From<String>>(
        &self,
        since: Time,
        out: &Path,
        cancelled: bool,
        stop: &Stop,
        good: impl FnOnce(Result<&Found, &String>) -> Result<(), E>,
    ) -> Result<Brought, E> {
        let found = self.find(since, !cancelled);
        let done = good(found.as_ref()).and_then(|()| {
            let found = found.as_ref().map_err(Clone::clone)?;
            self.take(found, out, stop)?;
            Ok(Brought {
                others: match found.plugins.is_empty() {
                    true => found.others.clone(),
                    false => Vec::new(),
                },
            })
        });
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

    fn find(&self, since: Time, others: bool) -> Result<Found, String> {
        let mut found = Found {
            libraries: if others { 0 } else { LIBRARIES },
            ..Found::default()
        };
        self.look(&self.drive()?, &mut Vec::new(), since, &mut found)?;
        Ok(found)
    }

    /// User ableton can put a link there, and we are root.
    fn drive(&self) -> Result<Folder, String> {
        Ok(enter(&top(&self.wine.prefix)?, "drive_c")?)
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
            if let Some(what) = other_plugin(&name) {
                if found.others.len() < 20 && is_new(folder, &name, since, 0)? {
                    found.others.push(what);
                }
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
            } else if lower(name).ends_with(".dll") && found.libraries < LIBRARIES {
                let s = folder
                    .look(name)
                    .map_err(|e| String::from(fault(name, e)))?;
                if changed(&s) >= since && s.st_size as u64 <= LIBRARY {
                    found.libraries += 1;
                    if is_vst2(folder, name) && found.others.len() < 20 {
                        let name = Path::new(name).file_stem().unwrap_or_default();
                        found
                            .others
                            .push(format!("the VST2 plugin {}", name.display()));
                    }
                }
            } else if at.len() > 1
                && matches!(&*lower(&at[0]), "programdata" | "users")
                && is_preset(name)
            {
                let s = folder
                    .look(name)
                    .map_err(|e| String::from(fault(name, e)))?;
                if changed(&s) >= since {
                    found.files.push((at.clone(), s.st_size as u64));
                }
            }
            at.pop();
        }
        Ok(())
    }

    fn take(&self, found: &Found, out: &Path, stop: &Stop) -> Result<(), String> {
        let bytes: u64 = found.files.iter().map(|(_, size)| size).sum();
        if bytes > BYTES || found.files.len() > FILES as usize {
            return Err("the installer brings more than 2 GB or 20,000 files of presets".into());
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
        let drive = self.drive()?;
        for (path, _) in &found.files {
            if stop.stopped() {
                return Err("stopped".into());
            }
            let Some((name, parents)) = path.split_last() else {
                continue;
            };
            let own = |e| String::from(fault(name, e));
            let mut folder = drive.again().map_err(own)?;
            for parent in parents {
                folder = enter(&folder, parent)?;
            }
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

fn is_preset(name: &OsStr) -> bool {
    let name = lower(name);
    PRESETS.iter().any(|end| name.ends_with(end))
}

/// Of a kind that Push cannot have, by its name.
fn other_plugin(name: &OsStr) -> Option<String> {
    let low = lower(name);
    let kinds = [(".aaxplugin", "AAX"), (".clap", "CLAP")];
    let (end, kind) = kinds
        .into_iter()
        .find(|(end, _)| low.len() > end.len() && low.ends_with(end))?;
    let name = name.to_string_lossy();
    let name = name.get(..name.len() - end.len()).unwrap_or(&name);
    Some(format!("the {kind} plugin {name}"))
}

fn is_vst2(folder: &Folder, name: &OsStr) -> bool {
    let Ok(file) = plain(folder, name) else {
        return false;
    };
    let (mut file, mut piece) = (file.take(LIBRARY), vec![0; BUFFER]);
    let mut data: Vec<u8> = Vec::new();
    loop {
        match file.read(&mut piece) {
            Ok(0) => return false,
            Ok(n) => data.extend(&piece[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
        if data.windows(VST2.len()).any(|w| w == VST2) {
            return true;
        }
        // the name can begin at the end of this piece
        data.drain(..data.len().saturating_sub(VST2.len()));
    }
}

/// Wine's own files, and what installers leave in their work folder.
pub(super) fn skipped(path: &[OsString]) -> bool {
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
