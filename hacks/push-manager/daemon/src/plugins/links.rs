//! The live link: `plugin-link` (crates/plugin-link) in front of a plugin, so that its window in the
//! page edits the one in Live. A switch for each plugin, off at first.
//!
//!     .vst3/X          what Live loads: the plugin, or ours
//!     .vst3-linked/X   ours, ready to go in, or the plugin while ours is in
//!     .vst3-linked/X.new   a newer one of ours
//!     links.json       the switches
//!
//! In and out is one step: the two change places (RENAME_EXCHANGE), only while Live is stopped. So a cut
//! leaves the one or the other, and the disk alone says which. The folder is not below push-hack: ours
//! needs only itself and the plugin, so a Push without Push Manager still plays it.

use super::apply::join;
use super::bundles::exists;
use super::disk::{self, Clock, Done, Fault, enter, hash_but, new_name, path_in, top};
use super::state::{READY, State};
use super::store::Store;
use crate::files::place::{Folder, Kind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const SWITCHES: &str = "links.json";
/// Ours, as crates/plugin-link/build.sh built it. In our program, so a release and an update have it.
#[cfg(not(test))]
const PROGRAM: &[u8] = include_bytes!("plugin-link.so");
/// In our bundle, beside the program. The plugin's program, the folder of the sockets, and the hash of
/// all other files in our bundle. Ours reads the first two lines.
const WHERE: &str = "link.txt";
const PROGRAMS: &str = "Contents/x86_64-linux";
const NEW: &str = ".new";
/// Sockets: gone at a boot. Ours makes it.
const SOCKETS: &str = "/tmp/push-link";
/// The racks look for these in a bundle, and the store for the last: it marks a Windows plugin.
const SAME: [&str; 4] = [
    "livedevice.json",
    "Resources/livedevice.json",
    "Contents/Resources/livedevice.json",
    "Contents/push-hack-windows",
];

/// For the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// Of the bundle, with its end.
    pub bundle: String,
    /// The switch. Not the same as `is_in`: Live must restart.
    pub on: bool,
    pub is_in: bool,
}

/// The folder where the devices of this plugin wait for a window: link-PID-NO.sock.
pub fn sockets(bundle: &str) -> PathBuf {
    let hash = disk::hex(Sha256::new_with_prefix(bundle));
    Path::new(SOCKETS).join(&hash[..16])
}

/// Both folders, open.
struct Two {
    vst3: Folder,
    linked: Folder,
}

/// One of ours, before it is on the disk.
struct New {
    /// Path in the bundle, and data.
    files: Vec<(String, Vec<u8>)>,
    text: String,
}

/// From a folder down to "a/b".
fn walk(from: Folder, path: &str) -> Done<Folder> {
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    parts.try_fold(from, |at, part| enter(&at, part))
}

/// `link.txt` of the bundle, if all of the bundle is as we made it. None: not ours, never touch it.
fn ours(folder: &Folder, name: &str) -> Done<Option<String>> {
    let read = || {
        let at = walk(enter(folder, name)?, PROGRAMS)?;
        let text = String::from_utf8_lossy(&disk::read(&at, WHERE.as_ref())?).into_owned();
        let hash = hash_but(folder, name.as_ref(), WHERE, Clock(None))?;
        Ok((text.lines().nth(2) == Some(&hash)).then_some(text))
    };
    match read() {
        Err(Fault::Gone(_) | Fault::Odd(_)) => Ok(None),
        read => read,
    }
}

fn is_ours(folder: &Folder, name: &str) -> Done<bool> {
    ours(folder, name).map(|text| text.is_some())
}

/// The program that `link.txt` names is in this bundle: else ours would not find it.
fn has_program(folder: &Folder, bundle: &str, text: &str) -> Done<bool> {
    let program = Path::new(text.lines().next().unwrap_or_default()).file_name();
    let there = |program| {
        let at = walk(enter(folder, bundle)?, PROGRAMS)?;
        disk::there(&at, program)
    };
    match program.map_or(Ok(false), there) {
        Err(Fault::Gone(_) | Fault::Odd(_)) => Ok(false),
        there => there,
    }
}

/// There, and not ours.
fn is_plugin(folder: &Folder, name: &str) -> Done<bool> {
    Ok(disk::there(folder, name)? && !is_ours(folder, name)?)
}

/// The name of its program: like the bundle, else the only one.
fn program(folder: &Folder, bundle: &str) -> Done<String> {
    let at = walk(enter(folder, bundle)?, PROGRAMS)?;
    let names = at.names().map_err(|e| disk::fault(bundle.as_ref(), e))?;
    let files = names.into_iter().filter(|(_, kind)| *kind == Kind::File);
    let mut all: Vec<_> = files
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    all.retain(|name| name.ends_with(".so"));
    let like = format!("{}.so", bundle.trim_end_matches(".vst3"));
    match &all[..] {
        [one] => Ok(one.clone()),
        all if all.contains(&like) => Ok(like),
        _ => Err(Fault::Odd(format!("{bundle} has no program for the Push"))),
    }
}

impl Store {
    fn linked_path(&self) -> PathBuf {
        let mut name = self.paths.vst3.file_name().unwrap_or_default().to_owned();
        name.push("-linked");
        self.paths.vst3.with_file_name(name)
    }

    /// None: nobody has used a switch yet.
    fn two(&self) -> Done<Option<Two>> {
        let linked = match top(&self.linked_path()) {
            Err(Fault::Gone(_)) => return Ok(None),
            linked => linked?,
        };
        let vst3 = top(&self.paths.vst3)?;
        Ok(Some(Two { vst3, linked }))
    }

    fn make_two(&self) -> Done<Two> {
        let path = self.linked_path();
        let (Some(at), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(Fault::Odd(format!("{} is not a folder", path.display())));
        };
        let linked = self.disk.make_for_user(&top(at)?, name, &self.tmp()?)?.0;
        let vst3 = top(&self.paths.vst3)?;
        Ok(Two { vst3, linked })
    }

    fn switches(&self) -> Result<BTreeSet<String>, String> {
        let data = match top(&self.paths.dir).and_then(|dir| disk::read(&dir, SWITCHES.as_ref())) {
            Err(Fault::Gone(_)) => return Ok(BTreeSet::new()),
            data => data?,
        };
        let all: Value = serde_json::from_slice(&data).map_err(|e| format!("{SWITCHES}: {e}"))?;
        let names = all["on"].as_array().into_iter().flatten();
        Ok(names.filter_map(|n| n.as_str().map(String::from)).collect())
    }

    fn save_switches(&self, on: &BTreeSet<String>) -> Done {
        let data = json!({ "on": on }).to_string();
        self.disk
            .write(&top(&self.paths.dir)?, SWITCHES, data.as_bytes())
    }

    /// A switch was turned after the last restart of Live.
    pub fn links_wait(&self) -> bool {
        let there = |link: &Link| exists(self.paths.vst3.join(&link.bundle));
        self.links().is_ok_and(|all| {
            let mut all = all.iter();
            all.any(|link| link.on != link.is_in && there(link))
        })
    }

    /// The bundle is out while Windows plugins are off, and comes back.
    fn is_aside(&self, bundle: &str) -> bool {
        exists(path_in(&self.staged, bundle))
    }

    /// Turns the switch of a bundle in the plugin folder ("X.vst3"). It works at the next restart of
    /// Live. Live can run: this only writes beside.
    pub fn set_link(&self, bundle: &str, on: bool) -> Result<(), String> {
        let _mine = self.take();
        let mut all = self.switches()?;
        if on {
            if !super::bundles::is_bundle(bundle) || bundle.contains('/') {
                return Err(format!("{bundle} is not a plugin"));
            }
            let two = self.make_two()?;
            if !disk::there(&two.vst3, bundle)? {
                return Err(format!("{bundle} is not in the plugin folder"));
            }
            self.prepare(&two, bundle)?;
        }
        let new = match on {
            true => all.insert(bundle.into()),
            false => all.remove(bundle),
        };
        match new {
            true => Ok(self.save_switches(&all)?),
            false => Ok(()),
        }
    }

    /// All switches that are on, and all plugins that ours stands in front of.
    pub fn links(&self) -> Result<Vec<Link>, String> {
        let on = self.switches()?;
        let two = self.two()?;
        let mut all = on.clone();
        if let Some(two) = &two {
            all.extend(self.linked_names(two)?);
        }
        let link = |bundle: String| {
            let is_in = match &two {
                Some(two) => is_ours(&two.vst3, &bundle)?,
                None => false,
            };
            Ok(Link {
                on: on.contains(&bundle),
                is_in,
                bundle,
            })
        };
        all.into_iter().map(link).collect()
    }

    /// Where the maker's own bundle is now: for the window, which loads it too.
    pub fn real_bundle(&self, bundle: &str) -> Result<PathBuf, String> {
        let linked = match self.two()? {
            Some(two) => is_ours(&two.vst3, bundle)?,
            None => false,
        };
        Ok(match linked {
            true => self.linked_path().join(bundle),
            false => self.paths.vst3.join(bundle),
        })
    }

    /// Where the bundle can be, in Live's folder and behind the link.
    pub fn places(&self, bundle: &str) -> [PathBuf; 2] {
        [
            self.paths.vst3.join(bundle),
            self.linked_path().join(bundle),
        ]
    }

    /// Bundles in the folder beside.
    fn linked_names(&self, two: &Two) -> Done<Vec<String>> {
        let names = two
            .linked
            .names()
            .map_err(|e| disk::fault("linked".as_ref(), e))?;
        let names = names
            .into_iter()
            .filter_map(|(name, _)| name.into_string().ok());
        Ok(names
            .filter(|name| super::bundles::is_bundle(name))
            .collect())
    }

    /// The maker's bundle that ours stands in front of has this hash. None: ours is not there.
    pub(super) fn same_linked(&self, name: &OsStr, hash: &str, clock: Clock) -> Done<Option<bool>> {
        let (Some(two), Some(text)) = (self.two()?, name.to_str()) else {
            return Ok(None);
        };
        match is_ours(&two.vst3, text)? {
            true => disk::same_tree(&two.linked, name, hash, clock).map(Some),
            false => Ok(None),
        }
    }

    /// Makes ours for this plugin, beside it. Nothing to do: it is there, and of this release.
    fn prepare(&self, two: &Two, bundle: &str) -> Done {
        let in_place = ours(&two.vst3, bundle)?;
        let (real, target) = match in_place {
            Some(_) => (&two.linked, format!("{bundle}{NEW}")),
            None => (&two.vst3, bundle.to_owned()),
        };
        if in_place.is_some() && !is_plugin(&two.linked, bundle)? {
            return Err(Fault::Gone(format!(
                "the plugin behind the link is missing: {bundle}"
            )));
        }
        let waits = ours(&two.linked, &target)?;
        if waits.is_none() && disk::there(&two.linked, &target)? {
            let path = self.linked_path().join(&target);
            return Err(Fault::Odd(format!(
                "{}: something else is there",
                path.display()
            )));
        }
        let new = self.plan_link(real, bundle)?;
        let good = |text: &Option<String>| text.as_ref() == Some(&new.text);
        if good(&waits) {
            return Ok(());
        }
        if waits.is_some() {
            self.drop_ours(two, &target)?;
        }
        if good(&in_place) {
            return Ok(());
        }
        let (tmp, made) = (self.tmp()?, new_name("link-"));
        let done = self.build(&tmp, &made, &new).and_then(|()| {
            self.disk.rename(&tmp, &made, &two.linked, &target)?;
            self.disk.sync(&two.linked)
        });
        if done.is_err() {
            let _ = self.disk.remove_tree(&tmp, &made);
        }
        done
    }

    /// Through tmp/: a cut in the middle must not leave half of it here, where nobody knows it as ours.
    fn drop_ours(&self, two: &Two, name: &str) -> Done {
        let (tmp, gone) = (self.tmp()?, new_name("link-"));
        self.disk.rename(&two.linked, name, &tmp, &gone)?;
        self.disk.remove_tree(&tmp, &gone)
    }

    fn plan_link(&self, real: &Folder, bundle: &str) -> Done<New> {
        let program = program(real, bundle)?;
        #[cfg(not(test))]
        let own = PROGRAM.to_vec();
        #[cfg(test)]
        let own = disk::read(&top(&self.paths.dir)?, "plugin-link.so".as_ref())?;
        let mut files = vec![(format!("{PROGRAMS}/{program}"), own)];
        for path in SAME {
            let (at, name) = path.rsplit_once('/').unwrap_or(("", path));
            let data = walk(enter(real, bundle)?, at).and_then(|at| disk::read(&at, name.as_ref()));
            match data {
                Err(Fault::Gone(_) | Fault::Odd(_)) => {}
                data => files.push((path.into(), data?)),
            }
        }
        let hash = |(path, data): &(String, Vec<u8>)| {
            (path.clone(), disk::hex(Sha256::new_with_prefix(data)))
        };
        let hash = disk::hash_all(files.iter().map(hash).collect());
        let at = self
            .linked_path()
            .join(bundle)
            .join(PROGRAMS)
            .join(&program);
        let text = format!("{}\n{}\n{hash}\n", at.display(), sockets(bundle).display());
        Ok(New { files, text })
    }

    /// As tmp/`made`, on the disk.
    fn build(&self, tmp: &Folder, made: &str, new: &New) -> Done {
        let make = |at: &Folder, name: &str| {
            let made = self.disk.make_for_user(at, name.as_ref(), tmp);
            made.map(|(folder, _)| folder)
        };
        let all = make(tmp, made)?;
        let text = (format!("{PROGRAMS}/{WHERE}"), new.text.clone().into_bytes());
        for (path, data) in new.files.iter().chain([&text]) {
            let (at, name) = path.rsplit_once('/').unwrap_or(("", path));
            let mut folders = vec![enter(tmp, made)?];
            for part in at.split('/').filter(|part| !part.is_empty()) {
                let next = make(&folders[folders.len() - 1], part)?;
                folders.push(next);
            }
            self.disk.write(&folders[folders.len() - 1], name, data)?;
            for folder in folders.iter().rev().skip(1) {
                self.disk.sync(folder)?;
            }
        }
        self.disk.sync(&all)
    }

    /// Live is stopped, before plugins change: ours goes out where the switch is off, and for a plugin
    /// that a change is waiting for. Then `links_in`. Err: change no plugin.
    pub(super) fn links_out(&self, state: &State, until: Clock) -> Done {
        let Some(two) = self.two()? else {
            return Ok(());
        };
        let on = self.switches().map_err(Fault::Failed)?;
        let no_windows = !self.switch().on;
        let waits = state
            .plugins
            .iter()
            .filter(|p| p.phase != READY || !p.drop.is_empty() || no_windows && self.is_windows(p));
        let waits = waits.flat_map(|p| p.bundles.keys().chain(&p.drop));
        let waits: BTreeSet<&str> = waits.map(|path| disk::base(path)).collect();
        let mut moved = false;
        for name in self.linked_names(&two)? {
            if on.contains(&name) && !waits.contains(&name[..]) || !is_plugin(&two.linked, &name)? {
                continue;
            }
            until.late()?;
            if is_ours(&two.vst3, &name)? {
                self.disk.exchange(&two.linked, &name, &two.vst3, &name)?;
                moved = true;
            } else if !disk::there(&two.vst3, &name)? {
                self.disk.rename(&two.linked, &name, &two.vst3, &name)?; // somebody deleted ours
                moved = true;
            } // else the user has put another one there: both stay
        }
        self.sync_two(&two, moved)
    }

    /// Live is stopped, after plugins changed: ours goes in where the switch is on.
    pub(super) fn links_in(&self, until: Clock) -> Done {
        let Some(two) = self.two()? else {
            return Ok(());
        };
        let mut moved = false;
        for name in self.switches().map_err(Fault::Failed)? {
            let new = format!("{name}{NEW}");
            let (from, real) = match is_ours(&two.vst3, &name)? {
                true => (&new, &two.linked),
                false => (&name, &two.vst3),
            };
            // nothing there: the plugin is gone, or was moved by hand
            if !disk::there(&two.vst3, &name)? {
                continue;
            }
            let Some(text) = ours(&two.linked, from)? else {
                continue;
            };
            // the user can have put another version there, with another program in it
            if has_program(real, &name, &text)? {
                until.late()?;
                self.disk.exchange(&two.linked, from, &two.vst3, &name)?;
                moved = true;
            }
        }
        self.sync_two(&two, moved)
    }

    fn sync_two(&self, two: &Two, moved: bool) -> Done {
        if !moved {
            return Ok(());
        }
        self.disk.sync(&two.vst3)?;
        self.disk.sync(&two.linked)
    }

    /// Live runs: ours goes from the folder beside where nobody wants it, and a newer one gets ready. Who
    /// calls it has the store.
    pub(super) fn tidy_links(&self) -> Result<(), String> {
        let Some(two) = self.two()? else {
            return Ok(());
        };
        let mut on = self.switches()?;
        let before = on.len();
        let mut gone = Vec::new();
        for name in &on {
            let there = disk::there(&two.vst3, name)? || is_plugin(&two.linked, name)?;
            if !there && !self.is_aside(name) {
                gone.push(name.clone()); // the plugin was removed
            }
        }
        on.retain(|name| !gone.contains(name));
        if on.len() != before {
            self.save_switches(&on)?;
        }
        let mut done = Ok(());
        let names = two
            .linked
            .names()
            .map_err(|e| disk::fault("linked".as_ref(), e));
        for (name, _) in names? {
            let Some(name) = name.to_str() else { continue };
            let wanted = on.contains(name.strip_suffix(NEW).unwrap_or(name));
            if !wanted && is_ours(&two.linked, name)? {
                done = join(done, self.drop_ours(&two, name).map_err(String::from));
            }
        }
        for name in &on {
            if self.is_aside(name) && !disk::there(&two.vst3, name)? {
                continue;
            }
            let prepared = self
                .prepare(&two, name)
                .map_err(|e| format!("{name}: {}", String::from(e)));
            done = join(done, prepared);
        }
        done
    }
}
