//! state.json: what we installed. The same fields as in Go, `version` 1, never a new one: an older
//! release would drop it.

use super::disk::base;
use super::recipe::Recipe;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const VERSION: u64 = 1;

/// Phases of a plugin. An older or newer release can write others: keep them.
pub const RESTART: &str = "restart"; // in the plugin folder, Live has not seen it
pub const READY: &str = "ready";
pub const REMOVING: &str = "removing";
pub const STAGED: &str = "staged"; // in staged/, goes in while Live is stopped

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub plugins: Vec<Plugin>,
    pub packs: Vec<Pack>,
    pub pending: Option<Pending>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub phase: String,
    /// phase before "removing"
    pub was: String,
    /// path -> hash of the tree. Staged: the new ones, and those of ours that they replace
    pub bundles: BTreeMap<String, String>,
    /// of `bundles`: not in the new version, go at the restart
    pub drop: Vec<String>,
    /// class -> name of its bundle
    pub classes: BTreeMap<String, String>,
    /// sets of the recipe that the user took away
    pub removed_packs: Vec<String>,
}

/// Presets of ours in <User Library>/Plugin Presets/<plugin>/<name>.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pack {
    pub plugin: String,
    pub class_id: String,
    pub name: String,
    /// recipe, user
    pub source: String,
    /// path -> SHA-256
    pub files: BTreeMap<String, String>,
    /// were in the User Library already
    pub same: u64,
    pub bad: u64,
    /// files of `same` that another set of ours has
    pub shares: Vec<String>,
    pub removing: bool,
}

/// A folder of ours that is not finished.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    pub plugin: String,
    pub name: String,
    pub folder: String,
}

impl State {
    /// Without the path of the file. A key in another case is an error: only a person wrote it.
    pub fn read(text: &[u8]) -> Result<State, String> {
        let file: Value = serde_json::from_slice(text).map_err(|e| e.to_string())?;
        let file = Fields::of(&file, &["version", "plugins", "packs", "pending"])?;
        match file.number("version")? {
            VERSION => {}
            other => return Err(format!("unknown version {other}")),
        }
        Ok(State {
            plugins: file.each("plugins", Plugin::read)?,
            packs: file.each("packs", Pack::read)?,
            pending: match file.0["pending"] {
                Value::Null => None,
                ref pending => Some(Pending::read(pending)?),
            },
        })
    }

    /// The same bytes as Go. A list with nothing in it is null, as in a new state of Go.
    pub fn write(&self) -> Vec<u8> {
        let plugins = self.plugins.iter().map(Plugin::write).collect();
        let packs = self.packs.iter().map(Pack::write).collect();
        let mut all = json!({
            "version": VERSION,
            "plugins": list(plugins),
            "packs": list(packs),
        });
        if let Some(p) = &self.pending {
            all["pending"] = json!({ "plugin": p.plugin, "name": p.name, "folder": p.folder });
        }
        let mut text = String::new();
        for line in format!("{all:#}").split_inclusive('\n') {
            // Go: one space for each level. A string has no line end
            let level = line.len() - line.trim_start_matches(' ').len();
            text.push_str(&line[level / 2..]);
        }
        // all of them can only be in a string
        let text = text.replace('<', "\\u003c").replace('>', "\\u003e");
        let text = text.replace('&', "\\u0026").replace('\u{2028}', "\\u2028");
        text.replace('\u{2029}', "\\u2029").into_bytes()
    }

    pub fn pack(&self, plugin: &str, name: &str) -> Option<usize> {
        let is = |p: &Pack| p.plugin == plugin && p.name == name;
        self.packs.iter().position(is)
    }

    /// The plugin of this ID, or the one that has a bundle of the recipe of this ID: Add gave it
    /// another ID.
    pub fn find(&self, id: &str, recipes: &[Recipe]) -> Option<usize> {
        let by_id = self.plugins.iter().position(|p| p.id == id);
        by_id.or_else(|| {
            let recipe = recipes.iter().find(|r| r.id == id)?;
            self.plugins.iter().position(|p| covers(recipe, p))
        })
    }

    /// Something waits for the next restart of Live. `Store::needs_restart` knows more.
    #[cfg(test)]
    pub fn needs_restart(&self) -> bool {
        self.plugins.iter().any(|p| p.phase != READY)
    }

    pub fn in_phase(&self, phases: &[&str]) -> bool {
        let mut all = self.plugins.iter();
        all.any(|p| phases.contains(&p.phase.as_str()))
    }
}

/// It has a bundle of this recipe.
fn covers(recipe: &Recipe, p: &Plugin) -> bool {
    let has = |path: &String| {
        let mut all = recipe.package.bundles.iter();
        all.any(|bundle| base(bundle) == base(path))
    };
    p.bundles.keys().any(has)
}

/// null for none, as Go writes a list that nobody made.
fn list(all: Vec<Value>) -> Value {
    match all.is_empty() {
        true => Value::Null,
        false => all.into(),
    }
}

impl Plugin {
    fn read(from: &Value) -> Result<Plugin, String> {
        let from = Fields::of(
            from,
            &[
                "id",
                "name",
                "version",
                "phase",
                "was",
                "bundles",
                "drop",
                "classes",
                "removed_packs",
            ],
        )?;
        Ok(Plugin {
            id: from.text("id")?,
            name: from.text("name")?,
            version: from.text("version")?,
            phase: from.text("phase")?,
            was: from.text("was")?,
            bundles: from.texts_by_name("bundles")?,
            drop: from.each("drop", text)?,
            classes: from.texts_by_name("classes")?,
            removed_packs: from.each("removed_packs", text)?,
        })
    }

    fn write(&self) -> Value {
        let mut to = Map::new();
        let mut put = |key: &str, value: Value| to.insert(key.into(), value);
        put("id", json!(self.id));
        put("name", json!(self.name));
        put("version", json!(self.version));
        put("phase", json!(self.phase));
        if !self.was.is_empty() {
            put("was", json!(self.was));
        }
        put("bundles", json!(self.bundles));
        if !self.drop.is_empty() {
            put("drop", json!(self.drop));
        }
        put("classes", json!(self.classes));
        if !self.removed_packs.is_empty() {
            put("removed_packs", json!(self.removed_packs));
        }
        to.into()
    }
}

impl Pack {
    fn read(from: &Value) -> Result<Pack, String> {
        let from = Fields::of(
            from,
            &[
                "plugin", "class_id", "name", "source", "files", "same", "bad", "shares",
                "removing",
            ],
        )?;
        Ok(Pack {
            plugin: from.text("plugin")?,
            class_id: from.text("class_id")?,
            name: from.text("name")?,
            source: from.text("source")?,
            files: from.texts_by_name("files")?,
            same: from.number("same")?,
            bad: from.number("bad")?,
            shares: from.each("shares", text)?,
            removing: match &from.0["removing"] {
                Value::Null => false,
                value => value.as_bool().ok_or("removing: bad value")?,
            },
        })
    }

    fn write(&self) -> Value {
        let mut to = json!({
            "plugin": self.plugin,
            "class_id": self.class_id,
            "name": self.name,
            "source": self.source,
            "files": self.files,
            "same": self.same,
            "bad": self.bad,
        });
        if !self.shares.is_empty() {
            to["shares"] = json!(self.shares);
        }
        if self.removing {
            to["removing"] = json!(true);
        }
        to
    }
}

impl Pending {
    fn read(from: &Value) -> Result<Pending, String> {
        let from = Fields::of(from, &["plugin", "name", "folder"])?;
        Ok(Pending {
            plugin: from.text("plugin")?,
            name: from.text("name")?,
            folder: from.text("folder")?,
        })
    }
}

/// An object of Go. Missing or null: the empty value. Other keys than ours are ignored.
struct Fields<'a>(&'a Value);

impl Fields<'_> {
    fn of<'a>(from: &'a Value, keys: &[&str]) -> Result<Fields<'a>, String> {
        let all = match from {
            Value::Null => return Ok(Fields(from)),
            from => from.as_object().ok_or("not an object")?,
        };
        let wrong = all.keys().find(|k| {
            keys.iter()
                .any(|key| k != key && k.eq_ignore_ascii_case(key))
        });
        match wrong {
            Some(key) => Err(format!("{key}: wrong case")),
            None => Ok(Fields(from)),
        }
    }

    fn text(&self, key: &str) -> Result<String, String> {
        text(&self.0[key]).map_err(|e| format!("{key}: {e}"))
    }

    fn number(&self, key: &str) -> Result<u64, String> {
        match &self.0[key] {
            Value::Null => Ok(0),
            value => value.as_u64().ok_or(format!("{key}: bad value")),
        }
    }

    fn each<T>(
        &self,
        key: &str,
        read: impl Fn(&Value) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let all = match &self.0[key] {
            Value::Null => return Ok(Vec::new()),
            value => value.as_array().ok_or(format!("{key}: not a list"))?,
        };
        let all: Result<_, _> = all.iter().map(read).collect();
        all.map_err(|e| format!("{key}: {e}"))
    }

    fn texts_by_name(&self, key: &str) -> Result<BTreeMap<String, String>, String> {
        let all = match &self.0[key] {
            Value::Null => return Ok(BTreeMap::new()),
            value => value.as_object().ok_or(format!("{key}: not an object"))?,
        };
        let one = |(name, value)| Ok((String::clone(name), text(value)?));
        let all: Result<_, String> = all.iter().map(one).collect();
        all.map_err(|e| format!("{key}: {e}"))
    }
}

fn text(from: &Value) -> Result<String, String> {
    match from {
        Value::Null => Ok(String::new()),
        value => value.as_str().map(String::from).ok_or("not a text".into()),
    }
}
