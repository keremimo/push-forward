//! Live's flat list of plugins as folders: first those of the user (plugin-folders.json), then one for
//! each vendor.

use super::Plugin;
use crate::folders::Folder;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// One folder. The top has no name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub folders: Vec<Node>,
    pub plugins: Vec<Plugin>,
}

impl Node {
    pub fn json(&self) -> Value {
        let plugin =
            |p: &Plugin| json!({ "vendor": p.vendor, "name": p.name, "presets": p.presets });
        json!({
            "name": self.name,
            "folders": self.folders.iter().map(Node::json).collect::<Value>(),
            "plugins": self.plugins.iter().map(plugin).collect::<Value>(),
        })
    }

    /// The folder with these names, from here.
    #[allow(dead_code)] // the screen needs it
    pub fn find(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |node, name| {
            node.folders.iter().find(|f| f.name == *name)
        })
    }
}

/// Folders of the user in their order, without empty ones. Then the plugins that are in none, below
/// their vendor.
pub fn build(plugins: &[Plugin], folders: &[Folder]) -> Node {
    let mut by_name = HashMap::new();
    for plugin in plugins {
        by_name.entry(&*plugin.name).or_insert(plugin);
    }
    let mut placed = HashSet::new();
    let mut top = Node {
        folders: fill(folders, &by_name, &mut placed),
        ..Node::default()
    };
    // small letters first, then as they are
    let key = |name: &str| (name.to_lowercase(), name.to_owned());
    let mut vendors = BTreeMap::<_, Vec<_>>::new();
    for plugin in plugins.iter().filter(|p| !p.name.is_empty()) {
        if placed.insert(&*plugin.name) {
            let vendor = Some(&*plugin.vendor).filter(|v| !v.is_empty());
            let vendor = vendor.unwrap_or("Other");
            vendors.entry(key(vendor)).or_default().push(plugin.clone());
        }
    }
    for ((small, name), mut plugins) in vendors {
        plugins.sort_by_cached_key(|p| key(&p.name));
        match top
            .folders
            .iter_mut()
            .find(|f| f.name.to_lowercase() == small)
        {
            Some(folder) => folder.plugins.extend(plugins),
            None => top.folders.push(Node {
                name,
                folders: Vec::new(),
                plugins,
            }),
        }
    }
    top
}

fn fill<'a>(
    folders: &'a [Folder],
    by_name: &HashMap<&str, &Plugin>,
    placed: &mut HashSet<&'a str>,
) -> Vec<Node> {
    let mut all = Vec::new();
    for folder in folders {
        let mut node = Node {
            name: folder.name.clone(),
            ..Node::default()
        };
        for name in &folder.plugins {
            if let Some(plugin) = by_name.get(&**name) {
                node.plugins.push((*plugin).clone());
                placed.insert(name);
            }
        }
        node.folders = fill(&folder.folders, by_name, placed);
        if !node.plugins.is_empty() || !node.folders.is_empty() {
            all.push(node);
        }
    }
    all
}
