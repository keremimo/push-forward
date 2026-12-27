//! the hacks that are there: list, on, off, repair, remove. Each writes its lines to `say` when
//! they happen. Err: at least one thing failed.
//!
//! An action can be cut at any point (TERM, power). So list and links first say what is wanted,
//! then come the slow parts: -repair and the next start of the Push do the rest.

use crate::file;
use crate::hack_json::{Binary, HackJson, trouble};
use crate::live_devices;
use crate::places::Places;
use crate::service::{self, Group};
use crate::web::Say;
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub mod install;
mod payload;

pub type Done = Result<(), ()>;

/// ^[a-z0-9][a-z0-9-]{0,63}$. Ids end up in paths.
pub fn valid_id(id: &str) -> bool {
    let good = |b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-');
    (1..=64).contains(&id.len()) && !id.starts_with('-') && id.bytes().all(good)
}

/// The base install, never in the list of hacks that are on.
pub fn is_core(id: &str) -> bool {
    matches!(id, "push-manager" | "push-display" | "push-catalog")
}

fn fail(say: Say, why: &str) -> Done {
    say(&format!("error: {why}"));
    Err(())
}

fn check(id: &str, say: Say) -> Done {
    if valid_id(id) {
        return Ok(());
    }
    fail(say, &format!("invalid id: {id}"))
}

/// Each folder with a valid name, and if it is on. Without a service there is nothing to be off.
pub fn installed(p: &Places) -> Vec<(String, bool)> {
    let all = fs::read_dir(p.hacks()).into_iter().flatten().flatten();
    let ids = all.filter(|e| e.path().is_dir());
    let ids = ids.filter_map(|e| e.file_name().into_string().ok());
    let mut ids: Vec<String> = ids.filter(|id| valid_id(id)).collect();
    ids.sort();
    let on = |id: &str| match p.script(id).is_file() {
        _ if is_half(p, id) => false,
        true => service::has_link(p, id),
        // never gets one: as the list says
        false if !is_core(id) && trouble(&p.hack(id)).is_some() => {
            let list = list(p, &mut |_| ()).ok().flatten();
            list.is_none_or(|l| l.iter().any(|i| i == id))
        }
        false => true,
    };
    ids.into_iter()
        .map(|id| (on(&id), id))
        .map(|(on, id)| (id, on))
        .collect()
}

/// Installed ones that are not core.
fn hacks(p: &Places) -> Vec<String> {
    let ids = installed(p).into_iter().map(|(id, _)| id);
    ids.filter(|id| !is_core(id)).collect()
}

// --- list of hacks that are on ---

/// Size of the list. No Push has so many hacks.
const LIST: u64 = 1 << 20;

/// Its lines. None: no list yet.
fn list(p: &Places, say: Say) -> Result<Option<Vec<String>>, ()> {
    lines(&p.list(), say)
}

fn lines(path: &Path, say: Say) -> Result<Option<Vec<String>>, ()> {
    if !path.is_file() {
        return Ok(None);
    }
    match file::read(path, LIST) {
        Ok(text) => {
            let text = String::from_utf8_lossy(&text);
            Ok(Some(text.lines().map(String::from).collect()))
        }
        Err(e) => fail(say, &format!("{}: {e}", path.display())).map(|()| None),
    }
}

fn write_list(p: &Places, ids: Vec<String>, say: Say) -> Done {
    write_lines(&p.list(), ids, say)
}

/// Sorted by bytes, each id once. On disk before and after the rename.
fn write_lines(path: &Path, mut ids: Vec<String>, say: Say) -> Done {
    ids.retain(|id| !id.is_empty());
    ids.sort();
    ids.dedup();
    let text: String = ids.iter().flat_map(|id| [id, "\n"]).collect();
    if file::read(path, LIST).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    service::replace(path, text.as_bytes(), 0o644)
        .or_else(|e| fail(say, &format!("{}: {e}", path.display())))
}

/// Makes a missing list from what is on now. Not one script for any hack with a binary: a system
/// update took them, links say nothing then, so no list, and repair turns all on. One hack
/// without a script (dev copy, install cut short) is no update: it counts as on.
pub fn remember(p: &Places, say: Say) -> Done {
    forget_done(p);
    if p.list().is_file() || !p.hacks().is_dir() {
        return Ok(());
    }
    let (on, sure) = on_now(p);
    if sure { write_list(p, on, say) } else { Ok(()) }
}

/// What is on, and if one can be sure of it.
fn on_now(p: &Places) -> (Vec<String>, bool) {
    let (mut on, mut binaries, mut scripts) = (Vec::new(), false, false);
    let mut unknown = false;
    for id in hacks(p) {
        if p.script(&id).is_file() {
            (binaries, scripts) = (true, true);
            if !service::has_link(p, &id) {
                continue;
            }
        } else {
            if !p.hack(&id).join("hack.json").is_file() {
                continue; // no hack
            }
            let Some(hack) = HackJson::load(&p.hack(&id)) else {
                unknown = true;
                continue;
            };
            if hack.binary() == Binary::None {
                continue;
            }
            binaries = true;
        }
        on.push(id);
    }
    (on, !unknown && (scripts || !binaries))
}

/// List follows the link.
fn record(p: &Places, id: &str, say: Say) -> Done {
    if is_core(id) {
        return Ok(());
    }
    remember(p, say)?;
    note(p, id, service::has_link(p, id), say)
}

/// Into the list or out of it, if there is one.
fn note(p: &Places, id: &str, on: bool, say: Say) -> Done {
    let Some(mut ids) = list(p, say)? else {
        return Ok(());
    };
    ids.retain(|i| i != id);
    if on {
        ids.push(id.into());
    }
    write_list(p, ids, say)
}

// --- hacks that an install has left half done ---

const HALF: &str = "only partly installed, install it again";

/// Old and new files can be mixed: it must not start. Has a link: the install was cut after its
/// last change, all is there.
pub fn is_half(p: &Places, id: &str) -> bool {
    let all = lines(&p.half(), &mut |_| ()).ok().flatten();
    all.is_some_and(|ids| ids.iter().any(|i| i == id)) && !service::has_link(p, id)
}

/// Marked and with a link: before that link goes, else they count as half ones.
fn forget_done(p: &Places) {
    if p.half().exists() {
        let _ = mark_half(p, "", false, &mut |_| ());
    }
}

/// Before the first change, and after the last one. No file when there is none.
fn mark_half(p: &Places, id: &str, half: bool, say: Say) -> Done {
    let mut ids = lines(&p.half(), &mut |_| ())
        .ok()
        .flatten()
        .unwrap_or_default();
    ids.retain(|i| i != id && is_half(p, i));
    if half {
        ids.push(id.into());
    }
    if ids.is_empty() {
        return delete(&p.half(), say);
    }
    write_lines(&p.half(), ids, say)
}

// --- on and off ---

/// Own limit for each call. Core: none, a cut restart of push-display could leave Live stopped.
fn call(p: &Places, id: &str, action: &str, group: Group, say: Say) -> bool {
    let limit = (!is_core(id)).then_some(service::LIMIT);
    let out = service::call(p, id, action, limit, group);
    out.text.lines().for_each(say);
    out.ok
}

/// Links, then restart: start has no look at what runs already. Result: the restart's.
fn start(p: &Places, id: &str, group: Group, say: Say) -> bool {
    service::link(p, id);
    call(p, id, "restart", group, say)
}

/// A second after its start: has it ended already? Then its log says why. No failure: a broken
/// hack must not keep Push Manager's "hacks are off" for ever.
fn ended(p: &Places, id: &str, started: Instant) -> Option<String> {
    sleep(Duration::from_secs(1).saturating_sub(started.elapsed()));
    let gone = service::alive(p, id) == Some(false);
    gone.then(|| format!(">> {id}: ended right after its start, see its log"))
}

/// Lines of repair and resume in their order. "on" is known a second after a start only, so what
/// comes after one waits.
struct Lines<'a, 'b> {
    p: &'a Places,
    say: Say<'b>,
    waiting: VecDeque<Line>,
}

enum Line {
    Text(String),
    Started(String, Instant),
}

impl<'a, 'b> Lines<'a, 'b> {
    fn new(p: &'a Places, say: Say<'b>) -> Lines<'a, 'b> {
        let waiting = VecDeque::new();
        Lines { p, say, waiting }
    }

    fn say(&mut self, line: &str) {
        self.waiting.push_back(Line::Text(line.into()));
        self.flush(false);
    }

    fn flush(&mut self, wait: bool) {
        while let Some(line) = self.waiting.front() {
            match line {
                Line::Text(text) => (self.say)(text),
                Line::Started(_, at) if !wait && at.elapsed() < Duration::from_secs(1) => return,
                Line::Started(id, at) => {
                    let on = || format!(">> {id}: on");
                    (self.say)(&ended(self.p, id, *at).unwrap_or_else(on));
                }
            }
            self.waiting.pop_front();
        }
    }

    /// Starts a hack and says how it went.
    fn turn_on(&mut self, id: &str) -> Done {
        let up = start(self.p, id, Group::Callers, &mut |line| self.say(line));
        if !service::has_link(self.p, id) {
            self.say(&format!(">> {id}: could not be turned on"));
        } else if !up {
            self.say(&format!(">> {id}: did not start"));
        } else {
            let line = Line::Started(id.into(), Instant::now());
            self.waiting.push_back(line);
            return Ok(());
        }
        Err(())
    }

    /// Err: no service, and it has said so.
    fn make(&mut self, id: &str, binary: Binary) -> Done {
        let made = match binary {
            Binary::Is(b) => service::make(self.p, id, b).is_ok(),
            _ => false,
        };
        if made {
            return Ok(());
        }
        self.say(&format!(">> {id}: could not make its service"));
        Err(())
    }
}

// --- the three commands around a system update ---

/// The update has emptied /etc: each hack gets its script back, listed ones are turned on. No
/// list (from before there was one): all on. List first, so a repair cut short can run again.
pub fn repair(p: &Places, say: Say) -> Done {
    if !p.hacks().is_dir() {
        say(">> no add-ons installed");
        return Ok(());
    }
    if let Err(e) = fs::create_dir_all(p.logs()) {
        return fail(say, &format!("{}: {e}", p.logs().display()));
    }
    remember(p, say)?;
    let on = match list(p, say)? {
        Some(on) => on,
        None => {
            let mut all = hacks(p);
            all.retain(|id| {
                HackJson::load(&p.hack(id)).is_some_and(|h| h.binary() != Binary::None)
            });
            write_list(p, all.clone(), say)?;
            let names: String = all.iter().flat_map(|id| [" ", id]).collect();
            say(&format!(
                ">> no list of add-ons that were on — turning on all:{names}"
            ));
            all
        }
    };
    let mut done = Ok(());
    let mut lines = Lines::new(p, say);
    for id in hacks(p) {
        if !p.hack(&id).join("hack.json").is_file() {
            continue; // no hack
        }
        if is_half(p, &id) {
            lines.say(&format!(">> {id}: {HALF}"));
            continue;
        }
        let Some(hack) = HackJson::load(&p.hack(&id)) else {
            lines.say(&format!(">> {id}: skipped, cannot read hack.json"));
            continue;
        };
        if hack.binary() == Binary::None {
            continue;
        }
        if hack.binary() == Binary::Bad && !on.contains(&id) {
            lines.say(&format!(">> {id}: off")); // needs no service
        } else if lines.make(&id, hack.binary()).is_err() {
            done = Err(());
        } else if !on.contains(&id) {
            lines.say(&format!(">> {id}: off"));
        } else if lines.turn_on(&id).is_err() {
            done = Err(());
        }
    }
    lines.flush(true);
    done
}

/// Before a system update: each hack that is on goes off. The list stays, for resume and repair.
/// A half one has no link, but its old program can still run.
pub fn suspend(p: &Places, say: Say) -> Done {
    remember(p, say)?;
    let mut on = hacks(p);
    let runs = |id: &str| service::alive(p, id) == Some(true);
    on.retain(|id| service::has_link(p, id) || is_half(p, id) && runs(id));
    if on.is_empty() {
        return Ok(());
    }
    let Some(mut ids) = list(p, say)? else {
        let why = "cannot write down which add-ons are on (bad hack.json?): nothing stopped";
        return fail(say, why);
    };
    // on but not listed: list it first, or it stays off. listed but off stays
    ids.extend(on.iter().filter(|id| service::has_link(p, id)).cloned());
    write_list(p, ids, say)?;
    let mut done = Ok(());
    for id in on {
        // stop failed: keep the link, so a second suspend tries again
        let stopped = !p.script(&id).is_file() || call(p, &id, "stop", Group::Callers, say);
        if stopped && service::unlink(p, &id).is_ok() && !service::has_link(p, &id) {
            say(&format!(">> {id}: off"));
        } else {
            say(&format!(">> {id}: could not be turned off"));
            done = Err(());
        }
    }
    done
}

/// Listed hacks on again.
pub fn resume(p: &Places, say: Say) -> Done {
    let Some(ids) = list(p, say)? else {
        say(">> no list of add-ons that were on — nothing to turn on");
        return Ok(());
    };
    let mut done = Ok(());
    let mut lines = Lines::new(p, say);
    for id in ids.iter().flat_map(|line| line.split_whitespace()) {
        if !valid_id(id) || is_core(id) {
            continue;
        }
        if is_half(p, id) {
            lines.say(&format!(">> {id}: {HALF}"));
            continue;
        }
        if !p.script(id).is_file() {
            // listed, but never had a service
            if !p.hack(id).join("hack.json").is_file() {
                lines.say(&format!(">> {id}: skipped, no service and no hack.json"));
                continue;
            }
            let Some(hack) = HackJson::load(&p.hack(id)) else {
                lines.say(&format!(">> {id}: cannot read hack.json"));
                done = Err(());
                continue;
            };
            if hack.binary() == Binary::None {
                continue;
            }
            if lines.make(id, hack.binary()).is_err() {
                done = Err(());
                continue;
            }
        }
        if lines.turn_on(id).is_err() {
            done = Err(());
        }
    }
    lines.flush(true);
    done
}

// --- actions of the page ---

pub fn enable(p: &Places, id: &str, say: Say) -> Done {
    check(id, say)?;
    if id == "push-catalog" {
        // its restart stops this program for good. The other two are a way back
        return fail(say, "'push-catalog' is running already");
    }
    if is_half(p, id) {
        return fail(say, &format!("{id} is {HALF}"));
    }
    if !p.script(id).is_file() {
        let why = format!("add-on '{id}' has no service to enable — was it installed?");
        return fail(say, &why);
    }
    if !is_core(id) {
        let _ = note(p, id, true, &mut |_| ()); // record says what is wrong
    }
    let up = start(p, id, Group::Own, say);
    let started = Instant::now();
    if !up {
        say(&format!(">> {id}: did not start")); // on at the next start all the same
    }
    record(p, id, say)?;
    say(&format!(">> enabled {id}"));
    if up && let Some(line) = ended(p, id, started) {
        say(&line);
    }
    Ok(())
}

/// Off now and at the next start. Files and script stay. Also what repair and resume cannot turn
/// on: else they fail on it each time.
pub fn disable(p: &Places, id: &str, say: Say) -> Done {
    check(id, say)?;
    if is_core(id) {
        return fail(
            say,
            &format!(
                "'{id}' is part of the base install — disabling it from here could lock you out; use scripts/uninstall.sh if you really want it gone"
            ),
        );
    }
    let folder = p.hack(id).is_dir();
    if !folder && !service::has_link(p, id) {
        let ids = list(p, say)?.unwrap_or_default();
        if !ids.iter().any(|i| i == id) {
            return fail(say, &format!("add-on '{id}' is not installed"));
        }
    }
    let trouble = trouble(&p.hack(id));
    if trouble.is_none() && !p.script(id).is_file() && !is_half(p, id) {
        return fail(say, &format!("add-on '{id}' has no service to disable"));
    }
    let (mut listed, mut why) = (Ok(()), String::new());
    if trouble.is_some() && folder && !p.list().is_file() {
        // with no list repair turns all on, and nothing says that this one is off
        listed = write_list(p, on_now(p).0, &mut |line| why = line.into());
    }
    let (off, runs) = turn_off(p, id, say);
    if listed.is_err() && off.is_ok() {
        say(&why); // else turn_off has said it
    }
    if runs {
        let why = format!("{id}: still running. It stays off after the next start of your Push.");
        return fail(say, &why);
    }
    listed.and(off)?;
    if let Some(why) = trouble {
        say(&format!(">> {id}: {why}"));
    }
    say(&format!(">> disabled {id}"));
    Ok(())
}

/// Link and list, then stop. Gives if that worked, and if the hack still runs.
fn turn_off(p: &Places, id: &str, say: Say) -> (Done, bool) {
    forget_done(p);
    let unlinked = service::unlink(p, id).or_else(|e| fail(say, &e.to_string()));
    let recorded = record(p, id, say);
    let there = p.script(id).is_file();
    let stopped = there && call(p, id, "stop", Group::Own, say);
    let runs = !stopped && service::alive(p, id) == Some(true);
    (unlinked.and(recorded), runs)
}

/// Stops it and deletes it, with its entries in Push's browser and its Remote Script.
pub fn remove(p: &Places, id: &str, say: Say) -> Done {
    check(id, say)?;
    if is_core(id) {
        return fail(
            say,
            &format!("'{id}' is part of the base install — use scripts/uninstall.sh to remove it"),
        );
    }
    payload::mend(p, say);
    let (off, runs) = turn_off(p, id, say);
    if runs {
        let why = format!(
            "{id}: still running, so it was not removed. Restart your Push, then remove it."
        );
        return fail(say, &why);
    }
    off?;
    if let Some(hack) = HackJson::load(&p.hack(id)) {
        let gone = live_devices::remove(p, &hack, say);
        gone.or_else(|e| fail(say, &e.to_string()))?;
        remove_payload(p, &hack, say)?;
        // last: it lists the browser entries. Live still runs with the files that it has open
        if let Some(bundle) = live_devices::bundle(p, &hack) {
            delete(&bundle, say)?;
            say(">> removed its plugin. Restart Live, and it is gone from Push's browser");
        }
    }
    delete(&p.script(id), say)?;
    delete(&p.hack(id), say)?;
    mark_half(p, id, false, say)?;
    record(p, id, say)?;
    say(&format!(">> removed {id}"));
    Ok(())
}

/// install_path, a Remote Script. Any other folder could be named there, and we are root.
fn remove_payload(p: &Places, hack: &HackJson, say: Say) -> Done {
    let Some(path) = install_path(hack) else {
        return Ok(());
    };
    match own_folder(p, Path::new(&path)) {
        Some(name) => delete(&p.remote_scripts.join(name), say),
        None => {
            let shown = path.escape_debug(); // one line, whatever is in it
            say(&format!(
                ">> left {shown} alone: not a folder of an add-on in Remote Scripts"
            ));
            Ok(())
        }
    }
}

fn install_path(hack: &HackJson) -> Option<String> {
    match hack.get("install_path")? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()).filter(|s| !s.is_empty()),
        other => Some(other.to_string()),
    }
}

/// The name, if it is one folder right in Remote Scripts, and not ours.
fn own_folder<'a>(p: &Places, path: &'a Path) -> Option<&'a str> {
    let mut parts = path.strip_prefix(&p.remote_scripts).ok()?.components();
    match (parts.next()?, parts.next()) {
        (std::path::Component::Normal(name), None) => name.to_str().filter(|n| *n != "PushHack"),
        _ => None,
    }
}

/// File, link or folder with all in it. Links in it are not followed.
fn delete(path: &Path, say: Say) -> Done {
    let gone = match fs::symlink_metadata(path) {
        Ok(there) if there.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    let gone = gone.and_then(|()| path.parent().map_or(Ok(()), file::sync_folder));
    match gone {
        Err(e) if e.kind() != ErrorKind::NotFound => fail(say, &format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub mod tests;
