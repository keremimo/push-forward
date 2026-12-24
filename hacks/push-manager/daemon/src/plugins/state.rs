//! state.json: what we installed. The same fields as in Go, `version` 1, never a new one: an older
//! release would drop it.

use std::collections::BTreeMap;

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
