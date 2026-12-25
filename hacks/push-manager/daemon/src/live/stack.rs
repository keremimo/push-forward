//! One restart: stop, wait until the old Live is gone, changes, start until a new Live is there. Our
//! side and the guard use the same. Rules: guard.rs, "rule N" here is the N there.

use super::guard::{Guard, Told};
use super::look::{Part, Proc, Process, has};
use super::windows::{self, Window};
use crate::log;
use crate::run::{Late, Run, Script, User};
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const NOT_SAFE: &str = "Live could not be restarted safely, so nothing was changed. Try again.";
pub const NOT_STOPPED: &str = "Live could not be stopped, so no plugin changed.";
pub const NOT_QUIT: &str = "Live was not restarted, so no plugin changed: Cancel was pressed on your Push, or nobody answered there.";
pub const NEVER_SAVED: &str = "Live was not restarted: the open Set was never saved, and saving it did not work. Press the Save button on your Push, then try again.";
/// Title of Live's questions. Another one: it asks for a file name, and nobody can see that.
const QUESTION: &str = "Live";
/// That other one, for a Set without a name.
const FILE: &str = "Save Live Set As:";
/// In the title of a Set with changes.
const CHANGED: &str = "* - ";

/// Until then the system itself starts Live. We come before it at a boot, so "not there" says nothing.
const BOOT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Stop,
    Start,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Stop => "stop",
            Action::Start => "start",
        }
    }
}

/// All that a restart touches outside. Tests have a made-up one.
pub trait Push: Send + Sync {
    fn stack(&self) -> Result<Vec<Process>, String>;
    fn lives(&self, p: &Process) -> bool;
    fn below(&self, list: &[Process]) -> Vec<Process>;
    fn kill(&self, p: &Process);
    /// Asks Live to quit.
    fn quit(&self, p: &Process);
    /// Its windows. None: no look possible.
    fn windows(&self, p: &Process) -> Option<Vec<Window>>;
    fn close(&self, w: &Window);
    /// Presses the button Save of the Push, for Live. false: not possible.
    fn save(&self) -> bool;
    fn age(&self, p: &Process) -> Duration;
    fn boot(&self) -> Option<String>;
    fn goes_down(&self) -> bool;
    /// Our own restarts are no failed starts of Live.
    fn planned(&self) -> Result<(), String>;
    /// One run of push3. `begin` gets its number before its first line; false: it does not run.
    fn run(
        &self,
        action: Action,
        limit: Duration,
        begin: &mut dyn FnMut(u32) -> bool,
    ) -> Result<(), String>;
    /// Is this number still the script?
    fn script_runs(&self, number: u32) -> bool;
    fn kill_script(&self, action: Action, number: u32);
    /// All runs of "push3 stop" or "push3 start", whoever started them.
    fn scripts(&self, action: Action) -> Vec<u32>;
}

/// All waits. Zero in most tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct Times {
    /// for the answer to the user, before the stop
    pub answer: Duration,
    /// a second: we look 5 times in it
    pub tick: Duration,
    /// between the end of the old Live and the start
    pub pause: Duration,
    /// before another try to start
    pub retry: Duration,
    /// at our start: an old version has no guard, its stop can still run
    pub settle: Duration,
    /// one run of push3
    pub limit: Duration,
    /// for all changes while Live is stopped
    pub changes: Duration,
    /// for a word of the guard
    pub word: Duration,
    /// the same before a start: then we go on without it
    pub frozen: Duration,
    /// no word from us: the guard takes over
    pub silence: Duration,
    /// that the guard needs at most
    pub guard: Duration,
}

impl Times {
    pub const REAL: Times = Times {
        answer: Duration::from_millis(500),
        tick: Duration::from_secs(1),
        pause: Duration::from_secs(5),
        retry: Duration::from_secs(3),
        settle: Duration::from_secs(10),
        limit: Duration::from_secs(30),
        changes: Duration::from_secs(60),
        word: Duration::from_secs(2),
        frozen: Duration::from_secs(30),
        silence: Duration::from_secs(180),
        guard: Duration::from_secs(16 * 60),
    };
}

pub type MakeGuard = dyn Fn(&Stack) -> Command + Send + Sync;

/// Looks in a tick, and how many for what.
pub const LOOKS: u32 = 5;
pub const QUIT: u32 = 120 * LOOKS; // Live asks on the Push if it should save
pub const ASKS: u32 = 3 * LOOKS; // no look at its windows: it quits in a second if it asks nothing
pub const ANSWERED: u32 = 10 * LOOKS; // Live saves and quits. Or it was Cancel
pub const SAVED: u32 = 15 * LOOKS; // the button Save
pub const FROZEN: u32 = 30 * LOOKS; // no question, and no end
pub const GONE: u32 = 30 * LOOKS; // old ones after a stop, then we kill them
pub const KILLED: u32 = 5 * LOOKS; // for the kill, and once more until all is gone
pub const LAST: u32 = 300 * LOOKS; // before a start: old ones that no kill ends
pub const UP: u32 = 60 * LOOKS; // launcher is there, Live not yet
pub const ALONE: u32 = 5 * LOOKS; // no launcher, no Live: this try failed
pub const STAYS: u32 = 3 * LOOKS; // Live is there: does it stay?

/// Why a script did not do its work.
enum Not {
    /// The guard does not answer, so it did not run.
    Guarded(String),
    Failed(String),
}

pub struct Stack {
    pub push: Arc<dyn Push>,
    pub times: Times,
    pub marker: PathBuf,
    /// Starts the guard. None: only in tests.
    pub guard: Option<Arc<MakeGuard>>,
    /// Seen before the stop. Never counts as "Live is back".
    pub old: Vec<Process>,
    /// Live asks on the Push if it should save.
    pub asks: Arc<AtomicBool>,
    /// Nobody has made the pause yet: `start` must.
    late: bool,
    pub link: Option<Guard>,
    /// For the user: what could not be done, and why Live is not back.
    pub step: String,
    pub trouble: String,
}

fn asks_to_save(w: &Window) -> bool {
    matches!(&*w.title, QUESTION | FILE)
}

impl Stack {
    pub fn new(push: Arc<dyn Push>, times: Times, marker: PathBuf) -> Stack {
        Stack {
            push,
            times,
            marker,
            guard: None,
            old: Vec::new(),
            asks: Arc::default(),
            late: false,
            link: None,
            step: String::new(),
            trouble: String::new(),
        }
    }

    // ── a restart ──────────────────────────────────────────────────────────

    /// Stop, `changes`, start. The start comes always, also after an error or a panic. `changes` runs
    /// once at most, only when nothing of the old Live is there, and gets the end of its time. No
    /// marker or no guard, or Live does not want to quit: it is not stopped at all.
    pub fn restart(&mut self, changes: impl FnOnce(&mut Stack, Instant)) {
        self.step.clear();
        if let Err(e) = self.protect() {
            log::line(&format!("Live is not restarted: {e}"));
            self.step = NOT_SAFE.into();
            return;
        }
        self.planned();
        if let Err(why) = self.quit() {
            log::line(why);
            self.step = why.into();
            self.not_stopped();
            return self.release();
        }
        let said = match self.push3(Action::Stop) {
            Err(Not::Guarded(e)) => {
                log::line(&format!("Live is not stopped: {e}"));
                self.step = NOT_SAFE.into();
                self.not_stopped();
                return self.release();
            }
            Err(Not::Failed(e)) => {
                log::line(&e);
                false
            }
            Ok(()) => true,
        };
        if self.await_gone(said) {
            let until = Instant::now() + self.times.changes;
            sleep(self.times.pause);
            // logged by the hook
            let _ = catch_unwind(AssertUnwindSafe(|| changes(self, until)));
        } else {
            self.step = NOT_STOPPED.into();
        }
        self.start();
        self.release();
    }

    /// Rule 17. Err: Live still runs, and why.
    fn quit(&mut self) -> Result<(), &'static str> {
        let Some(live) = self.old.iter().find(|p| p.part == Part::Live).cloned() else {
            return Ok(());
        };
        let mut done = self.quit_once(&live);
        if matches!(done, Err(NEVER_SAVED)) && self.save(&live) {
            done = self.quit_once(&live);
        }
        self.asks.store(false, Relaxed);
        done
    }

    fn quit_once(&mut self, live: &Process) -> Result<(), &'static str> {
        // a question of an earlier try is no old window: nobody else waits for its answer
        let mut before = self.push.windows(live).unwrap_or_default();
        before.retain(|w| !asks_to_save(w));
        let before: Vec<_> = before.into_iter().map(|w| w.id).collect();
        self.push.quit(live);
        let (mut asked, mut quiet, mut open) = (false, 0, Vec::new());
        for look in 0..=QUIT {
            if !self.push.lives(live) {
                return Ok(());
            }
            let seen = self.push.windows(live);
            let blind = seen.is_none();
            open = seen.unwrap_or_default();
            open.retain(|w| !before.contains(&w.id));
            if let Some(file) = open.iter().find(|w| !matches!(&*w.title, "" | QUESTION)) {
                self.push.close(file);
                return Err(NEVER_SAVED);
            }
            asked |= !open.is_empty() || blind && look > ASKS;
            self.asks.store(asked, Relaxed);
            quiet = if open.is_empty() && !blind {
                quiet + 1
            } else {
                0
            };
            match asked {
                true if quiet > ANSWERED => return Err(NOT_QUIT),
                false if quiet > FROZEN => {
                    log::line("Live does not quit, and asks nothing");
                    return Ok(()); // the stop script ends it
                }
                _ => sleep(self.times.tick / LOOKS),
            }
        }
        open.iter().for_each(|w| self.push.close(w)); // nobody answered
        Err(NOT_QUIT)
    }

    /// For the guard: who asked Live to quit is gone. Its question must not stay on the Push. Closed
    /// is Cancel. The question can come a moment later, or Live quits and its launcher brings it back.
    pub fn cancel(&mut self) {
        let Some(live) = self.old.iter().find(|p| p.part == Part::Live).cloned() else {
            return;
        };
        let mut closed = false;
        self.looks(ASKS, |s| {
            let Some(mut open) = s.push.windows(&live) else {
                return true; // no look possible
            };
            open.retain(asks_to_save);
            open.iter().for_each(|w| s.push.close(w));
            closed |= !open.is_empty();
            closed && open.is_empty() || !s.push.lives(&live)
        });
        if closed {
            log::line("Live asked to save, and nobody waits for the answer: Cancel");
        }
        if !self.push.lives(&live) {
            self.looks(UP, |s| s.still_up());
        }
    }

    /// Save was pressed, for a Set without a name. The button Save of the Push gives it one.
    fn save(&mut self, live: &Process) -> bool {
        // only the main window is left
        let mut title = None;
        let alone = |s: &mut Stack| match s.push.windows(live).as_deref() {
            Some([main]) => {
                title = Some(main.title.clone());
                true
            }
            _ => false,
        };
        if !self.looks(KILLED, alone) {
            return false;
        }
        sleep(self.times.tick); // the Push app draws its screen again
        self.push.save()
            && self.looks(SAVED, |s| {
                let now = s.push.windows(live).unwrap_or_default();
                matches!(&now[..], [w] if Some(&w.title) != title.as_ref() && !w.title.contains(CHANGED))
            })
    }

    /// Marker on the disk, guard ready. Only then Live may be stopped.
    pub fn protect(&mut self) -> Result<(), String> {
        // there already: Live is off since a restart before, so it stays
        let fresh = fs::symlink_metadata(&self.marker).is_err();
        match self.push.stack() {
            Ok(list) => {
                self.old = list;
                self.note_below();
            }
            Err(e) => {
                self.old.clear();
                log::line(&e);
            }
        }
        let done = self.mark().and_then(|()| {
            let command = self.guard.as_ref().map(|make| make(self));
            self.link = match command {
                Some(command) => Some(Guard::start(command, self.times.word)?),
                None => None,
            };
            Ok(())
        });
        if done.is_err() && fresh {
            self.unmark();
        }
        done
    }

    /// Tells the guard that all is well.
    pub fn release(&mut self) {
        if let Some(guard) = self.link.take() {
            guard.done();
        }
    }

    /// Rule 4. false: Live is there already, no script.
    fn tell(&mut self, action: Action, number: u32) -> Result<bool, String> {
        let limit = match action {
            Action::Stop => self.times.word,
            Action::Start => self.times.frozen,
        };
        let Some(guard) = &mut self.link else {
            return Ok(true);
        };
        let e = match guard.tell(action, number, limit) {
            Told::Ok => return Ok(true),
            Told::Mine if action == Action::Start => {
                guard.await_end(self.times.guard);
                "the guard starts Live".into()
            }
            Told::Mine => "the guard is at work".into(),
            Told::Nothing(e) => e,
        };
        if action == Action::Stop {
            return Err(e);
        }
        // Live must come back, also with no guard. But the guard may have done it
        log::line(&format!("guard: {e}"));
        // killed in its start: its script still runs, and Live is not there yet
        if !self.push.scripts(Action::Start).is_empty() {
            self.looks(GONE, |s| s.push.scripts(Action::Start).is_empty());
            sleep(self.times.tick / LOOKS);
        }
        let new = self.look_new().unwrap_or_default();
        Ok(!has(&new, &Part::Live) && !has(&new, &Part::Launcher))
    }

    fn push3(&mut self, action: Action) -> Result<(), Not> {
        let push = self.push.clone();
        let mut told = Ok(true);
        let ran = push.run(action, self.times.limit, &mut |number| {
            told = self.tell(action, number);
            matches!(told, Ok(true))
        });
        match told {
            Err(e) => Err(Not::Guarded(e)),
            Ok(false) => Ok(()),
            Ok(true) => ran.map_err(|e| Not::Failed(format!("push3 {}: {e}", action.name()))),
        }
    }

    /// A restart is never held back for the note.
    fn planned(&self) {
        if let Ok(Err(e)) = catch_unwind(AssertUnwindSafe(|| self.push.planned())) {
            log::line(&format!("note of a planned restart: {e}"));
        }
    }

    // ── the end of the old one ─────────────────────────────────────────────

    /// Asks up to `n` times more, until it is true.
    fn looks(&mut self, n: u32, mut ok: impl FnMut(&mut Stack) -> bool) -> bool {
        for left in (0..=n).rev() {
            if ok(self) {
                return true;
            }
            if left > 0 {
                sleep(self.times.tick / LOOKS);
            }
        }
        false
    }

    /// Rule 8, after a stop. Old ones that stay are killed once. false: something is there. `said`:
    /// the script said yes. Counts only when no look is possible.
    pub fn await_gone(&mut self, said: bool) -> bool {
        if self.push.stack().is_err() {
            return said;
        }
        let gone = |s: &mut Stack| {
            s.push.stack().is_ok_and(|list| list.is_empty()) && s.old_left().is_empty()
        };
        if !self.looks(GONE, gone) {
            self.end_old();
            if !self.looks(KILLED, gone) {
                self.late = true;
                return false;
            }
        }
        self.end_children();
        true
    }

    fn old_gone(&mut self, n: u32) -> bool {
        let gone = self.looks(n, |s| s.old_left().is_empty());
        if gone {
            self.end_children();
        }
        gone
    }

    /// Rule 14. Nobody waits for them.
    fn end_children(&self) {
        self.left(true).iter().for_each(|p| self.push.kill(p));
    }

    /// The old ones, with all that is below them now.
    fn end_old(&mut self) {
        self.note_below();
        let mut all = self.old_left();
        all.extend(self.left(true));
        self.end(&all);
    }

    /// Kills them, and waits a moment. The launcher first: it would start the others again.
    fn end(&mut self, list: &[Process]) {
        let (first, others): (Vec<_>, Vec<_>) = list.iter().partition(|p| p.part == Part::Launcher);
        first
            .into_iter()
            .chain(others)
            .for_each(|p| self.push.kill(p));
        self.looks(KILLED, |s| {
            !list.iter().any(|p| !p.part.is_child() && s.push.lives(p))
        });
    }

    /// Old ones of the stack that still live. Not the children.
    fn old_left(&self) -> Vec<Process> {
        self.left(false)
    }

    fn left(&self, children: bool) -> Vec<Process> {
        let old = self.old.iter();
        old.filter(|p| p.part.is_child() == children && self.push.lives(p))
            .cloned()
            .collect()
    }

    /// Adds what is below the old ones to them. Only while they live: later nobody knows whose child
    /// it was.
    fn note_below(&mut self) {
        for p in self.push.below(&self.old) {
            if !self.old.contains(&p) {
                self.old.push(p);
            }
        }
    }

    fn look_new(&self) -> Result<Vec<Process>, String> {
        let mut list = self.push.stack()?;
        list.retain(|p| !self.old.contains(p));
        Ok(list)
    }

    // ── the start ──────────────────────────────────────────────────────────

    /// Rule 9. The error is kept for the page, and the marker for the next start of ours.
    pub fn start(&mut self) -> bool {
        match self.try_start() {
            Ok(()) => {
                self.unmark();
                self.trouble.clear();
                true
            }
            Err(e) => {
                log::line(&e);
                let e = sentence(&e);
                self.trouble =
                    format!("Live could not be started again: {e} Turn Push off and on.");
                false
            }
        }
    }

    /// Three tries, but only when nothing of the old Live is there: push3 does not start over it. A
    /// new stack that is on its way is waited for: no Set may be lost for that, and somebody else may
    /// have started it. What the script says does not count, only that a new Live runs.
    fn try_start(&mut self) -> Result<(), String> {
        const NOT_UP: &str = "Live did not come up";
        self.late |= !self.old_left().is_empty();
        if !self.old_gone(LAST) {
            return Err("the old Live does not end".into());
        }
        if std::mem::take(&mut self.late) {
            sleep(self.times.pause);
        }
        let mut why = None;
        for n in 0..3 {
            if n > 0 {
                sleep(self.times.retry);
            }
            let there = self.look_new().unwrap_or_default();
            let mut said = false;
            if !has(&there, &Part::Live) && !has(&there, &Part::Launcher) {
                if !there.is_empty() {
                    // Push3 alone, from the try before: there would be two
                    let mut all = self.push.below(&there);
                    all.extend(there);
                    self.end(&all);
                }
                if self.push.goes_down() {
                    return Err("the system goes down".into());
                }
                self.planned(); // each start uses the note up
                why = match self.push3(Action::Start) {
                    Ok(()) => None,
                    Err(Not::Guarded(e) | Not::Failed(e)) => {
                        log::line(&e);
                        Some(e)
                    }
                };
                said = why.is_none();
            }
            match self.comes_up(said) {
                Up::Yes => return Ok(()),
                Up::No => log::line(NOT_UP),
                // push3 would not start another one
                Up::OnlyLauncher => return Err(NOT_UP.into()),
            }
        }
        Err(why.unwrap_or_else(|| NOT_UP.into()))
    }

    /// Waits for a new Live that stays for 3 s. `said`: the script said yes. Counts only when no look
    /// is possible.
    pub fn comes_up(&self, said: bool) -> Up {
        let (mut last, mut stays, mut alone) = (None, 0, 0);
        // one that is there gets its 3 s, but one that comes and goes for ever does not hold us
        for n in 0..=2 * UP {
            if n > UP && last.is_none() {
                break;
            }
            if n > 0 {
                sleep(self.times.tick / LOOKS);
            }
            let Ok(list) = self.look_new() else {
                return if said { Up::Yes } else { Up::No };
            };
            match list.iter().find(|p| p.part == Part::Live) {
                Some(live) if last.as_ref() == Some(live) => {
                    stays += 1;
                    if stays >= STAYS {
                        return Up::Yes;
                    }
                }
                Some(live) => (last, stays, alone) = (Some(live.clone()), 0, 0),
                None if has(&list, &Part::Launcher) => (last, alone) = (None, 0),
                None => {
                    (last, alone) = (None, alone + 1);
                    if alone > ALONE {
                        return Up::No;
                    }
                }
            }
        }
        Up::OnlyLauncher
    }

    /// A restart ended before the stop script ran. Live runs: all is well. Nothing runs, so it was
    /// off before: start it. false: neither, or it does not start.
    pub fn not_stopped(&mut self) -> bool {
        if self.still_up() {
            self.unmark();
            return true;
        }
        self.old_left().is_empty() && self.start()
    }

    /// Rule 16 a. The old stack runs, nobody stopped it: its launcher and any Live, because the
    /// launcher brings a new one when Live crashes. No launcher noted: the old Live is enough.
    fn still_up(&self) -> bool {
        let left = self.old_left();
        if !has(&self.old, &Part::Launcher) {
            return has(&left, &Part::Live);
        }
        let now = self.push.stack().unwrap_or_default();
        has(&left, &Part::Launcher) && (has(&left, &Part::Live) || has(&now, &Part::Live))
    }

    /// Rule 15. We gave up, but a new Live is there now, for 3 s at least.
    pub fn came_late(&self) -> bool {
        let stays = Duration::from_secs((STAYS / LOOKS).into());
        let new = self.look_new().unwrap_or_default();
        new.iter()
            .any(|p| p.part == Part::Live && self.push.age(p) >= stays)
    }

    // ── the marker ─────────────────────────────────────────────────────────

    /// Rule 12. Safe over a power cut.
    pub fn mark(&self) -> Result<(), String> {
        // without it nobody could use the numbers later
        let boot = self.push.boot().ok_or("the boot has no number")?;
        let mut text = format!("boot {boot}\n");
        for p in &self.old {
            text += &format!("{p}\n");
        }
        let write = || -> io::Result<()> {
            let dir = self.marker.parent().ok_or(io::ErrorKind::NotFound)?;
            fs::create_dir_all(dir)?;
            // in its place, not a new file: a guard has its lock on it
            let mut file = File::create(&self.marker)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            File::open(dir)?.sync_all()
        };
        write().map_err(|e| format!("marker: {e}"))
    }

    pub fn unmark(&self) {
        match fs::remove_file(&self.marker) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => log::line(&format!("marker: {e}")),
            _ => {}
        }
    }

    pub fn marked(&self) -> bool {
        fs::metadata(&self.marker).is_ok()
    }

    /// The lines of a marker of this boot. None: the numbers are of somebody else now.
    fn read_mark(&self) -> Option<String> {
        let text = fs::read(&self.marker).ok()?;
        let text = String::from_utf8_lossy(&text);
        let (first, lines) = text.split_once('\n')?;
        (first.strip_prefix("boot ")? == self.push.boot()?).then(|| lines.to_owned())
    }

    /// A line that is not understood is left out.
    pub fn read_old(&self) -> Vec<Process> {
        let lines = self.read_mark().unwrap_or_default();
        lines.split('\n').filter_map(Process::read).collect()
    }

    /// Err: another guard has it, or it is not there.
    pub fn lock(&self) -> Result<File, Errno> {
        lock(&self.marker)
    }

    // ── our start ──────────────────────────────────────────────────────────

    /// Live can be off because of us, and the system does not start it. `up`: how long it runs.
    pub fn left_off(&self, up: Duration) -> bool {
        self.marked() && (up >= BOOT || self.read_mark().is_some())
    }

    /// Rules 7 and 16. Live was stopped, and whoever did it is gone.
    pub fn recover(&mut self, mut up: Duration) {
        if !self.marked() {
            return;
        }
        if self.left_off(up) {
            self.await_guard();
            if !self.marked() {
                return; // the guard started Live
            }
            self.old = self.read_old();
            sleep(self.times.settle);
            let gone = self.old_gone(GONE);
            self.end_stops();
            // the last kill of it can still work
            if !(gone || self.old_gone(KILLED)) {
                if self.still_up() {
                    return self.unmark(); // died before the stop
                }
                self.end_old();
            }
            self.late = true;
        } else {
            // another boot, and the system starts Live now
            self.old.clear();
            while up < BOOT && !self.push.stack().is_ok_and(|list| !list.is_empty()) {
                sleep(self.times.tick);
                up += Duration::from_secs(1);
            }
        }
        log::line("Live was stopped and not started again");
        self.start();
    }

    /// A stop of the one that died can hang. It would end Live later, when nobody has a marker.
    /// One that somebody types in this moment goes too: nobody can tell them apart.
    fn end_stops(&mut self) {
        let stops = self.push.scripts(Action::Stop);
        for number in &stops {
            log::line(&format!("an old push3 stop ({number}) hangs: kill"));
            self.push.kill_script(Action::Stop, *number);
        }
        if !stops.is_empty() {
            self.looks(KILLED, |s| s.push.scripts(Action::Stop).is_empty());
        }
    }

    /// The guard of one that died can be at work.
    fn await_guard(&self) {
        let end = Instant::now() + self.times.guard;
        while self.lock().is_err_and(|e| e == Errno::WOULDBLOCK) {
            if Instant::now() >= end {
                return log::line("the guard hangs");
            }
            sleep(Duration::from_millis(100));
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Up {
    Yes,
    No,
    /// After 60 s there is a launcher, but no Live that stays.
    OnlyLauncher,
}

/// On one line, with a full stop.
pub fn sentence(text: &str) -> String {
    let lines: Vec<_> = text.split(['\n', '\r']).filter(|l| !l.is_empty()).collect();
    lines.join(";").trim_end_matches(['.', ' ']).to_owned() + "."
}

// ── the real Push ──────────────────────────────────────────────────────────

pub struct Real {
    pub proc: Proc,
    pub script: PathBuf,
    /// Of Push Manager, "A=b".
    pub environment: Vec<String>,
    /// Folder of Push Display.
    pub push_display: PathBuf,
    /// Presses the button Save of the Push.
    pub save: Box<dyn Fn() -> bool + Send + Sync>,
}

/// Rule 10. Ours is from the boot when RUNLEVEL is in it, init gives that. Else somebody started Push
/// Manager from a login: then what init itself has.
pub fn boot_environment(ours: &[String]) -> Vec<String> {
    if ours.iter().any(|pair| pair.starts_with("RUNLEVEL=")) {
        return ours.to_vec();
    }
    let init = [
        "PATH=/sbin:/usr/sbin:/bin:/usr/bin",
        "HOME=/",
        "SHELL=/bin/sh",
        "TERM=linux",
    ];
    init.map(String::from).to_vec()
}

impl Push for Real {
    fn stack(&self) -> Result<Vec<Process>, String> {
        self.proc.stack()
    }

    fn lives(&self, p: &Process) -> bool {
        self.proc.lives(p)
    }

    fn below(&self, list: &[Process]) -> Vec<Process> {
        self.proc.below(list)
    }

    fn kill(&self, p: &Process) {
        self.proc.kill(p);
    }

    fn quit(&self, p: &Process) {
        self.proc.quit(p);
    }

    fn windows(&self, p: &Process) -> Option<Vec<Window>> {
        windows::of(p.number).ok()
    }

    fn close(&self, w: &Window) {
        if let Err(e) = windows::close(w.id) {
            log::line(&format!("a window of Live: {e}"));
        }
    }

    fn save(&self) -> bool {
        (self.save)()
    }

    fn age(&self, p: &Process) -> Duration {
        self.proc.age(p)
    }

    fn boot(&self) -> Option<String> {
        self.proc.boot()
    }

    fn goes_down(&self) -> bool {
        self.proc.goes_down()
    }

    fn planned(&self) -> Result<(), String> {
        let script = self.push_display.join("start-guard");
        if !fs::metadata(&script).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Ok(()); // an old install
        }
        let mut run = Run::helper(Duration::from_secs(3));
        run.nice = 0; // Live waits for it
        run.user = Some(User {
            name: "root".into(),
            uid: rustix::process::geteuid().as_raw(),
            gid: rustix::process::getegid().as_raw(),
            home: "/".into(),
        });
        let dir = (
            OsString::from("GUARD_DIR"),
            self.push_display.clone().into_os_string(),
        );
        run.environment.push(dir);
        let args = ["/bin/sh".as_ref(), script.as_os_str(), "planned".as_ref()];
        run.go(&args).map(drop).map_err(|e| e.to_string())
    }

    fn run(
        &self,
        action: Action,
        limit: Duration,
        begin: &mut dyn FnMut(u32) -> bool,
    ) -> Result<(), String> {
        let script = Script {
            environment: boot_environment(&self.environment),
            limit,
        };
        let late = match action {
            Action::Stop => Late::Group,
            Action::Start => Late::Only,
        };
        let args = [self.script.as_os_str(), action.name().as_ref()];
        let ran = script.go(&args, late, |number| {
            begin(number.as_raw_nonzero().get() as u32)
        });
        ran.map(drop).map_err(|e| e.to_string())
    }

    fn script_runs(&self, number: u32) -> bool {
        let script = self.script.to_string_lossy();
        self.proc.arguments(number).iter().any(|a| *a == script)
    }

    fn scripts(&self, action: Action) -> Vec<u32> {
        let script = self.script.to_string_lossy();
        self.proc.scripts(&script, action.name())
    }

    fn kill_script(&self, action: Action, number: u32) {
        let Some(number) = i32::try_from(number).ok().and_then(Pid::from_raw) else {
            return;
        };
        if action == Action::Stop {
            // a late kill of it would hit the new Live
            let _ = kill_process_group(number, Signal::KILL);
        }
        // a start: Live can be in its group
        let _ = kill_process(number, Signal::KILL);
    }
}

#[cfg(test)]
#[path = "tests/stack.rs"]
mod tests;

pub fn lock(marker: &Path) -> Result<File, Errno> {
    let file = File::open(marker).map_err(|e| Errno::from_io_error(&e).unwrap_or(Errno::INVAL))?;
    flock(&file, FlockOperation::NonBlockingLockExclusive)?;
    Ok(file)
}
