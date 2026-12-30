//! Installed hacks, from their hack.json. Read each time: one that the catalog installs or removes is
//! there or gone at once.

use super::Push;
use super::http::{Fields, Type};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::Path;

/// Not a folder of a hack: the script is in Live's User Library.
pub const NEEDS_SCRIPT: &str = "pushhack";

pub struct Page {
    pub label: String,
    pub path: String,
}

/// It is an app: takes the whole surface.
pub struct App {
    pub label: String,
    pub color: String,
    pub device_view: bool,
    /// Push's Session button goes round between Live's clips and this app.
    pub session_button: bool,
    /// It shows the own window of the plugin that is selected, on Push's Device View button. Such an app
    /// has no card in Home.
    pub plugin_view: bool,
}

pub struct Hack {
    pub id: String,
    pub name: String,
    pub port: i64,
    pub web: Option<Page>,
    pub tab: Option<Page>,
    pub app: Option<App>,
    /// Its plugin, with the devices that it has in Live.
    pub devices: String,
    pub enabled: bool,
}

fn part(f: &Fields, key: &str) -> Result<Option<Fields>, Type> {
    let part = |v: &Value| Fields::of(v.clone()).ok_or(Type);
    f.any(key).map(part).transpose()
}

fn page(f: &Fields, key: &str) -> Result<Option<Page>, Type> {
    let page = |f: Fields| {
        Ok(Page {
            label: f.text("label")?,
            path: f.text("path")?,
        })
    };
    part(f, key)?.map(page).transpose()
}

fn read(text: &[u8]) -> Option<Hack> {
    let f = Fields::of(serde_json::from_slice(text).ok()?)?;
    let app = |f: Fields| {
        Ok(App {
            label: f.text("label")?,
            color: f.text("color")?,
            device_view: f.yes("device_view")?,
            session_button: f.yes("session_button")?,
            plugin_view: f.yes("plugin_view")?,
        })
    };
    let hack = || {
        Ok::<_, Type>(Hack {
            id: f.text("id")?,
            name: f.text("name")?,
            port: f.int("port")?,
            web: page(&f, "web_ui")?,
            tab: page(&f, "shadow_ui")?,
            app: part(&f, "surface")?.map(app).transpose()?,
            devices: f.text("live_devices")?,
            enabled: false,
        })
    };
    hack().ok().filter(|h| !h.id.is_empty())
}

impl Hack {
    pub fn json(&self) -> Value {
        let page = |p: &Page| json!({"label": p.label, "path": p.path});
        let mut out = Map::new();
        out.insert("id".into(), json!(self.id));
        out.insert("name".into(), json!(self.name));
        out.insert("port".into(), json!(self.port));
        for (key, p) in [("web_ui", &self.web), ("shadow_ui", &self.tab)] {
            if let Some(p) = p {
                out.insert(key.into(), page(p));
            }
        }
        if let Some(a) = &self.app {
            let mut app = json!({"label": a.label, "color": a.color});
            if a.device_view {
                app["device_view"] = json!(true);
            }
            if a.plugin_view {
                app["plugin_view"] = json!(true);
            }
            out.insert("surface".into(), app);
        }
        if !self.devices.is_empty() {
            out.insert("live_devices".into(), json!(self.devices));
        }
        out.insert("enabled".into(), json!(self.enabled));
        Value::Object(out)
    }
}

/// It starts with the Push: a link /etc/rcN.d/S??push-hack-ID. One without a service always counts.
fn enabled(etc: &Path, id: &str) -> bool {
    let service = format!("push-hack-{id}");
    if !etc.join("init.d").join(&service).exists() {
        return true;
    }
    let names = |dir: &Path| {
        let all = fs::read_dir(dir).into_iter().flatten().flatten();
        all.map(|e| e.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let levels = names(etc)
        .into_iter()
        .filter(|n| n.starts_with("rc") && n.ends_with(".d"));
    let mut links = levels.flat_map(|n| names(&etc.join(n)));
    links.any(|n| n.starts_with('S') && n.ends_with(&service))
}

impl Push {
    /// By id.
    pub(super) fn hacks(&self) -> Vec<Hack> {
        let dirs = fs::read_dir(&self.at.hacks).into_iter().flatten().flatten();
        let mut all: Vec<Hack> = dirs
            .filter_map(|dir| read(&fs::read(dir.path().join("hack.json")).ok()?))
            .collect();
        for h in &mut all {
            h.enabled = enabled(&self.at.etc, &h.id);
        }
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }

    /// Is this hack there, or our script in Live?
    pub(super) fn has_hack(&self, id: &str) -> bool {
        match id {
            NEEDS_SCRIPT => self.at.scripts.join("PushHack/__init__.py").exists(),
            _ => self.at.hacks.join(id).join("hack.json").exists(),
        }
    }
}
