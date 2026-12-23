//! hack.json of a hack. Can be anything: user ableton and every archive can write it.

use crate::file;
use serde_json::{Map, Value};
use std::io::ErrorKind;
use std::path::Path;

const LIMIT: u64 = 4 << 20;

pub struct HackJson(Map<String, Value>);

#[derive(Debug, PartialEq)]
pub enum Binary<'a> {
    None, // nothing to run, a Remote Script
    Is(&'a str),
    Bad, // must not get into a shell script
}

impl HackJson {
    /// Of the hack in this folder. None: missing, or cannot be used.
    pub fn load(dir: &Path) -> Option<HackJson> {
        match read(&dir.join("hack.json"))? {
            Value::Object(map) => Some(HackJson(map)),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    pub fn binary(&self) -> Binary<'_> {
        let fits = |b: u8| b.is_ascii_alphanumeric() || b"._+-/ ".contains(&b);
        match self.get("binary") {
            None => Binary::None,
            Some(Value::String(s)) if s.is_empty() => Binary::None,
            Some(Value::String(s))
                if s.bytes().all(fits) && !s.starts_with('/') && !s.contains("..") =>
            {
                Binary::Is(s)
            }
            Some(_) => Binary::Bad,
        }
    }
}

/// Why the hack in this folder can get no service. None: nothing is wrong.
pub fn trouble(dir: &Path) -> Option<String> {
    let text = match file::read(&dir.join("hack.json"), LIMIT) {
        Ok(text) => text,
        Err(e) if e.kind() != ErrorKind::NotFound => {
            return Some(format!("its hack.json cannot be read ({e})"));
        }
        Err(_) if dir.is_dir() => return Some("it has no hack.json".into()),
        Err(_) => return Some("its folder is gone".into()),
    };
    let why = match serde_json::from_slice(&text).map(HackJson) {
        Err(_) => "its hack.json is broken",
        Ok(hack) if hack.binary() == Binary::Bad => {
            "its hack.json names a binary that is not allowed"
        }
        Ok(_) => return None,
    };
    Some(why.into())
}

/// Any JSON file of 4 MiB at most.
pub fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&file::read(path, LIMIT).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::tests::Folder;
    use std::fs::{self, File};

    fn load(text: &[u8]) -> Option<HackJson> {
        let t = Folder::new();
        fs::write(t.0.join("hack.json"), text).unwrap();
        HackJson::load(&t.0)
    }

    #[test]
    fn what_cannot_be_used_is_none() {
        let t = Folder::new();
        assert!(HackJson::load(&t.0).is_none());
        fs::create_dir(t.0.join("hack.json")).unwrap();
        assert!(HackJson::load(&t.0).is_none());
        let deep = "[".repeat(1 << 20);
        for text in [
            "",
            "broken",
            "[\"a\"]",
            "5",
            "null",
            "{\"id\":\"a\",",
            &deep,
        ] {
            assert!(load(text.as_bytes()).is_none(), "{text:.20}");
        }
        assert!(load(b"{\"id\":\"\xff\"}").is_none());
    }

    #[test]
    fn a_very_big_one_is_not_read() {
        let t = Folder::new();
        let mut text = b"{\"id\":\"a\"}".to_vec();
        text.resize(LIMIT as usize, b' ');
        assert!(load(&text).is_some());
        text.push(b' ');
        assert!(load(&text).is_none());
        let big = File::create(t.0.join("hack.json")).unwrap();
        big.set_len(100 << 20).unwrap();
        assert!(HackJson::load(&t.0).is_none());
    }

    // W15
    #[test]
    fn binary_only_with_harmless_letters() {
        for (json, want) in [
            ("{}", Binary::None),
            (r#"{"binary":""}"#, Binary::None),
            (r#"{"binary":"run"}"#, Binary::Is("run")),
            (
                r#"{"binary":"bin/My_run-1.0+x"}"#,
                Binary::Is("bin/My_run-1.0+x"),
            ),
            (r#"{"binary":"my run"}"#, Binary::Is("my run")),
        ] {
            assert_eq!(load(json.as_bytes()).unwrap().binary(), want, "{json}");
        }
        for bad in [
            r#""ru\"n""#,
            r#""$HOME/run""#,
            r#""$(touch x)run""#,
            r#""`x`""#,
            r#""a\\b""#,
            r#""a\nb""#,
            r#""/bin/sh""#,
            r#""../b/run""#,
            r#""a/../../b""#,
            r#""é""#,
            "null",
            "5",
            "true",
            r#"["run"]"#,
        ] {
            let json = format!("{{\"binary\":{bad}}}");
            assert_eq!(
                load(json.as_bytes()).unwrap().binary(),
                Binary::Bad,
                "{json}"
            );
        }
    }
}
