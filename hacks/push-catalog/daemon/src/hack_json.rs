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

    /// A binary alone is not enough: some have no server.
    pub fn needs_port(&self) -> bool {
        let ui = ["web_ui", "shadow_ui", "surface"];
        self.binary() != Binary::None && ui.iter().any(|key| truthy(self.get(key)))
    }

    /// With this port, and else as it was, in the form that Python gave it.
    pub fn with_port(mut self, port: u64) -> Vec<u8> {
        self.0.insert("port".into(), port.into());
        // json.dump(.., indent=2): the same, but all is ASCII. Other letters are only in texts
        let mut text = String::new();
        for c in format!("{:#}", Value::Object(self.0)).chars() {
            match c {
                '\n' | ' '..='~' => text.push(c),
                _ => {
                    let units = c.encode_utf16(&mut [0; 2]).to_vec();
                    text.extend(units.iter().map(|unit| format!("\\u{unit:04x}")));
                }
            }
        }
        text.into()
    }
}

/// As in Python: null, false, 0 and all empty things are not.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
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

    // self-test 3e
    #[test]
    fn who_needs_a_port() {
        for (json, want) in [
            (r#"{"binary":"x","web_ui":{"label":"X","path":"/"}}"#, true),
            (r#"{"binary":"x","shadow_ui":{"label":"X"}}"#, true),
            (
                r#"{"binary":"x","surface":{"label":"X","color":"sky"}}"#,
                true,
            ),
            (r#"{"binary":"x"}"#, false),
            (r#"{"binary":"","web_ui":{"label":"X"}}"#, false),
            (r#"{"web_ui":{"label":"X"}}"#, false),
            (r#"{"binary":"x","web_ui":{}}"#, false),
            (
                r#"{"binary":"x","web_ui":null,"surface":false,"shadow_ui":0}"#,
                false,
            ),
        ] {
            assert_eq!(load(json.as_bytes()).unwrap().needs_port(), want, "{json}");
        }
    }

    #[test]
    fn only_the_port_changes() {
        let text = |json: &str, port| {
            String::from_utf8(load(json.as_bytes()).unwrap().with_port(port)).unwrap()
        };
        assert_eq!(
            text(r#"{"z":1,"port":5,"a":2}"#, 7711),
            "{\n  \"z\": 1,\n  \"port\": 7711,\n  \"a\": 2\n}"
        );
        // as json.dump writes it
        let json = "{\"a\":\"\u{f6}\u{2014}\u{7f}\\u0001\\n\\\"/\u{1F600}\",\"b\":[],\"c\":{},\"\u{f6}\":[1,2.0,{\"x\":null}]}";
        assert_eq!(
            text(json, 7712),
            r#"{
  "a": "\u00f6\u2014\u007f\u0001\n\"/\ud83d\ude00",
  "b": [],
  "c": {},
  "\u00f6": [
    1,
    2.0,
    {
      "x": null
    }
  ],
  "port": 7712
}"#
        );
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
