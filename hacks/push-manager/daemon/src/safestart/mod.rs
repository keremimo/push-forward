//! Is Push Hack's screen on, why not, and off and on around a system update. The one that decides at
//! each start of the Push app is hacks/push-display/start-guard; it and guard-watch write most of the
//! files read here. Nothing here restarts anything.

pub mod hook;
mod http;
pub mod offer;

pub use http::{Changes, routes};

use crate::brand::NAME;
use crate::log;
use crate::run::how;
use crate::short::{output, start};
pub use hook::{Hook, hook_in};
use rustix::fs::{AtFlags, Mode, OFlags, fchmod, fsync, open, openat, renameat, statat, unlinkat};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

const UPDATE: &str = "update";
const CRASHES: &str = "crashes";
const VERSION: &str = "version";
/// guard-watch missing or broken
const WATCHER: &str = "watcher";
/// start-guard missing
const GUARD: &str = "guard";
/// Prepare or the way back did not end: hacks may be off. Also the name of the note that says so. There
/// while prepared too.
const SUSPENDED: &str = "suspended";
/// The guard could not write its answer, so no hook.
const STATE: &str = "state";

/// Of the screen hook. Pages have the texts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// What the Push app has now.
    pub screen: bool,
    /// Why the next start leaves it out, or else why it is off now. "": nothing to tell. A word from
    /// above, or one of a newer guard.
    pub reason: String,
    /// What the next start will do.
    pub next: bool,
    pub os: String,
    /// Put in at the last Restart Live.
    pub newest: Vec<String>,
    /// Some or all hacks can be off.
    pub hacks_off: bool,
    /// Push Manager runs its web page only.
    pub quiet: bool,
    /// May the user start the system update? "": not prepared. Only "ready" is a yes. "restart": the
    /// power cycle has not come yet. "starting": it came, no Push3 yet, the next one can still have the
    /// hook. "unchecked": Push3 cannot be read.
    pub prepared: &'static str,
    /// What we know of a system update: "", or a word of offer.rs.
    pub offer: &'static str,
}

impl State {
    pub fn json(&self) -> Value {
        let word = |on| if on { "on" } else { "off" };
        json!({
            "screen": word(self.screen),
            "reason": self.reason,
            "next": word(self.next),
            "os": self.os,
            "newest_plugins": self.newest,
            "hacks_off": self.hacks_off,
            "quiet": self.quiet,
            "prepared": self.prepared,
            "offer": self.offer,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// An install from before the guard, or half of one.
    NoGuard,
    /// install.sh cannot help: it leaves the line out on such a Push. The Push app that runs can still
    /// have an old hook.
    NoTimeout,
    /// Not now, try again. push-catalog has changed nothing.
    Busy(String),
    Other(String),
}

impl Trouble {
    pub fn text(&self) -> &str {
        match self {
            Trouble::NoGuard => "Run install.sh once from a computer.",
            Trouble::NoTimeout => {
                concat!(
                    "Your Push has no 'timeout' program, so ",
                    env!("PRODUCT"),
                    "'s screen cannot be used here. Before an AbletonOS update, run uninstall.sh from a computer."
                )
            }
            Trouble::Busy(text) | Trouble::Other(text) => text,
        }
    }

    /// `text` around it. Busy stays busy.
    fn within(self, text: impl Fn(&str) -> String) -> Trouble {
        let text = text(self.text());
        match self {
            Trouble::Busy(_) => Trouble::Busy(text),
            _ => Trouble::Other(text),
        }
    }
}

impl From<Errno> for Trouble {
    fn from(e: Errno) -> Trouble {
        io::Error::from(e).into()
    }
}
impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        Trouble::Other(e.to_string())
    }
}

type Done<T = ()> = Result<T, Trouble>;

/// push-catalog: somebody else has its lock (its lock.go).
const EXIT_BUSY: i32 = 75;

/// The push-display folder of one Push.
pub struct Guard {
    folder: PathBuf,
    catalog: PathBuf,
    /// For one run of push-catalog. Two must fit in the 5 minutes that an answer may take.
    limit: Duration,
    /// The script that starts the Push app. Only read.
    init: PathBuf,
    proc: PathBuf,
    /// Of Push Manager: push-catalog starts the hacks with it.
    environment: Vec<String>,
    quiet: Box<dyn Fn() -> bool + Send + Sync>,
    #[cfg(test)]
    has_timeout: Option<bool>,
    /// One Prepare or ScreenOn at a time.
    change: Mutex<()>,
    /// One of them runs.
    running: AtomicBool,
    /// A -resume runs past its limit.
    late: AtomicBool,
    pub offer: offer::Offer,
}

/// One change. `late` can still run after it.
struct Change<'a>(&'a Guard, #[allow(dead_code)] MutexGuard<'a, ()>);

impl Drop for Change<'_> {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::SeqCst);
    }
}

impl Guard {
    /// `folder`: push-display. `quiet`: is this a quiet start?
    pub fn new(
        folder: &Path,
        environment: Vec<String>,
        quiet: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Guard {
        Guard {
            catalog: folder.with_file_name("push-catalog").join("push-catalog"),
            folder: folder.into(),
            limit: Duration::from_secs(120),
            init: "/etc/init.d/push3".into(),
            proc: "/proc".into(),
            environment,
            quiet: Box::new(quiet),
            #[cfg(test)]
            has_timeout: None,
            change: Mutex::default(),
            running: AtomicBool::new(false),
            late: AtomicBool::new(false),
            offer: Default::default(),
        }
    }

    // ── files ───────────────────────────────────────────────────────────────

    /// The folder of the state files. No link leads out of push-display.
    fn open(&self) -> Result<OwnedFd, Errno> {
        let flags = OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC;
        let top = open(&self.folder, flags, Mode::empty())?;
        openat(top, "guard", flags | OFlags::NOFOLLOW, Mode::empty())
    }

    /// A state file without the line break. None: not there. Cannot be read: "". Nothing big, no link,
    /// and no pipe to hang on.
    fn read(&self, name: &str) -> Option<String> {
        let folder = self.open().ok()?;
        statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let text = || {
            let file = File::from(openat(&folder, name, flags, Mode::empty()).ok()?);
            if !file.metadata().ok()?.is_file() {
                return None;
            }
            let mut text = Vec::new();
            let _ = file.take(4096).read_to_end(&mut text);
            let text = String::from_utf8_lossy(&text).into_owned();
            Some(text.trim_end_matches('\n').to_owned())
        };
        Some(text().unwrap_or_default())
    }

    fn text(&self, name: &str) -> String {
        self.read(name).unwrap_or_default()
    }

    fn has_note(&self) -> bool {
        self.read(SUSPENDED).is_some()
    }

    /// New file, then rename, on the disk before it returns: the user cuts the power next. A link at
    /// `name` is replaced, not followed.
    fn write(&self, name: &str, text: &str) -> Done {
        let say = |e: io::Error| Trouble::Other(format!("write {name}: {e}"));
        self.write_file(name, text).map_err(say)
    }

    fn write_file(&self, name: &str, text: &str) -> io::Result<()> {
        let folder = self.open()?;
        let new = format!("{name}.manager"); // guard and watcher have their own
        match unlinkat(&folder, &new, AtFlags::empty()) {
            Err(e) if e != Errno::NOENT => return Err(e.into()),
            _ => {}
        }
        let mode = Mode::from_raw_mode(0o644);
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let mut file = File::from(openat(&folder, &new, flags, mode)?);
        let mut put = || -> io::Result<()> {
            file.write_all(format!("{text}\n").as_bytes())?;
            fchmod(&file, mode)?; // umask
            file.sync_all()?;
            Ok(renameat(&folder, &new, &folder, name)?)
        };
        if let Err(e) = put() {
            let _ = unlinkat(&folder, &new, AtFlags::empty());
            return Err(e);
        }
        Ok(fsync(&folder)?)
    }

    fn remove(&self, name: &str) -> Done {
        let folder = self.open()?;
        match unlinkat(&folder, name, AtFlags::empty()) {
            Err(e) if e != Errno::NOENT => {
                let e = io::Error::from(e);
                Err(Trouble::Other(format!("remove {name}: {e}")))
            }
            _ => Ok(fsync(&folder)?),
        }
    }

    /// Script of the guard is there and not empty.
    fn has(&self, script: &str) -> bool {
        let found = fs::metadata(self.folder.join(script));
        found.is_ok_and(|m| m.is_file() && m.len() > 0)
    }

    /// From before the guard. The hook is always loaded.
    fn is_old(&self) -> bool {
        !self.has("start-guard") && self.open().is_err()
    }

    /// Does the start script ask our guard, and does it load the hook without asking (old)? The scripts
    /// beside the hook prove nothing, and "planned" makes the state folder. By meaning, not by text: the
    /// line has changed before.
    fn asked(&self) -> (bool, bool) {
        let text = fs::read(&self.init).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let script = self.folder.join("start-guard");
        let script = script.to_string_lossy();
        let (mut asked, mut old) = (false, false);
        for line in text.lines().map(str::trim) {
            if line.starts_with('#') {
            } else if line.contains(&*script) {
                asked |= !line.contains(&format!("{script} planned"));
            } else if line.contains("LD_PRELOAD=") && line.contains("push_hook") {
                old = true;
            }
        }
        (asked && !old, old)
    }

    fn no_guard(&self) -> Trouble {
        // as service.initd looks for it
        let has = || self.sh(["-c", "timeout 3 true"]).is_ok();
        #[cfg(test)]
        let has = || self.has_timeout.unwrap_or_else(has);
        match has() {
            true => Trouble::NoGuard,
            false => Trouble::NoTimeout,
        }
    }

    // ── state ───────────────────────────────────────────────────────────────

    /// Reads the files and the running Push app. Cheap.
    pub fn state(&self) -> State {
        let hook = hook_in(&self.proc);
        let mut state = self.screen(hook);
        state.quiet = (self.quiet)();
        state.prepared = prepared(&state, hook);
        state.offer = self.offer.word();
        state.hacks_off = self.has_note() && !self.running();
        // before why the screen is off now, when it comes back by itself: the hacks do not
        if state.hacks_off && (state.reason.is_empty() || state.next) {
            state.reason = SUSPENDED.into();
        }
        state
    }

    /// Push3 itself says if the hook is loaded. Not known: "last" does.
    fn screen(&self, hook: Hook) -> State {
        let newest = self.text("newest-plugins");
        let (asked, old) = self.asked();
        let last = self.last();
        let off = hook == Hook::No || hook != Hook::Yes && !last.is_empty() && !old;
        let mut state = State {
            screen: !off,
            next: true,
            os: self.text("os"),
            newest: newest
                .split('\n')
                .filter(|_| !newest.is_empty())
                .map(Into::into)
                .collect(),
            ..State::default()
        };
        if old {
            return state; // each start loads the hook, whatever our files say
        }
        let mut next = self.next(&last);
        if next.is_empty() && !asked {
            next = GUARD.into(); // no line for the hook at all
        }
        state.next = next.is_empty();
        let loop_begins = next == CRASHES && self.read("off").is_none() && state.screen;
        state.reason = match () {
            // first minute of a third start: the watcher will tell
            () if loop_begins => String::new(),
            () if next.is_empty() && !state.screen => last,
            () => next,
        };
        state
    }

    /// Why the last start left the hook out, "": it did not. The guard writes "on", a reason, or "off
    /// <reason>". Unknown words pass.
    fn last(&self) -> String {
        let text = self.text("last");
        let mut words = text.split_whitespace();
        let first = words.next();
        let word = match first {
            Some("off") => words.next(),
            _ => first,
        };
        match word {
            None | Some("off") => STATE.into(),
            Some("on") => String::new(),
            Some(word) => word.into(),
        }
    }

    /// Why the next start leaves the hook out, "": it does not. Same order as start-guard, step 4; a
    /// test runs both.
    fn next(&self, last: &str) -> String {
        if !self.has("start-guard") {
            return GUARD.into();
        }
        let (off, starts) = (self.read("off"), self.text("starts"));
        let word = match off.as_deref() {
            Some(UPDATE) => UPDATE,
            Some(CRASHES) => CRASHES,
            _ if is_number(&starts) && (starts.len() > 1 || &*starts >= "3") => CRASHES,
            _ if !self.known() => VERSION,
            Some(_) => CRASHES,
            _ if !self.has("guard-watch") => WATCHER,
            _ if last == WATCHER && !self.parses("guard-watch") => WATCHER,
            _ if ["", UPDATE, CRASHES, VERSION, WATCHER, STATE].contains(&last) => "",
            _ => last, // we do not know what ends it
        };
        word.into()
    }

    fn known(&self) -> bool {
        let Some(os) = self.read("os") else {
            return true; // guard did not run yet: nothing to say
        };
        if os.is_empty() {
            return false;
        }
        if self.text("allowed-os") == os {
            return true;
        }
        let list = fs::read(self.folder.join("known-os")).unwrap_or_default();
        list.split(|b| *b == b'\n')
            .any(|line| line == os.as_bytes())
    }

    fn parses(&self, script: &str) -> bool {
        let script = self.folder.join(script);
        self.sh(["-n".as_ref(), script.as_os_str()]).is_ok()
    }

    /// A short script, 3 s at most.
    fn sh<S: AsRef<std::ffi::OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Done {
        let mut command = self.command("sh".as_ref());
        command.args(args).env("GUARD_DIR", &self.folder);
        let done = output(command, false, Duration::from_secs(3));
        done.map(drop).map_err(|(how, _)| Trouble::Other(how))
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        let pairs = self.environment.iter();
        command.envs(pairs.filter_map(|pair| pair.split_once('=')));
        command
    }

    /// Hacks are being turned off or on now.
    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst) || self.late.load(Ordering::SeqCst)
    }

    /// The user prepared a system update.
    pub fn updating(&self) -> bool {
        self.text("off") == UPDATE
    }

    // ── changes ─────────────────────────────────────────────────────────────

    /// One change at a time, and none over a late -resume.
    fn begin(&self) -> Done<Change<'_>> {
        let lock = self.change.lock().unwrap_or_else(PoisonError::into_inner);
        if self.late.load(Ordering::SeqCst) {
            let text = "The add-ons are still being turned on. Try again in a moment.";
            return Err(Trouble::Busy(text.into()));
        }
        self.running.store(true, Ordering::SeqCst);
        Ok(Change(self, lock))
    }

    /// Makes the Push ready for a system update: hacks off, and no hook from the next start. The note
    /// goes first and "off" last: after a power cut in the middle, the screen is there and `state`
    /// offers the way back.
    pub fn prepare(self: &Arc<Self>) -> Done {
        let _change = self.begin()?;
        if !self.asked().0 || !self.has("start-guard") || self.open().is_err() {
            return Err(self.no_guard());
        }
        let noted = self.has_note();
        let was_ready = self.updating();
        let early = |e: Trouble| if was_ready { e } else { not_ready(e) };
        self.write(SUSPENDED, "hacks").map_err(early)?;
        let error = match self.catalog("-suspend") {
            Err(Failed::Never(mut e)) => {
                // no hack was touched
                if !noted && let Err(more) = self.remove(SUSPENDED) {
                    e = e.within(|e| format!("{e}; {}", more.text()));
                }
                return Err(early(e));
            }
            Err(Failed::Ran(e)) => {
                let text =
                    "Not every add-on could be turned off, so your Push is not ready for an update";
                e.within(|e| format!("{text}: {e}"))
            }
            Ok(()) => {
                rustix::fs::sync(); // start links of the hacks, in /etc
                match self.write("off", UPDATE) {
                    Ok(()) => return Ok(()),
                    Err(e) => not_ready(e),
                }
            }
        };
        let mut error = error;
        // from an earlier one: not true any more
        if self.updating()
            && let Err(more) = self.remove("off")
        {
            error = error.within(|e| format!("{e}; {}", more.text()));
        }
        if let Err(back) = self.resume() {
            // first: the Push's screen cuts a long text at its end
            let back = format!(
                "Not every add-on could be turned on again: {}.",
                back.text()
            );
            error = error.within(|e| format!("{back} {e}"));
        }
        Err(error)
    }

    /// Hacks on, and the note goes when all went well.
    fn resume(self: &Arc<Self>) -> Done {
        match self.catalog("-resume") {
            Err(Failed::Never(e) | Failed::Ran(e)) => return Err(e),
            Ok(()) => rustix::fs::sync(),
        }
        self.remove(SUSPENDED)
    }

    /// Takes back what keeps the hook out, from the next start. Hacks go on last: when a file cannot be
    /// written they are still off, so a prepared Push stays ready. The note keeps the way back until
    /// they are on.
    pub fn screen_on(self: &Arc<Self>) -> Done {
        let _change = self.begin()?;
        if self.is_old() {
            return Err(self.no_guard());
        }
        let state = self.screen(hook_in(&self.proc));
        if state.reason == VERSION && state.os.is_empty() {
            let text = "The version of AbletonOS cannot be read, so the screen stays off.";
            return Err(Trouble::Other(text.into()));
        }
        let mut hacks = self.has_note();
        if self.updating() && !hacks {
            self.write(SUSPENDED, "hacks")?;
            hacks = true;
        }
        self.write("starts", "0")?;
        if state.reason == VERSION {
            self.write("allowed-os", &state.os)?;
        }
        self.remove("off")?;
        if hacks {
            self.resume().map_err(|e| {
                let text =
                    "'s screen is not held back any more, but not every add-on could be turned on";
                e.within(|e| format!("{NAME}{text}: {e}"))
            })?;
            if [GUARD, WATCHER].contains(&&*state.reason) {
                return Ok(()); // hacks are all that was asked for. `state` has the rest
            }
        }
        match self.asked() {
            (_, true) => return Ok(()), // hook is always loaded
            (false, _) => return Err(self.no_guard()),
            _ => {}
        }
        match &*self.next(&self.last()) {
            // a new question, `state` has it
            "" | UPDATE | CRASHES | VERSION => Ok(()),
            // the files of the guard are damaged: nothing here can repair them
            _ => Err(Trouble::Other("Run install.sh from a computer.".into())),
        }
    }

    /// The names of the plugins that a Live restart put in: when Live then crashes, they are the first
    /// to look at. Old install: nothing.
    pub fn set_newest(&self, names: &[String]) -> Done {
        if self.open().is_err() {
            return Ok(());
        }
        let line = |name: &String| name.split_whitespace().collect::<Vec<_>>().join(" ");
        let lines: Vec<_> = names.iter().map(line).collect();
        self.write("newest-plugins", &lines.join("\n"))
    }

    // ── push-catalog ────────────────────────────────────────────────────────

    /// push-catalog with -suspend or -resume. Error: its lines about the hacks that gave trouble.
    fn catalog(self: &Arc<Self>, flag: &str) -> Result<(), Failed> {
        let never = |e: io::Error| Failed::Never(e.into());
        let (mut from, to) = io::pipe().map_err(never)?;
        let mut command = self.command(&self.catalog);
        command
            .arg(flag)
            .stdin(Stdio::null())
            .stdout(to.try_clone().map_err(never)?)
            .stderr(to)
            .process_group(0);
        let mut child = start(&mut command).map_err(never)?;
        drop(command); // our end to write
        let group = Pid::from_child(&child);
        let (send, said) = mpsc::channel();
        let read = move || {
            let mut some = [0; 4096];
            while let Ok(n @ 1..) = from.read(&mut some) {
                let _ = send.send(some[..n].to_vec());
            }
        };
        if let Err(e) = thread::Builder::new().name("catalog".into()).spawn(read) {
            log::line(&format!("safestart: push-catalog {flag}: {e}"));
        }
        let ended = pidfd_open(group, PidfdFlags::empty()).map_err(io::Error::from);
        if ended
            .and_then(|p| crate::run::ends(&p, self.limit))
            .unwrap_or(false)
        {
            let status = child.wait().map_err(|e| Failed::Ran(e.into()))?;
            if status.success() {
                return Ok(());
            }
            if status.code() == Some(EXIT_BUSY) {
                let text = "Something else is running in Push Catalog."; // its own words
                return Err(Failed::Never(Trouble::Busy(text.into())));
            }
            // a hack may keep our pipe open
            let mut all = Vec::new();
            while let Ok(some) = said.recv_timeout(Duration::from_secs(2)) {
                all.extend(some);
            }
            let text = match trouble(&String::from_utf8_lossy(&all)) {
                text if text.is_empty() => how(status),
                text => text,
            };
            return Err(Failed::Ran(Trouble::Other(text)));
        }
        if flag == "-suspend" {
            // all of it goes, or it stops hacks while we turn them on
            let _ = kill_process_group(group, Signal::KILL);
            let _ = child.wait();
        } else {
            // hacks it started are in its group: let it end. No change until then
            self.late.store(true, Ordering::SeqCst);
            let guard = self.clone();
            let wait = move || {
                if child.wait().is_ok_and(|status| status.success()) {
                    let _ = guard.remove(SUSPENDED); // fails: `state` still offers the way back
                }
                guard.late.store(false, Ordering::SeqCst);
            };
            let begun = thread::Builder::new().name("resume".into()).spawn(wait);
            if begun.is_err() {
                self.late.store(false, Ordering::SeqCst);
            }
        }
        let text = format!("push-catalog {flag} took too long");
        Err(Failed::Ran(Trouble::Other(text)))
    }
}

enum Failed {
    /// It did not start, or refused at once.
    Never(Trouble),
    Ran(Trouble),
}

fn not_ready(e: Trouble) -> Trouble {
    e.within(|e| format!("Your Push is not ready for an update: {e}"))
}

/// A wrong "ready" freezes the Push in the update. So one way only: off=update holds for the next
/// start, we are quiet, and a Push3 runs that has no hook. Not quiet: we still have screen and MIDI open.
fn prepared(state: &State, hook: Hook) -> &'static str {
    match hook {
        _ if state.reason != UPDATE || state.next => "",
        // yes and quiet: quiet ends in some seconds
        _ if !state.quiet || hook == Hook::Yes => "restart",
        Hook::No => "ready",
        Hook::Gone => "starting",
        _ => "unchecked",
    }
}

/// A number that the shell of the guard takes. Else it counts as 0.
fn is_number(text: &str) -> bool {
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    text == "0" || digits && (1..=18).contains(&text.len()) && !text.starts_with('0')
}

/// What the user must know, on one line. Not the lines of a run that went well, or that tell nothing.
fn trouble(said: &str) -> String {
    let quiet = |line: &&str| {
        let starts = [
            "start ",
            "stop ",
            "restart ",
            "starting ",
            "stopping ",
            "restarting ",
        ];
        line.is_empty()
            || line.ends_with(": on")
            || line.ends_with(": off")
            || starts.iter().any(|word| line.starts_with(word))
            || line.contains("suspend: exit status")
            || line.contains("resume: exit status")
    };
    let lines = said.lines().map(|line| {
        let line = line.strip_prefix(">> ").unwrap_or(line);
        line.strip_prefix("error: ").unwrap_or(line).trim()
    });
    lines
        .filter(|line| !quiet(line))
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests;
