//! Makes the list of a plugin's presets, for the Preset knob (crates/plugin-link/src/presets.rs reads
//! it). A copy of the plugin that nobody sees or hears runs the search of the window program
//! (window/src/collect.rs), in a box where no file of the Push can change (lists-box.sh). The same for
//! every plugin: nothing here knows one.

use super::run::Report;
use super::screen::ready;
use super::{Windows, bundle_name};
use crate::log;
use crate::plugins::store::Store;
use crate::plugins::windows::is_windows;
use crate::run::{Stop, User};
use rustix::process::{Pid, Signal, kill_process_group};
use std::fs::{self, DirBuilder};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{DirBuilderExt, chown};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

/// As root, in a mount namespace of its own. Its own errors come first in what it says.
const BOX: &str = concat!("exec 2>&1\n", include_str!("lists-box.sh"));
/// The box could not be closed.
const OPEN: i32 = 3;
/// Beside our folder of plugins. The link in Live reads it by this path.
const LISTS: &str = "preset-lists";
/// The search writes here, as user ableton.
const MAKING: &str = ".making";
const NEW: &str = ".new";
const OLD: &str = ".old";
/// Sounds of one plugin at most, and seconds for the search. A sound takes 2 to 4 s.
const MOST: usize = 1000;
const LIMIT: u64 = 3600;
/// No word from the search for so long: it hangs.
const FROZEN: Duration = Duration::from_secs(60);
/// After its own limit.
const LATE: Duration = Duration::from_secs(120);
/// As in the link: lines of `names`, and bytes of one sound.
const NAMES: std::ops::RangeInclusive<usize> = 2..=4096;
const SOUND: u64 = 64 << 20;
const FREE: u64 = 1000 << 20;

/// What the page shows.
#[derive(Clone, Default)]
pub struct Making {
    pub plugin: String,
    pub step: String,
    pub found: u64,
    /// With `over`: why there is no list.
    pub error: String,
    pub over: bool,
}

impl Making {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "plugin": bundle_name(&self.plugin),
            "step": self.step,
            "found": self.found,
            "error": self.error,
            "over": self.over,
        })
    }
}

/// Ends its whole group when dropped.
struct Search(Child);

impl Drop for Search {
    fn drop(&mut self) {
        let _ = kill_process_group(Pid::from_child(&self.0), Signal::KILL);
        let _ = self.0.wait();
    }
}

/// How many sounds the knob has now. Err: for the user.
pub fn make(all: &Windows, store: &Store, plugin: &str, stop: &Stop) -> Result<usize, String> {
    let report: &Report = &|step, done, _| {
        all.with_list(|m| {
            if m.step != step {
                m.step = step.into();
            }
            m.found = done;
        });
    };
    let programs = ready(store, &all.owner.app.link, stop, report)?;
    let bundle = store.real_bundle(plugin)?;
    if is_windows(&bundle) {
        return Err("Windows plugins cannot be searched for presets yet.".into());
    }
    if super::run::available().is_some_and(|free| free < FREE) {
        return Err("The Push has not enough free memory for this now.".into());
    }
    let base = store.paths.dir.join(LISTS);
    let out = base.join(MAKING);
    let user = User::find("ableton").map_err(|e| e.to_string())?;
    let own = |e: std::io::Error| format!("{}: {e}", base.display());
    let _ = fs::remove_dir_all(&out); // of a search before, ours
    DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(&out)
        .map_err(own)?;
    chown(&out, Some(user.uid), Some(user.gid)).map_err(own)?;

    report("Looking for presets", 0, 0);
    let mut command = Command::new("unshare");
    command
        .args(["-m", "sh", "-c", BOX, "box"])
        .arg(&programs.ours)
        .arg(&programs.xvnc)
        .arg(&bundle)
        .arg(&out)
        .args([MOST.to_string(), LIMIT.to_string()])
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let child = command.spawn();
    let mut search = Search(child.map_err(|e| format!("The search cannot start: {e}"))?);
    let _on = stop.on({
        let pid = Pid::from_child(&search.0);
        move || {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    });
    let output = search.0.stdout.take().ok_or("no output")?;
    let (to, lines) = channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if to.send(line).is_err() {
                break;
            }
        }
    });
    let end = Instant::now() + Duration::from_secs(LIMIT) + LATE;
    let (mut class, mut said) = (String::new(), Vec::new());
    loop {
        let line = match lines.recv_timeout(FROZEN) {
            Ok(line) => line,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                return Err("The plugin does not answer any more. Live is not affected.".into());
            }
        };
        if stop.stopped() {
            return Err(String::new());
        }
        if Instant::now() > end {
            return Err("The search took too long.".into());
        }
        match line.split_once(' ') {
            _ if line == "alive" => {}
            Some(("class", hex)) => class = hex.into(),
            Some(("found", n)) => report("Looking for presets", n.parse().unwrap_or(0), 0),
            _ => {
                said.push(line);
                if said.len() > 8 {
                    said.remove(0);
                }
            }
        }
    }
    let code = search.0.wait().ok().and_then(|s| s.code());
    drop(search);
    if code != Some(0) {
        for line in &said {
            log::line(&format!("presets: {plugin}: {line}"));
        }
    }
    if code == Some(OPEN) {
        return Err("The Push could not protect its files, so the search did not start.".into());
    }
    let found = take(&out, &base, &class);
    let _ = fs::remove_dir_all(&out);
    match found {
        Ok(0) => Err("No way to step through this plugin's presets was found.".into()),
        found => found,
    }
}

/// From what the search left in `out` into the list of `class`, as files of our own: the search ran
/// as another user. 0: it found nothing, and an older list stays.
fn take(out: &Path, base: &Path, class: &str) -> Result<usize, String> {
    let is_file = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    let names = out.join("names");
    if !is_file(&names) {
        return Ok(0);
    }
    let hex = |c: char| c.is_ascii_digit() || ('A'..='F').contains(&c);
    if class.len() != 32 || !class.chars().all(hex) {
        return Err("The plugin did not say what it is.".into());
    }
    let own = |e: std::io::Error| format!("{}: {e}", base.display());
    let text = fs::read_to_string(&names).map_err(own)?;
    let count = text.lines().count();
    if !NAMES.contains(&count) {
        return Ok(0);
    }
    let (new, old, list) = (base.join(NEW), base.join(OLD), base.join(class));
    let _ = fs::remove_dir_all(&new);
    let _ = fs::remove_dir_all(&old);
    DirBuilder::new().mode(0o755).create(&new).map_err(own)?;
    for n in 0..count {
        let name = format!("{n}.state");
        let from = out.join(&name);
        let size = fs::symlink_metadata(&from).map_err(own)?;
        if !size.is_file() || size.len() > SOUND {
            return Err(format!("sound {n} of the search cannot be used"));
        }
        fs::write(new.join(&name), fs::read(&from).map_err(own)?).map_err(own)?;
    }
    fs::write(new.join("names"), text).map_err(own)?;
    // the names last, and the folder in one step: the link never sees half a list
    let had = fs::rename(&list, &old).is_ok();
    if let Err(e) = fs::rename(&new, &list) {
        if had {
            let _ = fs::rename(&old, &list);
        }
        return Err(own(e));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASS: &str = "0123456789ABCDEF0123456789ABCDEF";

    fn search(dir: &Path, names: &str, sounds: usize) -> (PathBuf, PathBuf) {
        let (out, base) = (dir.join("lists").join(MAKING), dir.join("lists"));
        fs::create_dir_all(&out).unwrap();
        if !names.is_empty() {
            fs::write(out.join("names"), names).unwrap();
        }
        for n in 0..sounds {
            fs::write(out.join(format!("{n}.state")), format!("sound {n}")).unwrap();
        }
        (out, base)
    }

    /// Gone when dropped.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("lists-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_found_list_replaces_the_old_one_whole() {
        let dir = Dir::new("whole");
        let (out, base) = search(dir.path(), "One\nTwo\n\n", 3);
        let list = base.join(CLASS);
        fs::create_dir_all(&list).unwrap();
        fs::write(list.join("7.state"), "old").unwrap();
        assert_eq!(take(&out, &base, CLASS), Ok(3));
        assert_eq!(
            fs::read_to_string(list.join("names")).unwrap(),
            "One\nTwo\n\n"
        );
        assert_eq!(fs::read_to_string(list.join("2.state")).unwrap(), "sound 2");
        assert!(!list.join("7.state").exists());
        assert!(!base.join(NEW).exists() && !base.join(OLD).exists());
    }

    #[test]
    fn nothing_found_leaves_the_old_list() {
        let dir = Dir::new("nothing");
        for names in ["", "Only one\n"] {
            let (out, base) = search(dir.path(), names, 1);
            let list = base.join(CLASS);
            fs::create_dir_all(&list).unwrap();
            fs::write(list.join("names"), "A\nB\n").unwrap();
            assert_eq!(take(&out, &base, CLASS), Ok(0));
            assert_eq!(fs::read_to_string(list.join("names")).unwrap(), "A\nB\n");
            fs::remove_dir_all(&out).unwrap();
        }
    }

    #[test]
    fn what_is_no_plain_file_is_never_read() {
        let dir = Dir::new("plain");
        let secret = dir.path().join("secret");
        fs::write(&secret, "of root").unwrap();
        // a sound that is a link to another file, a missing sound, a class that is a path
        let (out, base) = search(dir.path(), "One\nTwo\n", 1);
        std::os::unix::fs::symlink(&secret, out.join("1.state")).unwrap();
        assert!(take(&out, &base, CLASS).is_err());
        assert!(!base.join(CLASS).exists());
        fs::remove_file(out.join("1.state")).unwrap();
        assert!(take(&out, &base, CLASS).is_err());
        fs::write(out.join("1.state"), "x").unwrap();
        for class in ["", "../../../../etc", "0123456789abcdef0123456789abcdef"] {
            assert!(take(&out, &base, class).is_err(), "{class}");
        }
        fs::remove_file(out.join("names")).unwrap();
        std::os::unix::fs::symlink(&secret, out.join("names")).unwrap();
        assert_eq!(take(&out, &base, CLASS), Ok(0));
    }
}
