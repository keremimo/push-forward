//! hack.json of Push Catalog itself: port and address of the catalog.

use crate::file;
use serde_json::Value;
use std::path::Path;

const LIMIT: u64 = 4 << 20;

#[derive(Debug, PartialEq)]
pub struct Config {
    pub port: i64, // as in the file. listening checks it
    pub registry: String,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            port: 7702,
            registry: String::new(),
        }
    }
}

/// Missing or empty file: defaults, and a line for the log. Broken file: Err.
pub fn load(path: &Path) -> Result<(Config, Option<String>), String> {
    let show = path.display();
    let note = match file::read(path, LIMIT) {
        Err(_) => format!("no config at {show}, using defaults"),
        Ok(b) if b.trim_ascii().is_empty() => format!("empty config {show}, using defaults"),
        Ok(b) => {
            let config = read(&String::from_utf8_lossy(&b));
            return config
                .map(|c| (c, None))
                .map_err(|e| format!("bad {show}: {e}"));
        }
    };
    Ok((Config::default(), Some(note)))
}

// Go took keys in any case and null as "not there"
fn read(text: &str) -> Result<Config, String> {
    let mut config = Config::default();
    let all: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    for (key, value) in fields(&all, "it")? {
        if key.eq_ignore_ascii_case("port") && !value.is_null() {
            config.port = value.as_i64().ok_or("port is not a whole number")?;
        } else if key.eq_ignore_ascii_case("settings") {
            for (key, value) in fields(value, "settings")? {
                if key.eq_ignore_ascii_case("registry") && !value.is_null() {
                    config.registry = value.as_str().ok_or("registry is not a text")?.into();
                }
            }
        }
    }
    Ok(config)
}

fn fields<'a>(
    value: &'a Value,
    what: &str,
) -> Result<impl Iterator<Item = (&'a String, &'a Value)>, String> {
    match value {
        Value::Null => Ok(None.into_iter().flatten()),
        Value::Object(map) => Ok(Some(map).into_iter().flatten()),
        _ => Err(format!("{what} is not an object")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(port: i64, registry: &str) -> Result<Config, String> {
        Ok(Config {
            port,
            registry: registry.into(),
        })
    }

    #[test]
    fn reads_port_and_registry() {
        assert_eq!(
            read(
                r#"{"id":"push-catalog","port":7799,"settings":{"_comment":"x","registry":"https://a/b"}}"#
            ),
            config(7799, "https://a/b")
        );
        for text in [
            "{}",
            "null",
            r#"{"settings":{}}"#,
            r#"{"port":null,"settings":null}"#,
            r#"{"settings":{"registry":null}}"#,
        ] {
            assert_eq!(read(text), config(7702, ""), "{text}");
        }
        assert_eq!(
            read(r#"{"Port":1,"SETTINGS":{"Registry":"r"}}"#),
            config(1, "r")
        ); // as Go reads it
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        for text in [
            "broken",
            "[]",
            "7",
            r#"{"port":"7702"}"#,
            r#"{"port":7702.5}"#,
            r#"{"settings":[]}"#,
            r#"{"settings":{"registry":1}}"#,
            "{} x",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn missing_file_is_no_error() {
        let (c, note) = load(Path::new("/nowhere/hack.json")).unwrap();
        assert_eq!(Ok(c), config(7702, ""));
        assert_eq!(
            note.unwrap(),
            "no config at /nowhere/hack.json, using defaults"
        );
        let t = crate::lock::tests::Folder::new();
        let file = t.0.join("hack.json");
        std::fs::write(&file, " \n").unwrap();
        let (c, note) = load(&file).unwrap();
        assert_eq!(Ok(c), config(7702, ""));
        let want = format!("empty config {}, using defaults", file.display());
        assert_eq!(note.unwrap(), want);
    }

    #[test]
    fn a_pipe_does_not_stop_the_start() {
        let t = crate::lock::tests::Folder::new();
        let file = t.0.join("hack.json");
        crate::lock::tests::pipe(&file);
        let (c, note) = crate::lock::tests::soon(move || load(&file)).unwrap();
        assert_eq!(Ok(c), config(7702, ""));
        assert!(note.unwrap().starts_with("no config at "));
    }
}
