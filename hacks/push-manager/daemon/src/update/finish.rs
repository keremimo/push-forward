//! The helper that restarts the services after a swap, and the look back at the next start.
//!
//! Push Manager starts it apart from itself, then goes on. It stops and starts push-catalog and
//! push-manager, waits for the new push-manager to answer with the new version, and puts the old files
//! back if it does not. It must not depend on the old push-manager, which it ends.

use super::Setup;
use super::swap::{self, PENDING, Pending, STAGING, not_back};
use crate::folders::go_text;
use crate::https::Client;
use crate::short::output;
use crate::{clock, log, whole};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

/// Word in the command line of the helper. Push Managers of all versions look for it.
pub const FINISH: &str = "-finish-update";
/// More for Go's main: it hands over to this program.
pub const IN_RUST: &str = "-finish-in-rust";
pub const RESULT: &str = "last_result.json";

const MANAGER: &str = "push-hack-push-manager";
const CATALOG: &str = "push-hack-push-catalog";
const MANAGER_URL: &str = "http://127.0.0.1:7701/api/status";
const CATALOG_URL: &str = "http://127.0.0.1:7702/api/installed";

/// How long a service has to answer.
const HEALTH_WAIT: Duration = Duration::from_secs(30);
/// It must still answer after this.
const STABLE: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(500);
/// For one run of a service script. Go waited for ever.
const SCRIPT_WAIT: Duration = Duration::from_secs(120);

/// How the last update ended. The page and the screen show it once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    /// The version that we tried.
    pub version: String,
    pub from: String,
    pub error: String,
    pub at: Option<SystemTime>,
    /// The Remote Script PushHack is new. Live loads it at its next start: we never restart Live.
    pub script: bool,
}

impl Outcome {
    pub fn load(dir: &Path) -> Option<Outcome> {
        let all = whole::read(&dir.join(RESULT), 1 << 20).ok()?;
        let all: Value = serde_json::from_slice(&all).ok()?;
        all.as_object()?;
        let text = |key: &str| match &all[key] {
            Value::Null => Some(String::new()),
            value => value.as_str().map(Into::into),
        };
        let yes = |key: &str| match &all[key] {
            Value::Null => Some(false),
            value => value.as_bool(),
        };
        Some(Outcome {
            ok: yes("ok")?,
            version: text("version")?,
            from: text("from")?,
            error: text("error")?,
            at: clock::read(&text("at")?),
            script: yes("script_changed")?,
        })
    }

    pub fn json(&self) -> Value {
        json!({
            "ok": self.ok,
            "version": self.version,
            "from": self.from,
            "error": self.error,
            "at": self.at.map_or(clock::NEVER.into(), clock::write),
            "script_changed": self.script,
        })
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        let text = go_text(&self.json(), 2);
        whole::write(&dir.join(RESULT), text.as_bytes()).map_err(|e| e.to_string())
    }

    /// The user has seen it.
    pub fn clear(dir: &Path) {
        let _ = fs::remove_file(dir.join(RESULT));
    }
}

/// The services of the system. Tests have their own.
pub trait Services {
    /// Its version, if it says one.
    fn health(&mut self, url: &str) -> Result<String, String>;
    fn act(&mut self, name: &str, action: &str) -> Result<(), String>;
    /// Until the process that `stop` has ended is gone.
    fn await_exit(&mut self, name: &str);
    fn is_alive(&self, name: &str) -> bool;
    /// Since any moment. Not the date: that jumps when a network comes.
    fn clock(&self) -> Duration;
    fn sleep(&mut self, time: Duration);
}

/// Restarts what changed and checks it. Ok: the new version runs. Err: the old one is back, or as much
/// of it as goes. The result is written either way. A kill leaves the record for `recover`.
pub fn finish(dir: &Path, services: &mut dyn Services) -> Result<(), String> {
    let pending = Pending::load(dir).map_err(|e| format!("no update to finish: {e}"))?;
    let pending = Pending {
        helper: std::process::id() as i32,
        ..pending
    };
    pending.save(dir)?;
    let (target, from) = (&pending.target, &pending.from);
    let mut outcome = Outcome {
        version: target.clone(),
        from: from.clone(),
        ..Outcome::default()
    };
    let Err(e) = restart(services, &pending, target) else {
        log::line(&format!("update to {target} works"));
        outcome.ok = true;
        outcome.script = pending.script;
        outcome.at = Some(SystemTime::now());
        outcome.save(dir)?;
        return fs::remove_file(dir.join(PENDING)).map_err(|e| e.to_string());
    };
    log::line(&format!(
        "update to {target} failed: {e}. Putting {from} back."
    ));
    let back = swap::restore(&pending);
    let old = restart(services, &pending, from);
    outcome.error = e.clone();
    if let Err(why) = &back {
        outcome.error += &not_back(why);
    }
    if let Err(why) = old {
        outcome.error += &format!("; the old version did not come back either: {why}");
        log::line(&format!("ROLLBACK FAILED: {why}"));
    }
    outcome.at = Some(SystemTime::now());
    // old files are not all back: the record stays for `recover`
    if outcome.save(dir).is_ok() && back.is_ok() {
        let _ = fs::remove_file(dir.join(PENDING));
    }
    Err(e)
}

/// `want`: what push-manager must say.
fn restart(services: &mut dyn Services, pending: &Pending, want: &str) -> Result<(), String> {
    if pending.catalog {
        again(services, CATALOG).map_err(|e| format!("push-catalog: {e}"))?;
        let up = await_health(services, CATALOG_URL, "", CATALOG);
        up.map_err(|e| format!("push-catalog did not come back: {e}"))?;
    }
    if pending.manager {
        again(services, MANAGER).map_err(|e| format!("push-manager: {e}"))?;
        let up = await_health(services, MANAGER_URL, want, MANAGER);
        up.map_err(|e| format!("push-manager did not come back as {want}: {e}"))?;
    }
    Ok(())
}

fn again(services: &mut dyn Services, name: &str) -> Result<(), String> {
    log::line(&format!("restarting {name}"));
    services.act(name, "stop")?;
    services.await_exit(name);
    services.act(name, "start")
}

/// Asks until it answers, then once more after `STABLE`: so a crash loop is seen. Not running at two
/// looks in a row, after a first second to start: it has crashed, no need to wait longer.
fn await_health(
    services: &mut dyn Services,
    url: &str,
    want: &str,
    name: &str,
) -> Result<(), String> {
    let ask = |services: &mut dyn Services| match services.health(url) {
        Ok(version) if want.is_empty() || version == want => Ok(()),
        Ok(version) => Err(format!("it reports {version:?}")),
        Err(e) => Err(e),
    };
    let start = services.clock();
    let mut dead = 0;
    loop {
        if services.clock() - start >= Duration::from_secs(1) {
            dead = if services.is_alive(name) { 0 } else { dead + 1 };
            if dead >= 2 {
                return Err(format!("{name} stopped right after it started"));
            }
        }
        let why = match ask(services) {
            Ok(()) => {
                services.sleep(STABLE);
                match ask(services) {
                    Ok(()) => return Ok(()),
                    Err(e) => format!("it stopped again: {e}"),
                }
            }
            Err(e) => e,
        };
        if services.clock() - start >= HEALTH_WAIT {
            return Err(why);
        }
        services.sleep(TICK);
    }
}

/// At the start of push-manager. A record whose helper is gone is an update that was cut off (power,
/// kill). What runs says how it ended, see `swap::restore`. A helper that lives has the record: false,
/// nothing is touched.
pub fn recover(setup: &Setup, proc: &Path) -> bool {
    let (dir, running) = (&setup.dir, &setup.installed);
    let record = dir.join(PENDING);
    let p = match Pending::load(dir) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // cut before the first swap, or no update
            if dir.join(STAGING).exists() {
                sweep(setup);
            }
            return true;
        }
        Err(e) => {
            // no names in it, so nothing to put back
            let kept = format!("Kept as {PENDING}.bad");
            log::line(&format!("update: {PENDING} cannot be read: {e}. {kept}"));
            if fs::rename(&record, swap::beside(&record, ".bad")).is_err() {
                let _ = fs::remove_file(&record);
            }
            return true;
        }
    };
    let (target, from) = (&p.target, &p.from);
    if is_helper(proc, p.helper) {
        let who = format!("the helper (pid {}) still works on it", p.helper);
        log::line(&format!("update to {target}: {who}"));
        return false;
    }
    if running != from && running != target {
        // install.sh was here. Its files are newer than our .prev
        let what = format!("old record of {from} to {target} dropped");
        log::line(&format!("update: {what}, {running:?} runs"));
        let _ = fs::remove_file(&record);
        return true;
    }
    let mut outcome = Outcome {
        ok: running == target,
        version: target.clone(),
        from: from.clone(),
        at: Some(setup.machine.now()),
        ..Outcome::default()
    };
    if !outcome.ok {
        outcome.error = format!("the update was cut off; push-manager runs {running}");
        if let Err(why) = swap::restore(&p) {
            outcome.error += &not_back(&why);
            let _ = outcome.save(dir);
            return true; // the record stays: the next start tries again
        }
    }
    let _ = outcome.save(dir);
    let _ = fs::remove_file(&record);
    sweep(setup);
    true
}

/// What a swap that was cut off leaves. staging last: it says that the rest may be there.
fn sweep(setup: &Setup) {
    for (_, dest) in &setup.targets {
        let _ = fs::remove_file(swap::beside(dest, ".new"));
    }
    let _ = swap::remove_all(&setup.dir.join(STAGING));
}

/// A number alone is not enough, after a reboot somebody else has it. Command line cannot be read: yes,
/// do not work against a helper.
fn is_helper(proc: &Path, number: i32) -> bool {
    let Some(pid) = Some(number).filter(|n| *n > 0).and_then(Pid::from_raw) else {
        return false;
    };
    if matches!(test_kill_process(pid), Err(e) if e != Errno::PERM) {
        return false;
    }
    match fs::read(proc.join(number.to_string()).join("cmdline")) {
        Ok(line) => line.windows(FINISH.len()).any(|w| w == FINISH.as_bytes()),
        Err(_) => true,
    }
}

/// The program as the helper. `args`: from the first after our own name. None: it is none.
pub fn main(args: &[OsString]) -> Option<i32> {
    if args.first()? != FINISH {
        return None;
    }
    log::set_name("update");
    let dir = match args {
        [_, flag, dir] if flag == "-update-dir" => PathBuf::from(dir),
        _ => {
            log::line("finish-update: no update folder");
            return Some(2);
        }
    };
    Some(match finish(&dir, &mut System::new()) {
        Ok(()) => 0,
        Err(e) => {
            log::line(&format!("finish-update: {e}"));
            1
        }
    })
}

/// The real services.
struct System {
    init: PathBuf,
    run: PathBuf,
    client: Client,
    start: Instant,
    /// Read before "stop": the script removes the file.
    stopped: HashMap<String, Pid>,
}

impl System {
    fn new() -> System {
        System {
            init: "/etc/init.d".into(),
            run: "/var/run".into(),
            client: Client::new("push-manager".into()),
            start: Instant::now(),
            stopped: HashMap::new(),
        }
    }

    fn number(&self, name: &str) -> Option<Pid> {
        let text = fs::read_to_string(self.run.join(format!("{name}.pid"))).ok()?;
        Pid::from_raw(text.trim().parse().ok().filter(|n| *n > 0)?)
    }
}

impl Services for System {
    fn health(&mut self, url: &str) -> Result<String, String> {
        let answer = self.client.get(url, &[], Duration::from_secs(3))?;
        if answer.status != 200 {
            return Err(format!("answered {}", answer.status));
        }
        let body = answer.all(1 << 20).unwrap_or_default();
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        Ok(body["hack_version"].as_str().unwrap_or_default().into())
    }

    fn act(&mut self, name: &str, action: &str) -> Result<(), String> {
        if action == "stop" {
            match self.number(name) {
                Some(number) => _ = self.stopped.insert(name.into(), number),
                None => _ = self.stopped.remove(name),
            }
        }
        let mut command = Command::new(self.init.join(name));
        command.arg(action);
        let done = output(command, true, SCRIPT_WAIT);
        done.map(drop)
            .map_err(|(how, said)| format!("{name} {action}: {how}: {}", said.trim()))
    }

    fn await_exit(&mut self, name: &str) {
        let Some(number) = self.stopped.get(name).copied() else {
            return;
        };
        for _ in 0..80 {
            if test_kill_process(number).is_err() {
                return;
            }
            sleep(Duration::from_millis(100));
        }
        let number_ = number.as_raw_nonzero();
        log::line(&format!(
            "{name} (pid {number_}) did not exit in 8 s; killing it"
        ));
        let _ = kill_process(number, Signal::KILL);
        sleep(Duration::from_millis(300));
    }

    fn is_alive(&self, name: &str) -> bool {
        self.number(name)
            .is_some_and(|n| test_kill_process(n).is_ok())
    }

    fn clock(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&mut self, time: Duration) {
        sleep(time);
    }
}

#[cfg(test)]
#[path = "tests/finish.rs"]
mod tests;
