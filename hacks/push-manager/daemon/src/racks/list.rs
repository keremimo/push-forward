//! .pluginracks: the racks of ours in a folder.

use crate::folders::go_text;
use serde_json::Value;
use std::collections::BTreeSet;

pub const NAME: &str = ".pluginracks";

/// Paths below the folder that it lies in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub files: BTreeSet<String>,
    pub folders: BTreeSet<String>,
}

impl List {
    /// None: it is broken. Paths that lead out are left out.
    pub fn read(text: &[u8]) -> Option<List> {
        let mut list = List::default();
        let all = match serde_json::from_slice(text).ok()? {
            Value::Array(all) => all,
            Value::Null => Vec::new(),
            _ => return None,
        };
        for path in &all {
            let path = path.as_str()?;
            let names: Vec<_> = path
                .split('/')
                .filter(|n| !matches!(*n, "" | "."))
                .collect();
            let clean = names.join("/");
            if path.starts_with('/')
                || path.contains('\\')
                || names.contains(&"..")
                || matches!(clean.as_str(), "" | NAME)
            {
                continue;
            }
            match path.ends_with('/') {
                true => list.folders.insert(clean),
                false => list.files.insert(clean),
            };
        }
        Some(list)
    }

    /// The same bytes as Go.
    pub fn text(&self) -> String {
        let folders = self.folders.iter().map(|f| format!("{f}/"));
        let mut all: Vec<_> = self.files.iter().cloned().chain(folders).collect();
        all.sort_unstable();
        go_text(&all.into(), 2) + "\n"
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.folders.is_empty()
    }
}
