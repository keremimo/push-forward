//! The user's two switches. A missing or broken file: both on. No address in it: user ableton can
//! write this file. Bench builds have theirs built in.

use crate::folders::go_text;
use crate::whole;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Switches {
    pub auto: bool,
    pub prerelease: bool,
}

pub struct Settings {
    path: PathBuf,
    now: Mutex<Switches>,
}

impl Settings {
    pub fn open(path: PathBuf) -> Settings {
        let read = || {
            let all: Value = serde_json::from_slice(&whole::read(&path, 64 << 10).ok()?).ok()?;
            let all = all.as_object()?;
            // a switch that is not there is off, as in Go
            let on = |key| all.get(key).map_or(Some(false), Value::as_bool);
            Some(Switches {
                auto: on("auto_check")?,
                prerelease: on("include_prerelease")?,
            })
        };
        let now = read().unwrap_or(Switches {
            auto: true,
            prerelease: true,
        });
        Settings {
            path,
            now: Mutex::new(now),
        }
    }

    pub fn get(&self) -> Switches {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// None: stays.
    pub fn set(&self, auto: Option<bool>, prerelease: Option<bool>) -> Result<(), String> {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let next = Switches {
            auto: auto.unwrap_or(now.auto),
            prerelease: prerelease.unwrap_or(now.prerelease),
        };
        let text = json!({ "auto_check": next.auto, "include_prerelease": next.prerelease });
        whole::write(&self.path, go_text(&text, 2).as_bytes()).map_err(|e| e.to_string())?;
        *now = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;

    #[test]
    fn both_are_on_and_a_change_stays() {
        let t = Folder::new();
        let path = t.0.join("update/settings.json");
        let open = || Settings::open(path.clone());
        let is = |auto, prerelease| Switches { auto, prerelease };
        assert_eq!(open().get(), is(true, true));
        open().set(Some(false), None).unwrap();
        assert_eq!(open().get(), is(false, true));
        let text = "{\n  \"auto_check\": false,\n  \"include_prerelease\": true\n}";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        // "url" of older builds: another address could come in with it
        std::fs::write(
            &path,
            r#"{"auto_check":true,"include_prerelease":true,"url":"http://x"}"#,
        )
        .unwrap();
        open().set(None, Some(false)).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("url"));
        assert_eq!(open().get(), is(true, false));
        std::fs::write(&path, "{broken").unwrap();
        assert_eq!(open().get(), is(true, true));
    }
}
