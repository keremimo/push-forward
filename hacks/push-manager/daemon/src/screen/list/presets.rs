//! Tab PRESETS: another preset for the plugin that is selected in Live, without the web page. The screen
//! stays open and the pads go on playing. What happens is in plugins/window/hand.rs: here we only ask.

use super::super::{Push, live, lock};
use super::*;
use push_draw::widgets::{ListRow, ListView, draw_scrollbar, render_list};
use serde_json::json;

const ROW: i32 = 18;
const FIT: usize = 6;
const ASK: Duration = Duration::from_secs(5);
const READ: Duration = Duration::from_secs(40);
/// After Live said nothing.
const AGAIN: Duration = Duration::from_secs(3);

const LOOKING: &str = "Looking for the plugin...";
const OFFLINE: &str = "Live does not answer. Is it running, with the PushHack Remote Script?";
const OLD: &str = "The PushHack Remote Script is too old. Restart Live: tool SYSTEM, Restart Live.";
const NONE: &str = "Select a plugin in Live.";

/// A plugin of the selection.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::screen) struct Plugin {
    track: Value,
    /// Null: Live cannot name it.
    path: Value,
    pub(in crate::screen) name: String,
    pub(in crate::screen) plugin: String,
}

/// What the rows are.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum View {
    /// None: `why` says it.
    #[default]
    Nothing,
    /// Plugins of a rack.
    Which,
    /// Devices of one plugin that look the same to us.
    Number,
    Folders,
    List,
}

#[derive(Default)]
struct State {
    /// The selection that this is about, and when we looked.
    key: Option<String>,
    looked: Option<Instant>,
    /// Counts the looks, and the closing: an older answer does not count.
    number: u64,
    /// Something is asked.
    busy: bool,
    view: View,
    why: String,
    plugins: Vec<Plugin>,
    plugin: Option<Plugin>,
    /// All of this plugin in Live, those that it can be, and the one that it is.
    devices: Vec<u64>,
    fits: Vec<u64>,
    device: Option<u64>,
    /// Name and folder.
    presets: Vec<(String, String)>,
    /// Name, and how many. Sorted as the presets are.
    folders: Vec<(String, usize)>,
    folder: Option<String>,
    /// Those of the open folder.
    rows: Vec<usize>,
    loaded: Option<usize>,
    /// Pressed while another one was loading.
    next: Option<usize>,
    undo: bool,
    cursor: Cursor,
    said: Said,
}

#[derive(Default)]
pub struct Presets(Arc<Mutex<State>>);

/// The text of a refusal, in letters of the screen.
pub(in crate::screen) fn why(e: &str) -> String {
    let json = serde_json::from_str::<Value>(e).map(|v| text(&v, "error"));
    ascii(&json.unwrap_or_else(|_| e.into()), 118)
}

pub(in crate::screen) fn numbers(v: &Value) -> Vec<u64> {
    let all = v.as_array().into_iter().flatten();
    all.filter_map(Value::as_u64).collect()
}

impl State {
    fn many(&self) -> usize {
        match self.view {
            View::Nothing => 0,
            View::Which => self.plugins.len(),
            View::Number => self.fits.len(),
            View::Folders => self.folders.len() + 1,
            View::List => self.rows.len(),
        }
    }

    fn step(&mut self, by: isize) {
        self.cursor.step(by, self.many(), FIT);
    }

    fn show(&mut self, view: View, at: usize) {
        self.view = view;
        self.cursor = Cursor::default();
        self.step(at as isize);
    }

    fn fail(&mut self, text: impl Into<String>) {
        (self.device, self.undo) = (None, false);
        self.show(View::Nothing, 0);
        self.why = text.into();
    }

    /// None: all. The cursor goes to `at` of `presets`, if it is there.
    fn open_folder(&mut self, folder: Option<String>, at: Option<usize>) {
        let is = |i: &usize| folder.as_ref().is_none_or(|f| self.presets[*i].1 == *f);
        self.rows = (0..self.presets.len()).filter(is).collect();
        self.folder = folder;
        let at = at.and_then(|at| self.rows.iter().position(|i| *i == at));
        self.show(View::List, at.unwrap_or(0));
    }

    fn open_folders(&mut self) {
        let at = self
            .folders
            .iter()
            .position(|f| Some(&f.0) == self.folder.as_ref());
        self.show(View::Folders, at.map_or(0, |i| i + 1));
    }

    fn take(&mut self, found: &Value) {
        let all = found["presets"].as_array().into_iter().flatten();
        self.presets = all.map(|p| (text(p, "name"), text(p, "folder"))).collect();
        self.folders.clear();
        for (_, folder) in &self.presets {
            match self.folders.last_mut() {
                Some((last, n)) if last == folder => *n += 1,
                _ => self.folders.push((folder.clone(), 1)),
            }
        }
        self.devices = numbers(&found["devices"]);
    }

    /// After SAVE: the same rows, and the new one. It is what plays.
    fn take_new(&mut self, found: &Value, name: &str) {
        let of = |i: Option<usize>, all: &[(String, String)]| all.get(i?).cloned();
        let at_cursor = self.rows.get(self.cursor.at).copied();
        let (cursor, next) = (of(at_cursor, &self.presets), of(self.next, &self.presets));
        self.take(found);
        let at = |one: Option<(String, String)>| {
            self.presets.iter().position(|p| Some(p) == one.as_ref())
        };
        let (cursor, next) = (at(cursor), at(next));
        let is_new = |p: &(String, String)| p.0 == name && is_saved(&p.1);
        self.loaded = self.presets.iter().position(is_new);
        self.next = next;
        if self.view == View::List {
            let folder = self.folder.take();
            self.open_folder(folder, cursor);
        } else {
            self.step(0);
        }
    }

    fn back(&mut self) {
        match self.view {
            View::List if self.folders.len() > 1 => self.open_folders(),
            _ if self.view != View::Which && self.plugins.len() > 1 => {
                let at = self
                    .plugins
                    .iter()
                    .position(|p| Some(p) == self.plugin.as_ref());
                self.show(View::Which, at.unwrap_or(0));
            }
            _ => {}
        }
    }

    fn can_back(&self) -> bool {
        match self.view {
            View::List => self.folders.len() > 1 || self.plugins.len() > 1,
            View::Folders | View::Number | View::Nothing => self.plugins.len() > 1,
            View::Which => false,
        }
    }
}

/// The plugins of the selection. Err: a line for the screen.
pub(in crate::screen) fn plugins(p: &Push) -> Result<(String, Vec<Plugin>), String> {
    let all = live::call(p.at.bridge, "device", "plugins", json!({}), ASK);
    let all = all.map_err(|e| match e.to_string().contains("unknown_cmd") {
        true => OLD,
        false => OFFLINE,
    })?;
    let one = |v: &Value| Plugin {
        track: all["track"].clone(),
        path: v["path"].clone(),
        name: text(v, "name"),
        plugin: text(v, "plugin"),
    };
    let plugins = all["plugins"].as_array().into_iter().flatten();
    Ok((text(&all, "name"), plugins.map(one).collect()))
}

/// Name and value of each parameter, as Live shows them. Without the first: that one is Live's own.
fn values(p: &Push, plugin: &Plugin) -> Vec<(String, f64)> {
    if plugin.path.is_null() {
        return Vec::new();
    }
    let args = json!({ "track": plugin.track, "path": plugin.path });
    let all = live::call(p.at.bridge, "device", "params", args, ASK).unwrap_or_default();
    let all = all["params"].as_array().into_iter().flatten().skip(1);
    all.filter_map(|v| {
        let number = |key: &str| v[key].as_f64();
        let (value, min, max) = (number("v")?, number("min")?, number("max")?);
        (max > min).then(|| (text(v, "name"), (value - min) / (max - min)))
    })
    .collect()
}

/// Its bundle, its devices in Live and its presets.
pub(in crate::screen) fn found(p: &Push, plugin: &Plugin) -> Result<Value, String> {
    let ask = |name: &str| {
        let body = json!({ "plugin": name }).to_string();
        p.get("POST", "/inside/presets/find", &body, READ)
    };
    let mut found = ask(&plugin.plugin);
    if found.is_err() && plugin.name != plugin.plugin {
        found = ask(&plugin.name).or(found);
    }
    found.map_err(|e| why(&e))
}

/// Which of the devices that were found can it be, by what Live shows of it?
pub(in crate::screen) fn matched(p: &Push, plugin: &Plugin) -> Result<Value, String> {
    let values = json!(values(p, plugin)).to_string();
    let body = json!({ "values": values }).to_string();
    let fits = p.get("POST", "/inside/presets/match", &body, READ);
    fits.map_err(|e| why(&e))
}

/// Its presets, and its devices that it can be. The second is with the first if that is certain.
fn find(p: &Push, plugin: &Plugin) -> Result<(Value, Vec<u64>), String> {
    let found = found(p, plugin)?;
    let devices = numbers(&found["devices"]);
    if devices.len() < 2 {
        return Ok((found, devices));
    }
    let fits = numbers(&matched(p, plugin)?["fits"]);
    // none: something changed just now
    Ok((found, if fits.is_empty() { devices } else { fits }))
}

impl Presets {
    /// What is selected now?
    fn look(&self, p: &Push, s: &mut State, key: Option<String>) {
        let number = s.number + 1;
        *s = State {
            key,
            looked: Some(Instant::now()),
            number,
            busy: true,
            why: LOOKING.into(),
            ..Default::default()
        };
        let all = self.0.clone();
        p.later(move |p| {
            let found = plugins(p);
            let one = {
                let mut s = lock(&all);
                if s.number != number {
                    return;
                }
                match found {
                    Err(e) => s.fail(e),
                    Ok((name, all)) if all.is_empty() => s.fail(match &*name {
                        "" => NONE.into(),
                        name => format!("{} is not a plugin. {NONE}", ascii(name, 40)),
                    }),
                    Ok((_, plugins)) => s.plugins = plugins,
                }
                match &s.plugins[..] {
                    [one] => one.clone(),
                    several => {
                        if !several.is_empty() {
                            s.show(View::Which, 0);
                        }
                        s.busy = false;
                        return;
                    }
                }
            };
            choose(p, &all, number, one);
        });
    }

    fn enter(&self, p: &Push, s: &mut State) {
        let at = s.cursor.at;
        match s.view {
            View::Nothing => {}
            View::Which => {
                let Some(plugin) = s.plugins.get(at).cloned().filter(|_| !s.busy) else {
                    return;
                };
                s.busy = true;
                let (all, number) = (self.0.clone(), s.number);
                p.later(move |p| choose(p, &all, number, plugin));
            }
            View::Number => {
                s.device = s.fits.get(at).copied();
                s.undo = false; // the service forgets it at the first load
                s.open_folder(None, None);
            }
            View::Folders => {
                let folder = at.checked_sub(1).and_then(|i| s.folders.get(i));
                let folder = folder.map(|(name, _)| name.clone());
                s.open_folder(folder, s.loaded);
            }
            View::List => {
                let Some(preset) = s.rows.get(at).copied() else {
                    return;
                };
                if s.busy {
                    s.next = Some(preset); // no press is lost, the last one counts
                    return;
                }
                self.load(p, s, preset);
            }
        }
    }

    fn load(&self, p: &Push, s: &mut State, preset: usize) {
        let Some(device) = s.device else { return };
        s.busy = true;
        let (all, number) = (self.0.clone(), s.number);
        p.later(move |p| {
            let mut preset = preset;
            loop {
                let body = json!({ "device": device.to_string(), "number": preset.to_string() });
                let done = p.get("POST", "/inside/presets/load", &body.to_string(), READ);
                let mut s = lock(&all);
                if s.number != number {
                    return;
                }
                match done {
                    Ok(done) => {
                        s.loaded = Some(preset);
                        s.undo = yes(&done, "undo");
                    }
                    Err(e) => s.said.say(why(&e)),
                }
                match s.next.take() {
                    Some(next) => preset = next,
                    None => {
                        s.busy = false;
                        return;
                    }
                }
            }
        });
    }

    /// UNDO, or SAVE.
    fn act(&self, p: &Push, s: &mut State, path: &'static str) {
        let Some(device) = s.device.filter(|_| !s.busy) else {
            return;
        };
        s.busy = true;
        let (all, number) = (self.0.clone(), s.number);
        let (tab, plugin) = (Presets(all.clone()), s.plugin.clone());
        p.later(move |p| {
            let body = json!({ "device": device.to_string() }).to_string();
            let done = p.get("POST", path, &body, READ);
            // the new one is in the list
            let saved = done.as_ref().ok().map(|v| text(v, "name"));
            let saved = saved.filter(|name| !name.is_empty());
            let found = match (&saved, &plugin) {
                (Some(_), Some(plugin)) => find(p, plugin).ok(),
                _ => None,
            };
            let mut s = lock(&all);
            if s.number != number {
                return;
            }
            s.busy = false;
            match (done, saved) {
                (Err(e), _) => s.said.say(why(&e)),
                (Ok(_), Some(name)) => {
                    s.said.say(format!("Saved: {}", ascii(&name, 60)));
                    if let Some((found, _)) = found {
                        s.take_new(&found, &name);
                    }
                }
                (Ok(done), None) => {
                    s.undo = yes(&done, "undo");
                    s.loaded = None;
                    s.said.say("The sound from before is back");
                }
            }
            if let Some(next) = s.next.take() {
                tab.load(p, &mut s, next); // pressed meanwhile
            }
        });
    }
}

fn is_saved(folder: &str) -> bool {
    folder == "Saved" || folder.ends_with("/Saved")
}

/// Which device it is, and its presets.
fn choose(p: &Push, all: &Mutex<State>, number: u64, plugin: Plugin) {
    let found = find(p, &plugin);
    let mut s = lock(all);
    if s.number != number {
        return;
    }
    s.busy = false;
    s.plugin = Some(plugin);
    (s.loaded, s.device, s.folder, s.undo) = (None, None, None, false);
    let (found, fits) = match found {
        Ok(found) => found,
        Err(e) => return s.fail(e),
    };
    s.take(&found);
    if let [one] = fits[..] {
        s.device = Some(one);
        s.undo = found["undo"].as_u64() == Some(one);
        return s.open_folder(None, None);
    }
    s.fits = fits;
    s.show(View::Number, 0);
}

impl Tab for Presets {
    fn label(&self) -> &str {
        "PRESETS"
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        if value != 127 {
            return;
        }
        if cc == CC_SCREEN_BOT_8 {
            return p.later(|p| p.to_live());
        }
        let mut s = lock(&self.0);
        let s = &mut *s;
        match cc {
            CC_DPAD_DOWN => s.step(1),
            CC_DPAD_UP => s.step(-1),
            CC_SCREEN_BOT_1 => self.enter(p, s),
            CC_SCREEN_BOT_2 => s.back(),
            CC_SCREEN_BOT_3 if s.undo => self.act(p, s, "/inside/presets/undo"),
            CC_SCREEN_BOT_4 if s.view == View::List => s.open_folders(),
            CC_SCREEN_BOT_5 => self.act(p, s, "/inside/presets/save"),
            _ if is_enter(cc) => self.enter(p, s),
            _ if is_back(cc) => s.back(),
            _ => {}
        }
    }

    fn turn(&self, _: &Arc<Push>, value: u8) {
        lock(&self.0).step(turned(value));
    }

    fn opened(&self, again: bool) {
        if again {
            lock(&self.0).looked = None;
        }
    }

    fn closed(&self, p: &Push) {
        {
            let mut s = lock(&self.0);
            *s = State {
                number: s.number + 1,
                ..Default::default()
            };
        }
        p.later(|p| _ = p.get("POST", "/inside/presets/forget", "{}", READ));
    }

    fn leaves_pads(&self) -> bool {
        true
    }

    fn has_button_8(&self) -> bool {
        true // LIVE
    }

    fn strip(&self, _: &Push) -> Strip {
        let s = lock(&self.0);
        let on =
            |label: &str, on: bool| Soft::new(label, if on { Look::On } else { Look::Neutral });
        let mut b: [Soft; 8] = Default::default();
        b[0] = on(
            if s.view == View::List { "Load" } else { "Open" },
            s.many() > 0,
        );
        b[1] = on("Back", s.can_back());
        b[2] = on("Undo", s.undo);
        b[3] = on("Folders", s.view == View::List && !s.folders.is_empty());
        b[4] = on("Save", s.device.is_some());
        b[7] = Soft::plain("Live");
        (b, String::new()) // a hint would lie on SAVE
    }

    fn lights(&self, _: &Push) -> [u8; 8] {
        let s = lock(&self.0);
        let lit = |on: bool| if on { LIT } else { 0 };
        let list = s.view == View::List && !s.folders.is_empty();
        [
            if s.many() > 0 { GREEN_LIT } else { 0 },
            lit(s.can_back()),
            lit(s.undo),
            lit(list),
            lit(s.device.is_some()),
            0,
            0,
            LIT,
        ]
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        let selection = p.selection();
        let mut s = lock(&self.0);
        let late = s.looked.is_none_or(|t| t.elapsed() > AGAIN);
        let new = s.key != selection || s.looked.is_none();
        // Live does not say anything: not each picture
        let ask = if selection.is_some() {
            new
        } else {
            late && s.view == View::Nothing
        };
        if ask && !s.busy {
            self.look(p, &mut s, selection);
        }
        paint(&s, c);
    }
}

fn paint(s: &State, c: &mut Canvas) {
    let t = &Theme::DEFAULT;
    let many = s.many();
    // only those on the screen: there can be thousands
    let shown = s.cursor.scroll..many.min(s.cursor.scroll + FIT);
    let row = |i: usize| match s.view {
        View::Nothing => String::new(),
        View::Which => {
            let one = &s.plugins[i];
            match one.name == one.plugin {
                true => ascii(&one.name, 90),
                false => format!("{}  ({})", ascii(&one.name, 60), ascii(&one.plugin, 40)),
            }
        }
        View::Number => {
            // the number that the web page has on its button
            let at = s.devices.iter().position(|d| *d == s.fits[i]);
            format!("Number {}", at.unwrap_or(i) + 1)
        }
        View::Folders if i == 0 => format!("All  {}", s.presets.len()),
        View::Folders => {
            let (name, n) = &s.folders[i - 1];
            let name = if name.is_empty() {
                "User Library"
            } else {
                name
            };
            format!("{}  {n}", ascii(name, 90))
        }
        View::List => {
            let (name, folder) = &s.presets[s.rows[i]];
            match s.folder.is_some() || folder.is_empty() {
                true => ascii(name, 100),
                false => format!("{}   ({})", ascii(name, 60), ascii(folder, 40)),
            }
        }
    };
    let texts: Vec<_> = shown.clone().map(row).collect();
    let rows = texts.iter().map(|text| ListRow {
        text,
        text_col: t.white,
        ..Default::default()
    });
    let plugin = s.plugin.as_ref().map_or("Presets", |p| &p.plugin);
    let title = match (s.view, &s.folder) {
        (View::Nothing, _) => "Presets".into(),
        (View::Which, _) => "Which plugin of the rack?".into(),
        (View::Number, _) => format!("{}: which one? They look the same", ascii(plugin, 40)),
        (View::Folders, _) => format!("{} / Folders", ascii(plugin, 40)),
        (View::List, None) => ascii(plugin, 40),
        (View::List, Some(folder)) => format!("{} / {}", ascii(plugin, 40), ascii(folder, 50)),
    };
    let empty = match s.view {
        View::Nothing => &s.why,
        _ => "No presets in the User Library. Install a pack in Push Manager, or press Save.",
    };
    let view = ListView {
        rows: &rows.collect::<Vec<_>>(),
        cursor: (s.cursor.at - s.cursor.scroll) as i32,
        scroll: 0,
        breadcrumb: &title,
        status: s.said.text(),
        empty_text: empty,
    };
    render_list(c, t, &view, TOP, W, ROW, BOTTOM);
    let (from, scroll) = (TOP + 13, s.cursor.scroll as i32);
    draw_scrollbar(c, t, from, BOTTOM, W, many as i32, FIT as i32, scroll);
    if s.view != View::List || many == 0 {
        return;
    }
    if s.said.text().is_empty() {
        let place = format!("{} of {many}", s.cursor.at + 1);
        draw(c, W - width(&place) - 8, TOP + 11, &place, t.crumb_col);
    }
    let loaded = shown.clone().find(|i| Some(s.rows[*i]) == s.loaded);
    if let Some(i) = loaded {
        let y = TOP + 13 + (i - shown.start) as i32 * ROW;
        draw(
            c,
            W - width("LOADED") - 16,
            y + ROW - 3,
            "LOADED",
            t.on_color,
        );
    }
}

#[cfg(test)]
mod tests;
