//! One list of all that can be opened, in the user's order and with its switches: tabs of our list on the
//! Push, links in the menu of the web page, cards in Home. ui_tabs.json, same as Go's.

use super::config::replace;
use super::hacks::{Hack, NEEDS_SCRIPT};
use super::home;
use super::http::{Fields, Type};
use super::{Push, lock, log};
use serde_json::{Map, Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One for each button above the screen.
pub const MOST: usize = 8;

/// A tab that we draw ourselves.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Own {
    Files,
    System,
    Midi,
    Browser,
    Plugins,
    Presets,
    Catalog,
}

struct Known {
    id: &'static str,
    label: &'static str,
    /// Hidden without it. "": nothing.
    needs: &'static str,
    own: Own,
    /// In Home.
    color: &'static str,
    about: [&'static str; 2],
}

const KNOWN: [Known; 7] = {
    const fn known(
        id: &'static str,
        label: &'static str,
        needs: &'static str,
        own: Own,
        color: &'static str,
        about: [&'static str; 2],
    ) -> Known {
        Known {
            id,
            label,
            needs,
            own,
            color,
            about,
        }
    }
    [
        known(
            "files",
            "FILES",
            "",
            Own::Files,
            "steel",
            ["SETS, SAMPLES", "USB"],
        ),
        known(
            "stats",
            "SYSTEM",
            "",
            Own::System,
            "steel",
            ["CPU, MEMORY", "TEMPERATURE"],
        ),
        known(
            "midi",
            "MIDI",
            "",
            Own::Midi,
            "steel",
            ["MONITOR", "INTERCEPT"],
        ),
        known(
            "browser",
            "BROWSER",
            NEEDS_SCRIPT,
            Own::Browser,
            "lime",
            ["PRESETS AND", "SAMPLES"],
        ),
        known(
            "plugins",
            "PLUGINS",
            NEEDS_SCRIPT,
            Own::Plugins,
            "teal",
            ["VST3 IN LIVE", ""],
        ),
        known(
            "presets",
            "PRESETS",
            NEEDS_SCRIPT,
            Own::Presets,
            "teal",
            ["OF THE PLUGIN", "YOU PLAY"],
        ),
        known(
            "catalog",
            "CATALOG",
            "",
            Own::Catalog,
            "violet",
            ["INSTALL AND", "UPDATE ADD-ONS"],
        ),
    ]
};

/// What draws a tab.
#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Own(Own),
    /// The hack itself, at this path.
    Hack(String),
    /// It has no tab.
    None,
}

#[derive(Clone)]
pub struct Entry {
    pub id: String,
    pub label: String,
    pub kind: Kind,
    pub port: i64,
    needs: &'static str,
    available: bool,
    /// Shown as a tab, as a link.
    tab: bool,
    web: bool,
    /// Label and path of the link.
    link: Option<(String, String)>,
    app: bool,
    color: String,
    star: bool,
    first: bool,
    has_device_view: bool,
    device_view: bool,
    session_button: bool,
    devices: String,
}

/// What ui_tabs.json has of an entry.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Choice {
    id: String,
    tab: bool,
    web: bool,
    star: bool,
    first: bool,
    /// None: as the hack wants it.
    device_view: Option<bool>,
}

impl Choice {
    fn read(v: &Value) -> Result<Choice, Type> {
        let f = Fields::of(v.clone()).ok_or(Type)?;
        Ok(Choice {
            id: f.text("id")?,
            tab: f.yes("shadow")?,
            web: f.yes("web")?,
            star: f.yes("star")?,
            first: f.yes("super")?,
            device_view: f
                .any("device_view")
                .map(|v| v.as_bool().ok_or(Type))
                .transpose()?,
        })
    }

    fn json(&self) -> Value {
        let mut out = json!({"id": self.id, "shadow": self.tab, "web": self.web});
        for (key, on) in [("star", self.star), ("super", self.first)] {
            if on {
                out[key] = json!(true);
            }
        }
        if let Some(on) = self.device_view {
            out["device_view"] = json!(on);
        }
        out
    }
}

/// None: no list of such.
pub fn choices(all: &Value) -> Option<Vec<Choice>> {
    match all {
        Value::Null => Some(Vec::new()),
        all => all
            .as_array()?
            .iter()
            .map(|v| Choice::read(v).ok())
            .collect(),
    }
}

pub struct Tabs {
    path: PathBuf,
    choices: Mutex<Vec<Choice>>,
}

impl Tabs {
    pub fn at(dir: &Path) -> Tabs {
        Tabs {
            path: dir.join("ui_tabs.json"),
            choices: Mutex::default(),
        }
    }

    /// Without the file: all on, in our order.
    pub fn load(&self) {
        let read = || choices(&serde_json::from_slice(&fs::read(&self.path).ok()?).ok()?);
        if let Some(all) = read() {
            *lock(&self.choices) = all;
        }
    }

    pub fn save(&self, all: Vec<Choice>) -> io::Result<()> {
        let text = Value::Array(all.iter().map(Choice::json).collect());
        let mut now = lock(&self.choices);
        *now = all;
        replace(&self.path, format!("{text:#}").as_bytes())
    }
}

impl Entry {
    pub fn json(&self) -> Value {
        let mut out = Map::new();
        let mut put = |key: &str, v: Value| _ = out.insert(key.into(), v);
        let own = matches!(self.kind, Kind::Own(_));
        put("id", json!(self.id));
        put("label", json!(self.label));
        put("source", json!(if own { "builtin" } else { "hack" }));
        put("has_shadow", json!(self.kind != Kind::None));
        put("shadow", json!(self.tab));
        put("shadow_available", json!(self.available));
        if !self.needs.is_empty() {
            put("requires", json!(self.needs));
        }
        put("has_app", json!(self.app));
        if !self.color.is_empty() {
            put("color", json!(self.color));
        }
        put("star", json!(self.star));
        put("super", json!(self.first));
        put("has_device_view", json!(self.has_device_view));
        put("device_view", json!(self.device_view));
        put("has_web", json!(self.link.is_some()));
        put("web", json!(self.web));
        if let Some((label, path)) = &self.link {
            for (key, text) in [("web_label", label), ("web_path", path)] {
                if !text.is_empty() {
                    put(key, json!(text));
                }
            }
        }
        if self.port != 0 {
            put("port", json!(self.port));
        }
        Value::Object(out)
    }

    fn choice(&self) -> Choice {
        Choice {
            id: self.id.clone(),
            tab: self.tab,
            web: self.web,
            star: self.star,
            first: self.first,
            device_view: self.has_device_view.then_some(self.device_view),
        }
    }
}

/// `text`, or if it is empty `other`.
fn or(text: String, other: &str) -> String {
    if text.is_empty() { other.into() } else { text }
}

impl Push {
    /// All there is, all switched on.
    fn candidates(&self) -> Vec<Entry> {
        let empty = Entry {
            id: String::new(),
            label: String::new(),
            kind: Kind::None,
            port: 0,
            needs: "",
            available: true,
            tab: true,
            web: true,
            link: None,
            app: false,
            color: String::new(),
            star: false,
            first: false,
            has_device_view: false,
            device_view: false,
            session_button: false,
            devices: String::new(),
        };
        let own = KNOWN.iter().map(|k| Entry {
            id: k.id.into(),
            label: k.label.into(),
            kind: Kind::Own(k.own),
            needs: k.needs,
            available: k.needs.is_empty() || self.has_hack(k.needs),
            // the only one of ours with a page of its own
            port: if k.own == Own::Catalog {
                self.at.catalog.into()
            } else {
                0
            },
            link: (k.own == Own::Catalog).then(|| ("Catalog".into(), "/".into())),
            ..empty.clone()
        });
        let mut out: Vec<Entry> = own.collect();
        for h in self.hacks() {
            // an app for a plugin's window opens on Device View: it has no card in Home (`plugin_view_app`)
            let app = h.app.filter(|a| !a.plugin_view);
            let shows = h.web.is_some() || h.tab.is_some() || app.is_some();
            if h.port == 0 || !shows || !h.enabled {
                continue;
            }
            let mut e = Entry {
                id: h.id,
                label: h.name.clone(),
                port: h.port,
                ..empty.clone()
            };
            if let Some(a) = app {
                (e.app, e.color) = (true, a.color);
                e.label = or(a.label, &e.label);
                e.has_device_view = a.device_view && !h.devices.is_empty();
                e.device_view = e.has_device_view;
                e.session_button = a.session_button;
                e.devices = h.devices;
            }
            e.link = h.web.map(|w| (or(w.label, &h.name), or(w.path, "/")));
            if let Some(t) = h.tab {
                e.label = or(t.label, &e.label);
                e.kind = Kind::Hack(t.path);
            }
            out.push(e);
        }
        out
    }

    /// In the user's order, with their switches. New ones stand at the end, on.
    pub(super) fn entries(&self) -> Vec<Entry> {
        let mut new = self.candidates();
        let mut out = Vec::with_capacity(new.len());
        let mut first = false;
        for c in &*lock(&self.tabs.choices) {
            let Some(i) = new.iter().position(|e| e.id == c.id) else {
                continue; // removed, or twice in the file
            };
            let mut e = new.remove(i);
            (e.tab, e.web, e.star) = (c.tab, c.web, c.star || c.first);
            e.first = c.first && !first;
            first |= e.first;
            if let Some(on) = c.device_view {
                e.device_view = e.has_device_view && on;
            }
            out.push(e);
        }
        out.append(&mut new);
        out
    }

    /// What the list shows.
    pub(super) fn tabs(&self) -> Vec<Entry> {
        let mut all = self.entries();
        all.retain(|e| e.kind != Kind::None && e.tab && e.available);
        all.truncate(MOST);
        all
    }

    /// Cards of Home: the superstar, the starred ones, the others.
    pub(super) fn home_entries(&self) -> Vec<home::Entry> {
        let all = self.entries();
        let tabs = all
            .iter()
            .filter(|e| e.kind != Kind::None && e.tab && e.available);
        let tabs: Vec<&str> = tabs.take(MOST).map(|e| &*e.id).collect();
        let mut out = Vec::new();
        for e in &all {
            let app = e.app && e.available;
            if !app && !tabs.contains(&&*e.id) {
                continue;
            }
            let known = KNOWN.iter().find(|k| k.id == e.id && !app);
            let (color, about) = known.map_or(("gray_blue", ["", ""]), |k| (k.color, k.about));
            out.push(home::Entry {
                id: e.id.clone(),
                label: e.label.clone(),
                app,
                color: if app { e.color.clone() } else { color.into() },
                star: e.star,
                first: e.first,
                has_device_view: e.has_device_view,
                device_view: e.device_view,
                session_button: e.session_button,
                about: about.map(String::from),
                ..Default::default()
            });
        }
        out.sort_by_key(|e| match (e.first, e.star) {
            (true, _) => 0,
            (_, true) => 1,
            _ => 2,
        });
        out
    }

    fn choose(&self, what: &str, f: impl Fn(&mut Choice)) {
        let mut all: Vec<Choice> = self.entries().iter().map(Entry::choice).collect();
        all.iter_mut().for_each(f);
        if let Err(e) = self.tabs.save(all) {
            log!("ui_tabs: save {what}: {e}");
        }
    }

    /// The superstar always has a star, and there is only one.
    pub(super) fn choose_star(&self, id: &str, star: bool, first: bool) {
        self.choose("stars", |c| {
            c.first &= !first;
            if c.id == id {
                (c.star, c.first) = (star || first, first);
            }
        });
    }

    pub(super) fn choose_device_view(&self, id: &str, on: bool) {
        self.choose("device view", |c| {
            if c.id == id {
                c.device_view = Some(on);
            }
        });
    }

    /// The app that shows the own window of the plugin that is selected (`surface.plugin_view` in its
    /// hack.json). More than one: the first by id. Reads the disk.
    pub(super) fn plugin_view_app(&self) -> Option<String> {
        let viewer =
            |h: &Hack| h.enabled && h.port != 0 && h.app.as_ref().is_some_and(|a| a.plugin_view);
        self.hacks().into_iter().find(viewer).map(|h| h.id)
    }

    /// Apps whose view stands in for Push's, and the plugin of each.
    pub(super) fn device_view_apps(&self) -> Vec<(String, String)> {
        let all = self.entries().into_iter();
        let all = all.filter(|e| e.app && e.available && e.device_view);
        all.map(|e| (e.id, e.devices)).collect()
    }
}
