//! Presets from the screen of the Push (screen/list/presets.rs), for a plugin that plays in Live. No window
//! is needed: we speak to its live link ourselves, one short connection for each thing we do. If its
//! window is open, that one has the link, and it does it for us.
//!
//! Only from inside (front.rs, `hidden`):
//!     POST /inside/presets/find   {"plugin"}   its name in Live. Gives {"bundle","devices":[..],
//!                                 "presets":[{"name","folder"}],"undo":device or null}
//!     POST /inside/presets/match  {"values"}   text: JSON [[name, value], ..] as Live shows them. Gives
//!                                 {"fits":[..],"sure","busy":[..]}: devices that can be it. sure: only one,
//!                                 for certain. busy: those that a window keeps, so nobody could ask them
//!     POST /inside/presets/load   {"device","number"}   one of the list
//!     POST /inside/presets/undo   {"device"}   the sound from before the first load
//!     POST /inside/presets/save   {"device"}   gives {"name"}
//!     POST /inside/presets/forget {}           the tool is closed

use super::presets::{self, Preset};
use super::*;
use crate::files::place::temporary;
use crate::helpers::{self, Listed};
use crate::plugins::disk::{Fault, fault, plain, there};
use crate::plugins::packs::{ROOT, clean_name};
use crate::plugins::{LIST, failed};
use crate::run::Run;
use std::ffi::OsStr;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;

/// Of one message, and of one state.
const MOST: usize = 64 << 20;
/// For Live to answer.
const WAIT: Duration = Duration::from_secs(8);
/// Values are the same. The link has 6 places, the Remote Script 5.
const NEAR: f64 = 1e-4;
/// Folder of saved ones, beside the packs of the plugin.
const SAVED: &str = "Saved";
/// The state that the window's program writes for us, in our folder.
const KEPT: &str = "keep";

const AGAIN: &str = "This plugin is not in Live any more. Select it again.";
const SILENT: &str = "The plugin in Live does not answer.";

#[derive(Default)]
pub(super) struct Hand {
    /// As the plugin calls itself.
    plugin: String,
    bundle: String,
    class: String,
    presets: Vec<Preset>,
    before: Option<Before>,
}

/// The sound from before the first load.
struct Before {
    live: u32,
    device: u32,
    state: Vec<u8>,
}

/// One connection to a plugin in Live. The messages are in crates/plugin-link, wire.rs.
struct Wire {
    stream: UnixStream,
    got: Vec<u8>,
    end: Instant,
}

impl Wire {
    fn open(socket: &Path) -> io::Result<Wire> {
        let stream = UnixStream::connect(socket)?;
        stream.set_write_timeout(Some(WAIT))?;
        let end = Instant::now() + WAIT;
        let got = Vec::new();
        Ok(Wire { stream, got, end })
    }

    fn send(&mut self, kind: u8, data: &[u8]) -> io::Result<()> {
        let mut head = (data.len() as u32).to_le_bytes().to_vec();
        head.push(kind);
        self.stream.write_all(&head)?;
        self.stream.write_all(data)
    }

    /// The next message of this kind. Others are dropped.
    fn wait(&mut self, kind: u8) -> io::Result<Vec<u8>> {
        let mut piece = vec![0; 64 << 10];
        loop {
            while let Some(head) = self.got.first_chunk::<5>() {
                let n = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
                let is = head[4] == kind;
                if n > MOST {
                    return Err(ErrorKind::InvalidData.into());
                }
                if self.got.len() < 5 + n {
                    break;
                }
                let rest = self.got.split_off(5 + n);
                let mut data = std::mem::replace(&mut self.got, rest);
                if is {
                    data.drain(..5);
                    return Ok(data);
                }
            }
            let left = self.end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
            match self.stream.read(&mut piece) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.got.extend(&piece[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Name and value of each parameter. Comes after all that was sent before.
    fn values(&mut self) -> io::Result<Vec<(String, f64)>> {
        self.send(b'L', b"")?;
        let text = self.wait(b'N')?;
        let text = String::from_utf8_lossy(&text);
        let lines = text.lines().filter_map(|line| {
            let mut words = line.splitn(3, '\t');
            let value = words.nth(1)?.parse().ok()?;
            Some((words.next()?.trim().to_owned(), value))
        });
        Ok(lines.collect())
    }
}

fn silent(e: io::Error) -> Refused {
    log::line(&format!("presets: the link: {e}"));
    conflict(SILENT)
}

/// The class with this name in Live's list, as bundle and class ID. If there are more, one that is in Live.
fn class_of(
    listed: &[Listed],
    plugin: &str,
    in_live: impl Fn(&str) -> bool,
) -> Option<(String, String)> {
    let all = listed.iter().filter(|p| p.name == plugin);
    let all: Vec<_> = all
        .filter_map(|p| {
            let bundle = Path::new(&p.path).file_name()?.to_str()?;
            bundle
                .ends_with(".vst3")
                .then(|| (bundle.to_owned(), p.uid.clone()))
        })
        .collect();
    let found = all.iter().find(|(bundle, _)| in_live(bundle));
    found.or(all.first()).cloned()
}

/// Live shows these values, and the plugin has these. Live can show fewer. None: it is another plugin.
/// Some(true): all values are the same.
fn fits(shown: &[(String, f64)], has: &[(String, f64)]) -> Option<bool> {
    let mut same = true;
    for (name, value) in shown {
        let mut there = has.iter().filter(|(n, _)| n == name).peekable();
        there.peek()?;
        same &= there.any(|(_, v)| (v - value).abs() < NEAR);
    }
    Some(same)
}

/// "Vital 3.vstpreset", and what is in it.
fn preset_file(class: &str, state: &[u8], controller: &[u8]) -> Vec<u8> {
    let mut all = b"VST3\x01\0\0\0".to_vec();
    all.extend(class.as_bytes());
    let list = 48 + state.len() + controller.len();
    all.extend((list as u64).to_le_bytes());
    all.extend(state);
    all.extend(controller);
    let chunks = [
        (b"Comp", 48, state),
        (b"Cont", 48 + state.len(), controller),
    ];
    let chunks: Vec<_> = chunks
        .iter()
        .filter(|(_, _, data)| !data.is_empty())
        .collect();
    all.extend(b"List");
    all.extend((chunks.len() as u32).to_le_bytes());
    for (id, at, data) in chunks {
        all.extend(*id);
        all.extend((*at as u64).to_le_bytes());
        all.extend((data.len() as u64).to_le_bytes());
    }
    all
}

fn number(text: &str) -> Result<u32, Refused> {
    let bad = |_| no(StatusCode::BAD_REQUEST, "bad number");
    text.parse().map_err(bad)
}

impl Hand {
    /// Another device: its sound from before is not wanted any more.
    fn only(&mut self, live: Option<u32>, device: u32) {
        self.before
            .take_if(|b| Some(b.live) != live || b.device != device);
    }
}

impl Windows {
    fn hand(&self) -> MutexGuard<'_, Hand> {
        self.hand.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn hand_find(
        self: &Arc<Self>,
        store: &Arc<Store>,
        [plugin]: [String; 1],
    ) -> Result<Value, Refused> {
        let run = Run::helper(LIST);
        let stop = run.stop.clone();
        let _end = self.owner.app.at_end(move || stop.stop());
        let paths = &self.owner.paths;
        let listed = helpers::listed(&paths.racks, &run, &paths.database);
        let listed = listed.map_err(|e| {
            log::line(&format!("presets: Live's list: {e}"));
            failed("Live's list of plugins cannot be read.".into())
        })?;
        self.find_in(store, &listed, &plugin, self.live.number())
    }

    fn find_in(
        &self,
        store: &Store,
        listed: &[Listed],
        plugin: &str,
        live: Option<u32>,
    ) -> Result<Value, Refused> {
        let mut hand = self.hand();
        let found = class_of(listed, plugin, |bundle| !devices(bundle, live).is_empty());
        let (bundle, class) = found
            .ok_or_else(|| conflict("Only VST3 plugins that Live lists can be reached here."))?;
        let all: Vec<_> = devices(&bundle, live).into_iter().map(|d| d.0).collect();
        if all.is_empty() {
            let link = store.links().map_err(failed)?;
            let link = link.into_iter().find(|link| link.bundle == bundle);
            return Err(conflict(match link {
                Some(link) if link.on && link.is_in => SILENT,
                Some(link) if link.on => {
                    "Edit live is on, but Live must restart once: tool SYSTEM, Restart Live."
                }
                _ => "Edit live is off for this plugin. Turn it on in Push Manager, Plugins.",
            }));
        }
        let presets = presets::find(&store.paths.library, &class)
            .map_err(|e| failed(format!("The User Library cannot be read: {e}")))?;
        let same = hand.bundle == bundle && hand.class == class;
        let before = hand
            .before
            .take()
            .filter(|b| same && Some(b.live) == live && all.contains(&b.device));
        let undo = before.as_ref().map(|b| b.device);
        let one = |p: &Preset| json!({ "name": p.name, "folder": p.folder });
        let shown: Vec<_> = presets.iter().map(one).collect();
        *hand = Hand {
            plugin: plugin.into(),
            bundle: bundle.clone(),
            class,
            presets,
            before,
        };
        Ok(json!({ "bundle": bundle, "devices": all, "presets": shown, "undo": undo }))
    }

    pub(super) fn hand_match(
        self: &Arc<Self>,
        _: &Arc<Store>,
        [values]: [String; 1],
    ) -> Result<Value, Refused> {
        let bad = |_| no(StatusCode::BAD_REQUEST, "bad values");
        let shown: Vec<(String, f64)> = serde_json::from_str(&values).map_err(bad)?;
        let shown: Vec<_> = shown
            .into_iter()
            .map(|(name, value)| (name.trim().to_owned(), value))
            .filter(|(name, _)| !name.is_empty())
            .collect();
        self.match_in(&shown, self.live.number())
    }

    /// Never a guess: with a doubt, all that can be it.
    fn match_in(&self, shown: &[(String, f64)], live: Option<u32>) -> Result<Value, Refused> {
        let hand = self.hand();
        let all = devices(&hand.bundle, live);
        let (mut can, mut same, mut doubt) = (Vec::new(), Vec::new(), shown.is_empty());
        let mut busy = Vec::new();
        for (device, socket) in &all {
            // its window has the link: nobody can ask it now. One at rest on the Push goes first
            if self.window_of(&hand.bundle, *device).is_some()
                && !self.push_gives_back(&hand.bundle, *device)
            {
                can.push(*device);
                busy.push(*device);
                doubt = true;
                continue;
            }
            match Wire::open(socket).and_then(|mut wire| wire.values()) {
                Ok(has) => {
                    if let Some(is_same) = fits(shown, &has) {
                        can.push(*device);
                        same.extend(is_same.then_some(*device));
                    }
                }
                Err(e) => {
                    log::line(&format!("presets: device {device}: {e}"));
                    can.push(*device);
                    doubt = true;
                }
            }
        }
        let fits = if doubt || same.is_empty() { can } else { same };
        let sure = !doubt && fits.len() == 1;
        Ok(json!({ "fits": fits, "sure": sure, "busy": busy }))
    }

    pub(super) fn hand_load(
        self: &Arc<Self>,
        store: &Arc<Store>,
        [device, at]: [String; 2],
    ) -> Result<Value, Refused> {
        self.load_in(store, number(&device)?, number(&at)?, self.live.number())
    }

    fn load_in(
        &self,
        store: &Store,
        device: u32,
        at: u32,
        live: Option<u32>,
    ) -> Result<Value, Refused> {
        let mut hand = self.hand();
        let hand = &mut *hand;
        let preset = hand.presets.get(at as usize);
        let preset = preset.ok_or_else(|| conflict("Open the list of presets again."))?;
        let state = presets::read(&store.paths.library, preset, &hand.class)
            .map_err(|e| failed(format!("This preset cannot be loaded: {e}")))?;
        hand.only(live, device);
        let first = hand.before.is_none();
        let old = self.give(store, &hand.bundle, device, live, &state, first)?;
        if let (Some(live), Some(state)) = (live, old.filter(|old| !old.is_empty())) {
            hand.before = Some(Before {
                live,
                device,
                state,
            });
        }
        Ok(json!({ "ok": true, "undo": hand.before.is_some() }))
    }

    pub(super) fn hand_undo(
        self: &Arc<Self>,
        store: &Arc<Store>,
        [device]: [String; 1],
    ) -> Result<Value, Refused> {
        self.undo_in(store, number(&device)?, self.live.number())
    }

    fn undo_in(&self, store: &Store, device: u32, live: Option<u32>) -> Result<Value, Refused> {
        let mut hand = self.hand();
        hand.only(live, device);
        let before = hand.before.as_ref();
        let before = before.ok_or_else(|| conflict("There is nothing to undo."))?;
        self.give(store, &hand.bundle, device, live, &before.state, false)?;
        hand.before = None; // only now: after an error it can be tried again
        Ok(json!({ "ok": true, "undo": false }))
    }

    pub(super) fn hand_save(
        self: &Arc<Self>,
        store: &Arc<Store>,
        [device]: [String; 1],
    ) -> Result<Value, Refused> {
        self.save_in(store, number(&device)?, self.live.number())
    }

    fn save_in(&self, store: &Store, device: u32, live: Option<u32>) -> Result<Value, Refused> {
        let hand = self.hand();
        let socket = socket_of(&hand.bundle, device, live)?;
        let (state, controller) = match self.window_of(&hand.bundle, device) {
            Some(window) => (self.kept(store, window?)?, Vec::new()),
            None => {
                let mut wire = Wire::open(&socket).map_err(silent)?;
                let state = wire.wait(b'S').map_err(silent)?;
                (state, wire.wait(b'K').map_err(silent)?)
            }
        };
        if state.is_empty() {
            return Err(conflict("The plugin gives no sound to save."));
        }
        let file = preset_file(&hand.class, &state, &controller);
        let name = put(store, &hand, &file)
            .map_err(|e| failed(format!("It could not be saved: {}", String::from(e))))?;
        Ok(json!({ "name": name }))
    }

    pub(super) fn hand_forget(
        self: &Arc<Self>,
        _: &Arc<Store>,
        []: [String; 0],
    ) -> Result<Value, Refused> {
        *self.hand() = Hand::default();
        Ok(json!({ "ok": true }))
    }

    /// Puts a state into the plugin in Live. `old`: gives the one from before.
    fn give(
        &self,
        store: &Store,
        bundle: &str,
        device: u32,
        live: Option<u32>,
        state: &[u8],
        old: bool,
    ) -> Result<Option<Vec<u8>>, Refused> {
        let socket = socket_of(bundle, device, live)?;
        if let Some(window) = self.window_of(bundle, device) {
            let window = window?;
            let before = old.then(|| self.kept(store, window)).transpose()?;
            let home = home(&store.paths);
            let put = top(&home).and_then(|home| store.disk.write(&home, PRESET, state));
            put.map_err(|e| failed(e.into()))?;
            self.say(window, &format!("load {}\n", home.join(PRESET).display()))?;
            return Ok(before);
        }
        let mut wire = Wire::open(&socket).map_err(silent)?;
        // it comes by itself, first of all
        let before = wire.wait(b'S').map_err(silent)?;
        wire.send(b'S', state).map_err(silent)?;
        // the answer comes when the plugin has the state
        wire.values().map_err(silent)?;
        Ok(old.then_some(before))
    }

    /// Number of the session that has the link of this device.
    fn window_of(&self, bundle: &str, device: u32) -> Option<Result<u64, Refused>> {
        let all = self.all();
        let session = all.session.as_ref().filter(|s| {
            s.plugin == bundle && s.linked == Some(device) && s.phase != Phase::Ended
        })?;
        Some(match session.phase {
            Phase::Open => Ok(session.number),
            _ => Err(conflict(
                "The plugin's window opens now. Try again in a moment.",
            )),
        })
    }

    fn say(&self, window: u64, line: &str) -> Result<(), Refused> {
        let sent = self.with(window, |s| {
            let input = s.input.as_mut()?;
            input.write_all(line.as_bytes()).ok()
        });
        let closed = || conflict("The plugin's window closes now. Try again in a moment.");
        sent.flatten().ok_or_else(closed)
    }

    /// The whole sound, from the window's program. It runs as the user, so it gets a file of the user, in
    /// our folder: nobody else can put another one there.
    fn kept(&self, store: &Store, window: u64) -> Result<Vec<u8>, Refused> {
        let wrong = |e: Fault| failed(e.into());
        let home = home(&store.paths);
        let folder = top(&home).map_err(wrong)?;
        let name = OsStr::new(KEPT);
        if there(&folder, name).map_err(wrong)? {
            store.disk.remove(&folder, name).map_err(wrong)?;
        }
        let file = folder.new_file(name);
        let file = file.map_err(|e| wrong(fault(name, e)))?;
        store.disk.user.give(&file, 0o600);
        drop(file);
        let _ = self.with(window, |s| s.kept = None);
        let got = (|| {
            self.say(window, &format!("keep {}\n", home.join(KEPT).display()))?;
            let end = Instant::now() + WAIT;
            while Instant::now() < end {
                if let Some(good) = self.with(window, |s| s.kept.take()).flatten() {
                    return if good { Ok(()) } else { Err(conflict(SILENT)) };
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(conflict(SILENT))
        })();
        let read = got.and_then(|()| {
            let mut state = Vec::new();
            let file = plain(&folder, name).map_err(wrong)?;
            file.take(MOST as u64)
                .read_to_end(&mut state)
                .map_err(|e| failed(e.to_string()))?;
            Ok(state)
        });
        let _ = store.disk.remove(&folder, name);
        read
    }
}

fn socket_of(bundle: &str, device: u32, live: Option<u32>) -> Result<PathBuf, Refused> {
    let mut all = devices(bundle, live).into_iter();
    let found = all.find(|(number, _)| *number == device);
    found.map(|d| d.1).ok_or_else(|| conflict(AGAIN))
}

/// A new file beside the plugin's packs. Never over another one. Gives its name.
fn put(store: &Store, hand: &Hand, data: &[u8]) -> Result<String, Fault> {
    let _mine = store.take();
    let hidden = store.tmp()?;
    let library = top(&store.paths.library)?;
    let folder = |of: &_, name: &str| {
        let made = store.disk.make_for_user(of, name.as_ref(), &hidden);
        made.map(|(folder, _)| folder)
    };
    let own = clean_name(hand.plugin.as_bytes());
    // the packs of a recipe can have another name for the plugin
    let beside = hand.presets.iter().find_map(|p| p.plugin_folder());
    let to = folder(&folder(&library, ROOT)?, beside.unwrap_or(&own))?;
    let to = folder(&to, SAVED)?;
    let mut n = 1;
    let name = loop {
        let name = format!("{own} {n}");
        if !there(&to, format!("{name}.vstpreset"))? {
            break name;
        }
        n += 1;
    };
    let new = temporary();
    let bad = |e: io::Error| Fault::Failed(e.to_string());
    let mut file = hidden.new_file(&new).map_err(|e| fault(&new, e))?;
    let done = (|| {
        file.write_all(data).map_err(bad)?;
        store.disk.user.give(&file, 0o644);
        file.sync_all().map_err(bad)?;
        store
            .disk
            .rename(&hidden, &new, &to, format!("{name}.vstpreset"))
    })();
    if done.is_err() {
        let _ = store.disk.remove(&hidden, &new);
    }
    done?;
    store.disk.sync(&to)?;
    Ok(name)
}

#[cfg(test)]
mod tests;
