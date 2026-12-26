//! The live link: `plugin-link` (crates/plugin-link) in front of a plugin, so that its window in the
//! page edits the one in Live. On for each plugin that we installed, if nobody turned it off. Off for one
//! that the user copied by hand, if nobody turned it on.
//!
//!     .vst3/X          what Live loads: the plugin, or ours
//!     .vst3-linked/X   ours, ready to go in, or the plugin while ours is in
//!     .vst3-linked/X.new   a newer one of ours
//!     links.json       {"off": of ours, "on": copied by hand, "asked": turned, Live must restart}
//!
//! In and out is one step: the two change places (RENAME_EXCHANGE), only while Live is stopped. So a cut
//! leaves the one or the other, and the disk alone says which. The folder is not below push-hack: ours
//! needs only itself and the plugin, so a Push without Push Manager still plays it.

use super::apply::join;
use super::bundles::{exists, has_live_device, is_bundle};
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
/// In the folder beside, for the bridge of Windows plugins: a plugin behind ours may open its editor, when
/// ours asks for it. Live never gets one from ours. One in `.vst3` has no such file: no editor, as before.
const EDITORS: &str = "yabridge.toml";
const EDITORS_ON: &[u8] = b"[\"*\"]\neditor_enabled = true\n";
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
    /// Somebody turned the switch: the page says that Live must restart. Not for one that is on by itself.
    pub waits: bool,
}

/// Names of bundles.
type Names = BTreeSet<String>;

#[derive(Clone, Default, PartialEq)]
struct Switches {
    /// Stays when the plugin goes: installed again, it is still off.
    off: Names,
    /// Only for bundles that we did not install. Before, all that were on: the others go at the next save.
    on: Names,
    /// Turned since the last restart of Live.
    asked: Names,
}

impl Switches {
    /// `ours`: bundles that we installed.
    fn is_on(&self, ours: &Names, bundle: &str) -> bool {
        match ours.contains(bundle) {
            true => !self.off.contains(bundle),
            false => self.on.contains(bundle),
        }
    }
}

fn ours_in(state: &State) -> Names {
    let paths = state.plugins.iter().flat_map(|p| p.bundles.keys());
    paths.map(|path| disk::base(path).to_owned()).collect()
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

    fn switches(&self) -> Result<Switches, String> {
        let data = match top(&self.paths.dir).and_then(|dir| disk::read(&dir, SWITCHES.as_ref())) {
            Err(Fault::Gone(_)) => return Ok(Switches::default()),
            data => data?,
        };
        let all: Value = serde_json::from_slice(&data).map_err(|e| format!("{SWITCHES}: {e}"))?;
        let names = |key: &str| {
            let names = all[key].as_array().into_iter().flatten();
            names.filter_map(|n| n.as_str().map(String::from)).collect()
        };
        Ok(Switches {
            off: names("off"),
            on: names("on"),
            asked: names("asked"),
        })
    }

    fn save_switches(&self, all: &Switches, ours: &Names) -> Done {
        let on: Names = all.on.difference(ours).cloned().collect();
        let data = json!({ "off": all.off, "on": on, "asked": all.asked }).to_string();
        self.disk
            .write(&top(&self.paths.dir)?, SWITCHES, data.as_bytes())
    }

    /// Bundles that ours stands in front of, or comes. Never the device of a hack by itself.
    fn wanted(&self, all: &Switches, ours: &Names) -> Names {
        let is_device = |name: &String| {
            let staged = PathBuf::from(path_in(&self.staged, name));
            self.places(name)
                .iter()
                .chain([&staged])
                .any(|at| has_live_device(at))
        };
        let own = ours.difference(&all.off).filter(|name| !is_device(name));
        own.chain(all.on.difference(ours)).cloned().collect()
    }

    /// A switch was turned after the last restart of Live. Asked each second, so it hashes nothing.
    pub fn links_wait(&self) -> bool {
        let look = || {
            let (all, ours) = (self.switches()?, ours_in(&*self.look()?));
            let mut names = all.off.iter().chain(&all.on).chain(&all.asked);
            Ok::<_, String>(names.any(|name| self.link_waits(&all, &ours, name)))
        };
        look().unwrap_or(false)
    }

    fn link_waits(&self, all: &Switches, ours: &Names, bundle: &str) -> bool {
        let (on, is_in) = (all.is_on(ours, bundle), self.looks_in(bundle));
        let turned = !ours.contains(bundle) || all.asked.contains(bundle) || !on;
        on != is_in && turned && exists(self.paths.vst3.join(bundle))
    }

    /// Ours is in front, by its file alone. Only to show it.
    fn looks_in(&self, bundle: &str) -> bool {
        exists(self.paths.vst3.join(bundle).join(PROGRAMS).join(WHERE))
    }

    /// Turns the switch of a bundle ("X.vst3"). It works at the next restart of Live. Live can run: this
    /// only writes beside.
    pub fn set_link(&self, bundle: &str, on: bool) -> Result<(), String> {
        let _mine = self.take();
        let (before, ours) = (self.switches()?, ours_in(&self.load()?));
        if on {
            if !is_bundle(bundle) || bundle.contains('/') {
                return Err(format!("{bundle} is not a plugin"));
            }
            let two = self.make_two()?;
            if !disk::there(&two.vst3, bundle)? && !self.comes(&ours, bundle) {
                return Err(format!("{bundle} is not in the plugin folder"));
            }
            self.prepare(&two, &ours, bundle)?;
        }
        let is_in = match self.two()? {
            Some(two) => is_ours(&two.vst3, bundle)?,
            None => false,
        };
        let mut all = before.clone();
        let set = |names: &mut Names, there: bool| match there {
            true => _ = names.insert(bundle.into()),
            false => _ = names.remove(bundle),
        };
        let own = ours.contains(bundle);
        set(&mut all.off, own && !on);
        set(&mut all.on, !own && on);
        set(&mut all.asked, on != is_in);
        match all == before {
            true => Ok(()),
            false => Ok(self.save_switches(&all, &ours)?),
        }
    }

    /// For a plugin that does not load through ours. false: it was off.
    pub(super) fn link_off(&self, bundle: &str, off: bool) -> Result<bool, String> {
        let _mine = self.take();
        let (mut all, ours) = (self.switches()?, ours_in(&self.load()?));
        let new = match off {
            true => all.off.insert(bundle.into()),
            false => all.off.remove(bundle),
        };
        if new {
            self.save_switches(&all, &ours)?;
        }
        Ok(new)
    }

    /// Makes ours for a bundle in the folder of a job, to try it. As `folder`/`name`.
    pub(super) fn try_link(&self, bundle: &Path, folder: &Path, name: &str) -> Result<(), String> {
        let (Some(from), Some(file)) = (bundle.parent(), bundle.file_name()) else {
            return Err(format!("{} is not a plugin", bundle.display()));
        };
        let new = self.plan_link(&self.in_tmp(from)?, &file.to_string_lossy(), from)?;
        Ok(self.build(&self.in_tmp(folder)?, name, &new)?)
    }

    /// It is in staged/, and goes in at a restart.
    fn comes(&self, ours: &Names, bundle: &str) -> bool {
        ours.contains(bundle) && exists(path_in(&self.staged, bundle))
    }

    /// All plugins that we installed, all switches that are on, and all that ours stands in front of. For
    /// the page: hashes nothing.
    pub fn links(&self) -> Result<Vec<Link>, String> {
        let (all, ours) = (self.switches()?, ours_in(&*self.look()?));
        let wanted = self.wanted(&all, &ours);
        let mut names: Names = ours.union(&wanted).cloned().collect();
        if let Some(two) = self.two()? {
            names.extend(self.linked_names(&two)?);
        }
        let link = |bundle: String| Link {
            on: wanted.contains(&bundle),
            is_in: self.looks_in(&bundle),
            waits: self.link_waits(&all, &ours, &bundle),
            bundle,
        };
        Ok(names.into_iter().map(link).collect())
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
        Ok(names.filter(|name| is_bundle(name)).collect())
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

    /// Before Live stops, and while it runs: ours is ready for all that want it, also for a plugin that goes
    /// in at the next restart. Who calls it has the store. Trouble is for the log: the plugin works without.
    pub(super) fn links_ready(&self, state: &State) {
        let all = || {
            let (switches, ours) = (self.switches()?, ours_in(state));
            let mut wanted = self.wanted(&switches, &ours);
            wanted.retain(|name| self.comes(&ours, name) || exists(self.paths.vst3.join(name)));
            if wanted.is_empty() {
                return Ok(());
            }
            let two = self.make_two()?;
            // one that is there stays, also one of the user
            if !disk::there(&two.linked, EDITORS)? {
                self.disk.write(&two.linked, EDITORS, EDITORS_ON)?;
            }
            for name in wanted {
                if let Err(e) = self.prepare(&two, &ours, &name) {
                    no_link(&name, e);
                }
            }
            Ok::<_, String>(())
        };
        if let Err(e) = all() {
            crate::log::line(&format!("plugins: links: {e}"));
        }
    }

    /// Makes ours for this plugin, beside it. Nothing to do: it is there, and of this release.
    fn prepare(&self, two: &Two, all: &Names, bundle: &str) -> Done {
        let in_place = ours(&two.vst3, bundle)?;
        let (behind, target) = match in_place {
            Some(_) => (&two.linked, format!("{bundle}{NEW}")),
            None => (&two.vst3, bundle.to_owned()),
        };
        let staged = match self.comes(all, bundle) {
            true => Some(enter(&top(&self.paths.dir)?, "staged")?),
            false => None,
        };
        let real = staged.as_ref().unwrap_or(behind);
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
        let new = self.plan_link(real, bundle, &self.linked_path())?;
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

    /// `from`: where the plugin will be.
    fn plan_link(&self, real: &Folder, bundle: &str, from: &Path) -> Done<New> {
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
        let at = from.join(bundle).join(PROGRAMS).join(&program);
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
        // a damaged file: only what must go out does
        let wanted = self.switches().ok();
        let wanted = wanted.map(|all| self.wanted(&all, &ours_in(state)));
        let stays = |name: &String| wanted.as_ref().is_none_or(|all| all.contains(name));
        let no_windows = !self.switch().on;
        let waits = state
            .plugins
            .iter()
            .filter(|p| p.phase != READY || !p.drop.is_empty() || no_windows && self.is_windows(p));
        let waits = waits.flat_map(|p| p.bundles.keys().chain(&p.drop));
        let waits: BTreeSet<&str> = waits.map(|path| disk::base(path)).collect();
        let mut moved = false;
        for name in self.linked_names(&two)? {
            if stays(&name) && !waits.contains(&name[..]) || !is_plugin(&two.linked, &name)? {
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

    /// Live is stopped, after plugins changed: ours goes in where the switch is on. One with trouble does not
    /// hold up the others. Err: only for a switch that the user turned, the rest is for the log.
    pub(super) fn links_in(&self, until: Clock) -> Result<(), String> {
        let Some(two) = self.two()? else {
            return Ok(());
        };
        let (all, ours) = (self.switches()?, ours_in(&self.load()?));
        let (mut moved, mut done) = (false, Ok(()));
        for name in self.wanted(&all, &ours) {
            match self.link_in(&two, &name, until) {
                Ok(went) => moved |= went,
                Err(e) if ours.contains(&name) && !all.asked.contains(&name) => no_link(&name, e),
                Err(e) => done = join(done, Err(e.into())),
            }
        }
        join(done, self.sync_two(&two, moved).map_err(String::from))
    }

    fn link_in(&self, two: &Two, name: &str, until: Clock) -> Done<bool> {
        let new = format!("{name}{NEW}");
        // nothing there: the plugin is gone, or was moved by hand
        if !disk::there(&two.vst3, name)? {
            return Ok(false);
        }
        // the user can have put another version there, with another program in it
        let fits = |real: &Folder, from: &str| match ours(&two.linked, from)? {
            Some(text) => has_program(real, name, &text),
            None => Ok(false),
        };
        if is_ours(&two.vst3, name)? {
            if !fits(&two.linked, &new)? {
                return Ok(false);
            }
            until.late()?;
            self.disk.exchange(&two.linked, &new, &two.vst3, name)?;
            return Ok(true);
        }
        if fits(&two.vst3, &new)? {
            // made for the plugin that has just come: first to its own name
            until.late()?;
            if is_ours(&two.linked, name)? {
                self.disk.exchange(&two.linked, &new, &two.linked, name)?;
            } else if !disk::there(&two.linked, name)? {
                self.disk.rename(&two.linked, &new, &two.linked, name)?;
            }
        }
        if !fits(&two.vst3, name)? {
            return Ok(false);
        }
        until.late()?;
        self.disk.exchange(&two.linked, name, &two.vst3, name)?;
        Ok(true)
    }

    fn sync_two(&self, two: &Two, moved: bool) -> Done {
        if !moved {
            return Ok(());
        }
        self.disk.sync(&two.vst3)?;
        self.disk.sync(&two.linked)
    }

    /// Live runs: ours goes from the folder beside where nobody wants it, and a newer one gets ready.
    /// `restarted`: Live has just started. Who calls it has the store.
    pub(super) fn tidy_links(&self, restarted: bool) -> Result<(), String> {
        let state = self.load()?;
        let done = self.drop_links(&state, restarted);
        self.links_ready(&state);
        done
    }

    fn drop_links(&self, state: &State, restarted: bool) -> Result<(), String> {
        let Some(two) = self.two()? else {
            return Ok(());
        };
        let (before, ours) = (self.switches()?, ours_in(state));
        let mut all = before.clone();
        if restarted {
            all.asked.clear();
        }
        let mut gone = Vec::new();
        for name in all.on.union(&all.asked) {
            let there = disk::there(&two.vst3, name)? || is_plugin(&two.linked, name)?;
            if !there && !exists(path_in(&self.staged, name)) {
                gone.push(name.clone()); // the plugin was removed
            }
        }
        all.on.retain(|name| !gone.contains(name));
        all.asked.retain(|name| !gone.contains(name));
        if all != before {
            self.save_switches(&all, &ours)?;
        }
        let on = self.wanted(&all, &ours);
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
        // alone there: no plugin is behind a link now. ours goes, if nobody changed it
        let left = two.linked.names();
        let left = left.map_err(|e| disk::fault("linked".as_ref(), e))?;
        let alone = matches!(&left[..], [(name, _)] if name == EDITORS);
        if alone && disk::read(&two.linked, EDITORS.as_ref())? == EDITORS_ON {
            let gone = self.disk.remove(&two.linked, EDITORS.as_ref());
            done = join(done, gone.map_err(String::from));
        }
        done
    }
}

fn no_link(name: &str, e: Fault) {
    let e = String::from(e);
    crate::log::line(&format!("plugins: {name}: no live link: {e}"));
}
