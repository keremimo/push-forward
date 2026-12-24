//! What the page shows.

/// One plugin on the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// bytes to download, presets too
    pub size: u64,
    /// where from
    pub hosts: Vec<String>,
    pub homepage: String,
    /// "": not ours
    pub phase: String,
    pub managed: bool,
    /// a bundle is there, or waits for the restart
    pub installed: bool,
    pub recipe: bool,
    pub packs: Vec<RowPack>,
    /// Task 8 empties it while a job runs
    pub missing: Missing,
}

/// Presets of the recipe that are not here, and what Install would download now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Missing {
    pub names: Vec<String>,
    pub size: u64,
    pub hosts: Vec<String>,
    /// of `names`: the user took these away
    pub removed: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowPack {
    pub plugin: String,
    pub name: String,
    pub source: String,
    /// `same` too
    pub count: u64,
    pub same: u64,
}
