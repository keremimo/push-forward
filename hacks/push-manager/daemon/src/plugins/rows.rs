//! What the page shows.

use super::bundles::{bundle_name, exists, has_live_device};
use super::disk::{base, path_in};
use super::packs::{clean_name, is_pack_of};
use super::recipe::Recipe;
use super::state::{Pack, Plugin, State};
use super::store::Store;
use std::collections::HashSet;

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
    /// a Windows plugin, or a recipe for one
    pub windows: bool,
    /// Windows bundles: may it sleep while it is silent?
    pub sleep: Vec<(String, bool)>,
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

impl Store {
    /// For the page: recipes in their order, then the rest by name: our other plugins, bundles that we
    /// did not install, sets whose plugin is gone. The row of a recipe stands for all its bundles.
    /// Writes nothing, waits for nobody, hashes nothing.
    pub fn rows(&self, state: &State) -> Vec<Row> {
        let mut shown = Shown::default();
        let mut rows = Vec::new();
        for r in &self.recipes {
            let mut row = Row {
                id: r.id.clone(),
                name: r.name.clone(),
                kind: r.kind.clone(),
                homepage: r.homepage.clone(),
                size: r.package.size,
                hosts: hosts(
                    [&r.package.url]
                        .into_iter()
                        .chain(r.presets.iter().map(|p| &p.url)),
                ),
                recipe: true,
                windows: r.package.is_windows(),
                ..Row::default()
            };
            let own = r.presets.iter().filter(|p| !p.url.is_empty());
            row.size += own.map(|p| p.size).sum::<u64>();
            let mut names = vec![clean(&r.name)]; // of folders with sets
            for bundle in &r.package.bundles {
                let path = path_in(&self.vst3, base(bundle));
                row.installed |= exists(&path);
                names.push(clean(bundle_name(&path)));
                shown.bundles.insert(path);
            }
            if let Some(i) = state.find(&r.id, &self.recipes) {
                let p = &state.plugins[i];
                shown.manage(&mut row, p);
                row.windows |= self.is_windows(p);
                row.sleep = self.sleepers(p.bundles.keys());
                names.push(clean(&p.name));
                if row.installed {
                    row.missing = self.missing(state, p, r);
                }
            }
            row.packs = shown.packs(state, &names);
            rows.push(row);
        }
        let first = rows.len();
        let named = |id: String, name: &str| Row {
            id,
            name: name.into(),
            ..Row::default()
        };
        for p in &state.plugins {
            if !shown.plugins.contains(&p.id) {
                let mut row = named(p.id.clone(), &p.name);
                shown.manage(&mut row, p);
                row.windows = self.is_windows(p);
                row.sleep = self.sleepers(p.bundles.keys());
                row.packs = shown.packs(state, &[clean(&p.name)]);
                rows.push(row);
            }
        }
        for path in self.bundles_on_disk() {
            if shown.bundles.contains(&path) || has_live_device(path.as_ref()) {
                continue;
            }
            let name = bundle_name(&path);
            let mut row = named(format!("disk:{}", &path[self.vst3.len() + 1..]), name);
            row.installed = true;
            row.windows = super::windows::is_windows(&path);
            row.sleep = self.sleepers([&path]);
            row.packs = shown.packs(state, &[clean(name)]);
            rows.push(row);
        }
        for p in state.packs.iter().filter(|p| !p.removing) {
            if !shown.packs.contains(&p.plugin) {
                let mut row = named(format!("packs:{}", p.plugin), &p.plugin);
                row.packs = shown.packs(state, std::slice::from_ref(&p.plugin));
                rows.push(row);
            }
        }
        rows[first..].sort_by_cached_key(|row| (row.name.to_lowercase(), row.id.clone()));
        rows
    }

    /// Goes the way of Install. It does not see a bundle that was changed by hand: that needs hashing,
    /// and Install brings the package.
    fn missing(&self, state: &State, p: &Plugin, r: &Recipe) -> Missing {
        let mut missing = Missing::default();
        let mut package = p.id != r.id || self.intact(p, r, false).is_none();
        let mut from = Vec::new();
        for set in &r.presets {
            if state.has_recipe_pack(&r.name, &set.name) {
                continue;
            }
            missing.names.push(set.name.clone());
            if p.removed_packs
                .iter()
                .any(|pack| is_pack_of(pack, &set.name))
            {
                missing.removed.push(set.name.clone());
            }
            if set.url.is_empty() {
                package = true;
            } else {
                missing.size += set.size;
                from.push(&set.url);
            }
        }
        if package {
            missing.size += r.package.size;
            from.insert(0, &r.package.url);
        }
        missing.hosts = hosts(from);
        missing
    }
}

/// What has a row already.
#[derive(Default)]
struct Shown {
    plugins: HashSet<String>,
    bundles: HashSet<String>,
    /// names of folders with sets
    packs: HashSet<String>,
}

impl Shown {
    fn manage(&mut self, row: &mut Row, p: &Plugin) {
        row.phase.clone_from(&p.phase);
        row.managed = true;
        row.installed |= p.bundles.keys().any(exists);
        self.plugins.insert(p.id.clone());
        self.bundles.extend(p.bundles.keys().cloned());
    }

    fn packs(&mut self, state: &State, names: &[String]) -> Vec<RowPack> {
        let mine =
            |p: &&Pack| !p.removing && !self.packs.contains(&p.plugin) && names.contains(&p.plugin);
        let packs = state.packs.iter().filter(mine).map(|p| RowPack {
            plugin: p.plugin.clone(),
            name: p.name.clone(),
            source: p.source.clone(),
            count: p.files.len() as u64 + p.same,
            same: p.same,
        });
        let packs = packs.collect();
        self.packs.extend(names.iter().cloned());
        packs
    }
}

fn clean(name: &str) -> String {
    clean_name(name.as_bytes())
}

/// Each once.
fn hosts<'a>(addresses: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut all = Vec::new();
    for host in addresses.into_iter().filter_map(|address| host(address)) {
        if !all.contains(&host) {
            all.push(host);
        }
    }
    all
}

/// Without user and port.
fn host(address: &str) -> Option<String> {
    let rest = address.split_once("://")?.1;
    let rest = rest.split(['/', '?', '#']).next()?;
    let rest = rest.rsplit('@').next()?;
    let host = match rest.strip_prefix('[') {
        Some(rest) => rest.split(']').next()?,
        None => rest.split(':').next()?,
    };
    (!host.is_empty()).then(|| host.into())
}
