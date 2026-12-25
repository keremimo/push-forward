//! midi.json beside hack.json: lights and remapping. Same file as Go's, so both can read it.

use super::http::Fields;
use super::lights::Light;
use super::remap::{Rule, Rules};
use super::{Push, lock};
use push_midi::buttons::*;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Colour of the list's buttons above the screen.
pub const TAB_COLOR: u8 = 122;

/// Lights of the list. Always in the file: it takes them away when it closes.
pub fn list_lights() -> [(u8, Light); 4] {
    let tab = Light::new("exclusive", TAB_COLOR, "shadow-tabs");
    [
        (CC_SCREEN_TOP_1, tab.clone()),
        (CC_SCREEN_TOP_2, tab),
        (CC_SETTINGS, Light::new("exclusive", 127, "settings-anchor")),
        (CC_SCREEN_BOT_4, Light::new("momentary", 127, "")),
    ]
}

pub struct Config {
    path: PathBuf,
    /// One writer at a time.
    write: Mutex<()>,
}

impl Config {
    pub fn at(dir: &Path) -> Config {
        Config {
            path: dir.join("midi.json"),
            write: Mutex::new(()),
        }
    }
}

type Read = (BTreeMap<u8, Light>, Rules);

/// None: not JSON, or a value has another type. Then nothing of it counts.
fn read(text: &[u8]) -> Option<Read> {
    let all: Value = serde_json::from_slice(text).ok()?;
    let all = all.as_object()?;
    let object = |key: &str| match all.get(key) {
        None | Some(Value::Null) => Some(Map::new()),
        Some(v) => v.as_object().cloned(),
    };
    let mut lights = BTreeMap::new();
    for (cc, light) in object("led_configs")? {
        let light = Light::read(&light)?;
        if let Ok(cc) = cc.parse() {
            lights.insert(cc, light);
        }
    }
    let mut rules = Rules::default();
    for (key, rule) in object("mappings")? {
        rules.all.insert(key, Rule::read(&Fields::of(rule)?).ok()?);
    }
    let rest = Fields::of(Value::Object(all.clone()))?;
    rules.on = rest.yes("remap_enabled").ok()?;
    rules.only_intercept = rest.yes("remap_require_intercept").ok()?;
    rules.client = rest.byte("remap_out_client").ok()?;
    rules.port = rest.byte("remap_out_port").ok()?;
    Some((lights, rules))
}

fn text(lights: &BTreeMap<u8, Light>, rules: &Rules) -> String {
    let mut lights = lights.clone();
    lights.extend(list_lights());
    // as Go's maps: in the order of the text
    let lights: BTreeMap<String, Value> = lights
        .iter()
        .map(|(cc, l)| (cc.to_string(), l.json()))
        .collect();
    let mut out = json!({ "led_configs": lights });
    // what is empty, off or 0 is left out
    if !rules.all.is_empty() {
        out["mappings"] = rules.rules_json();
    }
    for (key, on) in [
        ("remap_enabled", rules.on),
        ("remap_require_intercept", rules.only_intercept),
    ] {
        if on {
            out[key] = json!(true);
        }
    }
    for (key, n) in [
        ("remap_out_client", rules.client),
        ("remap_out_port", rules.port),
    ] {
        if n != 0 {
            out[key] = json!(n);
        }
    }
    format!("{out:#}")
}

impl Push {
    pub(super) fn load_config(&self) {
        let path = self.config.path.display();
        let (lights, rules) = match fs::read(&self.config.path) {
            Ok(all) => match read(&all) {
                Some(all) => all,
                None => return super::log!("midi config: {path} cannot be read, not used"),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => return,
            Err(e) => return super::log!("midi config: {path}: {e}"),
        };
        super::log!(
            "midi config: {} lights, {} remaps from {path}",
            lights.len(),
            rules.all.len()
        );
        *lock(&self.lights.config) = lights;
        *lock(&self.remap.0) = rules;
    }

    pub(super) fn save_config(&self) {
        let _one = lock(&self.config.write);
        let text = text(
            &lock(&self.lights.config).clone(),
            &lock(&self.remap.0).clone(),
        );
        if let Err(e) = replace(&self.config.path, text.as_bytes()) {
            super::log!("midi config: {}: {e}", self.config.path.display());
        }
    }
}

/// Another file beside it first: a power cut leaves the old one or the new one.
pub fn replace(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut new = path.as_os_str().to_owned();
    new.push(".tmp");
    let new = PathBuf::from(new);
    let write = || {
        let mut file = fs::File::create(&new)?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(&new, path)
    };
    write().inspect_err(|_| _ = fs::remove_file(&new))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: &str = r#"{
  "led_configs": {
    "102": {
      "mode": "exclusive",
      "color": 122,
      "group": "shadow-tabs"
    },
    "103": {
      "mode": "exclusive",
      "color": 122,
      "group": "shadow-tabs"
    },
    "23": {
      "mode": "momentary",
      "color": 127
    },
    "30": {
      "mode": "exclusive",
      "color": 127,
      "group": "settings-anchor"
    }
  }
}"#;

    #[test]
    fn same_text_as_go() {
        assert_eq!(text(&BTreeMap::new(), &Rules::default()), EMPTY);
    }

    #[test]
    fn what_is_written_is_read() {
        let (mut lights, mut rules) = read(EMPTY.as_bytes()).unwrap();
        lights.insert(20, Light::new("trigger", 5, ""));
        let rule = json!({"src_type": "cc", "src_num": 71, "relative": true, "out_type": "note", "out_max": 9, "name": "x"});
        let rule = Rule::read(&Fields::of(rule).unwrap()).ok().unwrap();
        rules.all.insert(rule.key(), rule);
        (rules.on, rules.client) = (true, 20);
        let (lights2, rules2) = read(text(&lights, &rules).as_bytes()).unwrap();
        assert_eq!((lights2, rules2.all), (lights, rules.all));
        assert!(rules2.on && !rules2.only_intercept && rules2.client == 20);
        assert!(read(b"{\"led_configs\": 3}").is_none());
        assert!(read(b"").is_none());
    }
}
