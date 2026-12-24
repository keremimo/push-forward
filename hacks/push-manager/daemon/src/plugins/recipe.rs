//! Plugins that we can install. Go sends the list, recipes.json.

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recipe {
    pub id: String,
    /// also its folder for presets
    pub name: String,
    pub kind: String,
    pub homepage: String,
    pub package: Package,
    pub presets: Vec<Presets>,
}

/// The maker's own file, one fixed version.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Package {
    pub url: String,
    pub version: String,
    pub sha256: String,
    pub size: u64,
    /// "windows": the package holds an installer, and `bundles` are in vst3/ after it ran. Else "".
    pub system: String,
    /// paths inside
    pub bundles: Vec<String>,
    /// one of them must be there
    pub class_ids: Vec<String>,
}

/// One set. No address: inside the package.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Presets {
    pub name: String,
    /// `*` and so on
    pub from: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

impl Recipe {
    /// `hello.recipes`. Err: which one is wrong.
    pub fn all(from: &[Value]) -> Result<Vec<Recipe>, String> {
        let one = |v: &Value| Recipe::read(v).ok_or_else(|| format!("bad recipe {}", v["id"]));
        from.iter().map(one).collect()
    }

    fn read(from: &Value) -> Option<Recipe> {
        let package = &from["package"];
        Some(Recipe {
            id: need(from, "id")?,
            name: need(from, "name")?,
            kind: text(from, "kind")?,
            homepage: text(from, "homepage")?,
            package: Package {
                url: need(package, "url")?,
                version: need(package, "version")?,
                sha256: need(package, "sha256")?,
                size: package["size"].as_u64()?,
                system: text(package, "system").filter(|s| ["", "windows"].contains(&&**s))?,
                bundles: texts(package, "bundles")?,
                class_ids: texts(package, "class_ids")?,
            },
            presets: match &from["presets"] {
                Value::Null => Vec::new(),
                all => all
                    .as_array()?
                    .iter()
                    .map(Presets::read)
                    .collect::<Option<_>>()?,
            },
        })
    }
}

impl Package {
    pub fn is_windows(&self) -> bool {
        self.system == "windows"
    }
}

impl Presets {
    fn read(from: &Value) -> Option<Presets> {
        Some(Presets {
            name: need(from, "name")?,
            from: text(from, "from")?,
            url: text(from, "url")?,
            sha256: text(from, "sha256")?,
            size: from["size"]
                .as_u64()
                .or(from["size"].is_null().then_some(0))?,
        })
    }
}

fn need(from: &Value, key: &str) -> Option<String> {
    text(from, key).filter(|text| !text.is_empty())
}

/// Missing: "".
fn text(from: &Value, key: &str) -> Option<String> {
    match &from[key] {
        Value::Null => Some(String::new()),
        text => text.as_str().map(String::from),
    }
}

fn texts(from: &Value, key: &str) -> Option<Vec<String>> {
    let all = from[key].as_array()?.iter();
    all.map(|v| v.as_str().map(String::from)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_go_sends() {
        let mut one = json!({"id": "v", "name": "V", "kind": "instrument", "homepage": "https://v",
            "package": {"url": "https://v/v.zip", "version": "1", "sha256": "ab", "size": 7,
                "bundles": ["a/V.vst3"], "class_ids": ["AB"]},
            "presets": [{"name": "Own", "from": "*.v"}]});
        let all = Recipe::all(std::slice::from_ref(&one)).unwrap();
        assert_eq!(all[0].package.size, 7);
        assert_eq!(all[0].presets[0].from, "*.v");
        assert_eq!(all[0].presets[0].url, "");
        one["presets"] = Value::Null; // no list in Go
        assert_eq!(
            Recipe::all(std::slice::from_ref(&one)).unwrap()[0].presets,
            []
        );
        one["package"]["system"] = json!("windows");
        let all = Recipe::all(std::slice::from_ref(&one)).unwrap();
        assert!(all[0].package.is_windows());
        one["package"]["system"] = json!("mac");
        assert!(Recipe::all(std::slice::from_ref(&one)).is_err());
        one["package"]["system"] = Value::Null;
        one["package"]["size"] = json!("7");
        assert_eq!(Recipe::all(&[one]).unwrap_err(), "bad recipe \"v\"");
    }
}
