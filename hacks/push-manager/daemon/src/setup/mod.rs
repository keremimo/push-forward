//! `-setup`: installs, repairs and uninstalls on the Push itself. The installer app sends a release to a
//! folder of its own and starts the program in it, as root. What stands where and why:
//! plans/2026-12-25-installer-app.md, "Interface of -setup".
//!
//! The work runs in a process of its own: the app, or its Wi-Fi, can go away. It has the lock as its
//! stdin, so there is no moment without one, and a power cut ends it.

mod install;
mod kept;
mod place;
mod push;
mod release;
mod remove;
mod report;
#[cfg(test)]
mod tests;

use crate::update::finish::System;
use crate::update::sign::Key;
use crate::{brand, flags, log, whole};
use place::Place;
use push::Push;
use rustix::fs::{FlockOperation, flock};
use rustix::process::setsid;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// First argument.
pub const SETUP: &str = "-setup";
/// The second one of the process that works.
const WORK: &str = "work";
/// Its folder. Only a program in such a folder may change anything.
const FOLDER: &str = "push-hack-setup";
const STATE: &str = "state.json";
const LOG: &str = "setup.log";
const RUNS: &str = "Another install or uninstall is running on this Push.";
const CUT: &str = "It was stopped before it was done. Start it again: that is safe.";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    /// Our screen may run on this AbletonOS, which we do not know.
    pub allow_os: bool,
    /// Data too.
    pub purge: bool,
}

/// After `-setup`. Gives the exit code. The answer is one JSON object.
pub fn main(args: &[OsString]) -> i32 {
    log::set_name("setup");
    let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    let answer = asked(&words.iter().map(|w| &**w).collect::<Vec<_>>());
    let (code, answer) = match answer {
        Ok(answer) => (0, answer),
        Err(why) => (1, json!({ "error": why })),
    };
    if !answer.is_null() {
        println!("{answer}");
    }
    code
}

fn asked(words: &[&str]) -> Result<Value, String> {
    let (worker, words) = match words {
        [WORK, rest @ ..] => (true, rest),
        all => (false, all),
    };
    let (verb, rest) = words.split_first().ok_or("What should it do?")?;
    let mut options = Options::default();
    for word in rest {
        match *word {
            "-allow-os" => options.allow_os = true,
            "-purge" => options.purge = true,
            _ => return Err(format!("{word}: not known")),
        }
    }
    let place = Place("/".into());
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = program.parent().unwrap_or(Path::new("/"));
    let ours = dir.file_name().is_some_and(|name| name == FOLDER);
    match *verb {
        "look" => return Ok(look(&place, dir)),
        "report" => return Ok(json!({ "text": report::text(&place, dir, &mut System::new()) })),
        _ if !ours => return Err(format!("Only from a folder with the name {FOLDER}.")),
        "state" => return Ok(state(dir).unwrap_or_default()),
        "clean" => {
            let _lock = lock(dir)?;
            return fs::remove_dir_all(dir)
                .map(|()| json!({ "ok": true }))
                .map_err(|e| e.to_string());
        }
        "install" | "repair" | "uninstall" => {}
        _ => return Err(format!("{verb}: not known")),
    }
    if !rustix::process::geteuid().is_root() {
        return Err("Only root can do this.".into());
    }
    if !worker {
        return begin(&program, dir, verb, rest);
    }
    let _ = setsid(); // the end of the connection must not end us
    let keys = flags::release_keys()?;
    let mut work = Work::new(dir, place, Box::new(System::new()), keys, verb);
    match work.run(options) {
        true => Ok(Value::Null),
        false => Err("not done, see state".into()),
    }
}

/// Err: somebody works.
fn lock(dir: &Path) -> Result<File, String> {
    let file = File::create(dir.join("lock")).map_err(|e| e.to_string())?;
    flock(&file, FlockOperation::NonBlockingLockExclusive).map_err(|_| RUNS)?;
    Ok(file)
}

fn begin(program: &Path, dir: &Path, verb: &str, options: &[&str]) -> Result<Value, String> {
    let text = |e: std::io::Error| e.to_string();
    let lock = lock(dir)?;
    // before it starts: who asks now gets no old state
    State::new(verb).save(dir);
    let log = File::options()
        .append(true)
        .create(true)
        .open(dir.join(LOG));
    let log = log.map_err(text)?;
    let mut command = Command::new(program);
    command
        .args([SETUP, WORK, verb])
        .args(options)
        .current_dir("/")
        .stdin(Stdio::from(lock))
        .stdout(log.try_clone().map_err(text)?)
        .stderr(log);
    crate::short::start(&mut command).map_err(text)?;
    Ok(json!({ "ok": true }))
}

/// Of the work that runs, or the last one.
fn state(dir: &Path) -> Option<Value> {
    if !dir.join(STATE).exists() {
        return None; // also for `look` of the installed one: no lock in its folder
    }
    // Lock first: work that ends between the two looks has written its end
    let ended = lock(dir).is_ok();
    let text = whole::read(&dir.join(STATE), 1 << 20).ok()?;
    let mut all: Value = serde_json::from_slice(&text).ok()?;
    if ended && all["done"] != true {
        all["done"] = true.into();
        all["error"] = CUT.into();
    }
    Some(all)
}

fn look(place: &Place, dir: &Path) -> Value {
    let manager = place.hack("push-manager").join("push-manager");
    let said = |option: &str| {
        let mut command = Command::new(&manager);
        command.arg(option);
        let said = crate::short::output(command, false, Duration::from_secs(10));
        said.ok().map(|said| said.trim().to_owned())
    };
    // The original does not know -product: an error
    let found = match (manager.exists(), said("-product")) {
        (false, _) => "none",
        (true, Some(_)) => "ours",
        (true, None) => "original",
    };
    let os = place.os();
    json!({
        "os": os,
        "os_known": os.as_ref().is_some_and(|os| place.os_is_known(os)),
        "found": found,
        "version": said("-version").unwrap_or_default(),
        "installs": brand::VERSION,
        // An AbletonOS update takes our scripts away and leaves the rest
        "start": place::HACKS.iter().all(|id| place.init(id).exists()),
        "screen": place.word("off").unwrap_or_default(),
        "work": state(dir),
    })
}

/// What the app shows.
#[derive(Clone, Default)]
struct State {
    verb: String,
    step: &'static str,
    asks: bool,
    done: bool,
    ok: bool,
    error: String,
    /// All went well, but the user should know.
    notes: Vec<String>,
}

impl State {
    fn new(verb: &str) -> State {
        State {
            verb: verb.into(),
            step: "check",
            ..State::default()
        }
    }

    fn save(&self, dir: &Path) {
        let steps: &[&str] = match &*self.verb {
            "install" => &["check", "save", "files", "services", "screen"],
            "repair" => &["check", "save", "files", "services", "hacks", "screen"],
            _ => &["check", "screen", "plugins", "services", "files"],
        };
        let all = json!({
            "verb": self.verb,
            "version": brand::VERSION,
            "step": self.step,
            "steps": steps,
            "asks": self.asks,
            "done": self.done,
            "ok": self.ok,
            "error": self.error,
            "notes": self.notes,
        });
        if let Err(e) = whole::write(&dir.join(STATE), all.to_string().as_bytes()) {
            log::line(&format!("{STATE}: {e}")); // disk full: no reason to stop in the middle
        }
    }
}

/// One install, repair or uninstall.
struct Work {
    dir: PathBuf,
    place: Place,
    push: Box<dyn Push>,
    keys: Vec<Key>,
    /// Of the release that goes in.
    version: String,
    state: State,
}

impl Work {
    fn new(dir: &Path, place: Place, push: Box<dyn Push>, keys: Vec<Key>, verb: &str) -> Work {
        Work {
            dir: dir.into(),
            place,
            push,
            keys,
            version: brand::VERSION.into(),
            state: State::new(verb),
        }
    }

    /// true: done.
    fn run(&mut self, options: Options) -> bool {
        log::line(&format!("{} {}", self.state.verb, self.version));
        let done = match &*self.state.verb {
            "uninstall" => self.uninstall(options.purge),
            _ => self.install(options.allow_os),
        };
        let state = &mut self.state;
        (state.done, state.ok, state.asks) = (true, done.is_ok(), false);
        if let Err(why) = done {
            log::line(&why);
            state.error = why;
        }
        state.save(&self.dir);
        self.state.ok
    }

    fn step(&mut self, step: &'static str) {
        crate::update::swap::cut(|| format!("before step {step}"));
        log::line(step);
        self.state.step = step;
        self.state.save(&self.dir);
    }

    fn note(&mut self, text: String) {
        log::line(&text);
        self.state.notes.push(text);
    }

    /// Restarts Live, and says so when it asks.
    fn restart(&mut self) -> Result<(), String> {
        let (state, dir) = (&mut self.state, &self.dir);
        let mut asks = |asks| {
            if state.asks != asks {
                state.asks = asks;
                state.save(dir);
            }
        };
        self.push.restart(&mut asks)
    }

    /// Our service script for the screen, as built in: the one on the Push can be another one, or gone.
    fn display(&mut self, action: &str) -> Result<(), String> {
        let push3 = self.place.push3();
        let with = [
            ("ACTION", action),
            ("PUSH3_INITD", push3.to_str().unwrap_or_default()),
        ];
        let text = format!("set -- \"$ACTION\"\n{}", place::service("push-display"));
        let done = self.push.sh(&text, &with);
        done.map(drop)
            .map_err(|(how, said)| format!("{how}: {}", said.trim()))
    }

    /// Of one hack, if it has a script. Its process is gone after it.
    fn stop(&mut self, id: &str) {
        if !self.place.init(id).exists() {
            return;
        }
        let name = place::service_name(id);
        if let Err(e) = self.push.act(&name, "stop") {
            log::line(&e);
        }
        self.push.await_exit(&name);
    }

    /// Of the boot. `add` false: takes them out.
    fn links(&mut self, id: &str, add: bool) -> Result<(), String> {
        const ADD: &str = "if command -v update-rc.d; then update-rc.d $S defaults || true
            else for N in 2 3 4 5; do ln -sf /etc/init.d/$S /etc/rc$N.d/S99$S; done; fi";
        const REMOVE: &str = "if command -v update-rc.d; then update-rc.d -f $S remove || true
            else rm -f /etc/rc*.d/*$S; fi";
        let text = if add { ADD } else { REMOVE };
        let done = self.push.sh(text, &[("S", &place::service_name(id))]);
        done.map(drop)
            .map_err(|(how, said)| format!("start at boot: {how}: {}", said.trim()))
    }
}
