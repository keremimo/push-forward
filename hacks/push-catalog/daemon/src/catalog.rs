//! The catalog: a list of hacks. Each one has its own release.json with version and archive.

use crate::fetch::Client;
use crate::file;
use crate::hack_json::{HackJson, truthy};
use crate::places::Places;
use crate::store::{is_half, valid_id};
use serde_json::{Value, json};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// For the catalog, and for release.json of an install.
const WAIT: Duration = Duration::from_secs(60);
/// For each release.json when the page wants all: Push Manager gives up after 5 s.
const EACH: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
/// Size of the catalog, and of each release.json: many of them are in memory at the same time.
const CATALOG: u64 = 4 << 20;
const RELEASE: u64 = 256 << 10;
/// Asked at the same time.
const TOGETHER: usize = 8;

pub fn client(registry: &str) -> Client {
    let name = format!("push-catalog/{}", crate::VERSION);
    Client::new(registry, &name, file::open)
}

/// The hacks in it.
pub fn load(client: &Client, registry: &str) -> Result<Vec<Value>, String> {
    if registry.is_empty() {
        return Err("no registry configured — set settings.registry in hack.json (or export PUSH_CATALOG_REGISTRY)".into());
    }
    let mut all = client.json(registry, WAIT, CATALOG)?.unwrap_or_default();
    if ![json!(2), json!("2")].contains(&all["catalog_version"]) {
        return Err("unsupported catalog_version".into());
    }
    match all["hacks"].take() {
        Value::Array(hacks) => Ok(hacks),
        _ => Err("the catalog has no list of add-ons".into()),
    }
}

pub fn find<'a>(hacks: &'a [Value], id: &str) -> Option<&'a Value> {
    hacks.iter().find(|h| h["id"] == id)
}

pub struct Release {
    pub version: String,
    pub archive: String, // address
}

pub fn release(client: &Client, url: &str) -> Result<Release, String> {
    let all = client.json(url, WAIT, RELEASE)?.unwrap_or_default();
    let text = |key| match &all[key] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let (version, archive) = (text("version"), text("download_url"));
    if version.is_empty() || archive.is_empty() {
        return Err(format!("invalid release.json at {url}"));
    }
    Ok(Release { version, archive })
}

/// Of its release.json.
pub fn address(entry: &Value) -> Option<String> {
    let text = |key: &str| entry[key].as_str().filter(|s| !s.is_empty());
    let own = text("release_url").map(String::from);
    own.or_else(|| {
        let (repo, branch) = (
            text("github_repo")?,
            text("default_branch").unwrap_or("main"),
        );
        Some(format!(
            "https://raw.githubusercontent.com/{repo}/{branch}/release.json"
        ))
    })
}

/// For the page: each hack with its version now, and with what is installed.
pub fn show(p: &Places, registry: &str) -> Result<Value, String> {
    let error = |why: String| format!("error: {why}");
    let client = client(registry);
    let hacks = load(&client, registry).map_err(error)?;
    if hacks.iter().any(|h| !h["id"].is_string()) {
        return Err(error("the catalog has an add-on without an id".into()));
    }
    let releases: Vec<_> = hacks.iter().map(|_| OnceLock::new()).collect();
    let next = AtomicUsize::new(0);
    let ask = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(hack) = hacks.get(i) else { return };
            let release = address(hack);
            let release = release.and_then(|url| client.whole_json(&url, EACH, RELEASE).ok()?);
            let _ = releases[i].set(shown(release.unwrap_or_default()));
        }
    };
    std::thread::scope(|s| {
        for _ in 1..TOGETHER.min(hacks.len()) {
            // no more threads to be had: those that are there do it
            let _ = std::thread::Builder::new().spawn_scoped(s, ask);
        }
        ask();
    });
    let all = hacks.iter().zip(releases);
    let all = all.map(|(hack, release)| row(p, hack, release.into_inner().unwrap_or_default()));
    Ok(all.collect())
}

/// Of a release.json for the page: version, released_at. A list or an object is neither.
fn shown(mut release: Value) -> [Value; 2] {
    ["version", "released_at"].map(|key| {
        let value = release.get_mut(key).map(Value::take).unwrap_or_default();
        Some(value)
            .filter(|v| !v.is_array() && !v.is_object())
            .unwrap_or_default()
    })
}

fn row(p: &Places, hack: &Value, [version, released_at]: [Value; 2]) -> Value {
    let mut row = json!({});
    for key in [
        "id",
        "name",
        "description",
        "author",
        "homepage",
        "github_repo",
        "requires",
    ] {
        row[key] = hack[key].clone();
    }
    let id = hack["id"].as_str().filter(|id| valid_id(id));
    let here = id.and_then(|id| HackJson::load(&p.hack(id)));
    let here = |key| {
        here.as_ref()
            .and_then(|h| h.get(key))
            .cloned()
            .unwrap_or_default()
    };
    let old = here("version");
    let new = truthy(Some(&old)) && truthy(Some(&version)) && old != version;
    // a half one says that it is the old version, or even the new one
    let half = id.is_some_and(|id| p.hack(id).is_dir() && is_half(p, id));
    row["update_available"] = (new || half).into();
    row["version"] = version;
    row["released_at"] = released_at;
    row["installed_version"] = old;
    row["port"] = here("port");
    row["web_ui"] = here("web_ui");
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::tests::Site;
    use crate::lock::tests::Folder;
    use crate::places::tests::below;
    use std::fs;
    use std::time::Instant;

    fn serve(site: &Site, hacks: Value) -> String {
        let text = json!({"catalog_version": 2, "hacks": hacks}).to_string();
        site.put("/catalog.json", text.as_bytes());
        site.url("/catalog.json")
    }

    fn hacks(registry: &str) -> Result<Vec<Value>, String> {
        load(&client(registry), registry)
    }

    // self-test 1 and 2
    #[test]
    fn our_own_catalog() {
        let own = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../catalog/catalog.json");
        if !std::path::Path::new(own).exists() {
            return; // tests in Docker have no copy of it
        }
        let all = hacks(&format!("file://{own}")).unwrap();
        assert_eq!(
            find(&all, "keyboard-visualizer").unwrap()["default_branch"],
            "main"
        );
        assert!(find(&all, "nope-not-real").is_none());
    }

    #[test]
    fn catalogs_that_cannot_be_used() {
        assert_eq!(
            hacks("").unwrap_err(),
            "no registry configured — set settings.registry in hack.json (or export PUSH_CATALOG_REGISTRY)"
        );
        let site = Site::new();
        let registry = site.url("/catalog.json");
        let why = hacks(&registry).unwrap_err();
        assert!(
            why.starts_with(&format!("download failed: {registry} (")),
            "{why}"
        );
        for (text, why) in [
            ("", "unsupported catalog_version"),
            ("broken", "unsupported catalog_version"),
            ("[]", "unsupported catalog_version"),
            (
                r#"{"catalog_version":1,"hacks":[]}"#,
                "unsupported catalog_version",
            ),
            (
                r#"{"catalog_version":2}"#,
                "the catalog has no list of add-ons",
            ),
            (
                r#"{"catalog_version":2,"hacks":{}}"#,
                "the catalog has no list of add-ons",
            ),
        ] {
            site.put("/catalog.json", text.as_bytes());
            assert_eq!(hacks(&registry).unwrap_err(), why, "{text}");
        }
        for text in [
            r#"{"catalog_version":2,"hacks":[]}"#,
            r#"{"catalog_version":"2","hacks":[]}"#,
        ] {
            site.put("/catalog.json", text.as_bytes());
            assert_eq!(hacks(&registry).as_deref(), Ok(&[][..]), "{text}");
        }
    }

    // self-test 3
    #[test]
    fn releases() {
        let site = Site::new();
        let c = client(&site.url("/"));
        let url = site.url("/r.json");
        let entry = json!({"id": "a", "release_url": url, "github_repo": "me/a"});
        assert_eq!(address(&entry), Some(url.clone()));
        for (text, version) in [
            (r#"{"version":"0.1.0","download_url":"x"}"#, "0.1.0"),
            (r#"{"version":7,"download_url":"x"}"#, "7"),
        ] {
            site.put("/r.json", text.as_bytes());
            let r = release(&c, &url).unwrap();
            assert_eq!((r.version.as_str(), r.archive.as_str()), (version, "x"));
        }
        // complete, but the server has promised more; then a cut one
        let text = br#"{"version":"1","download_url":"x"}"#;
        site.raw("/r.json", "200 OK\r\nContent-Length: 999", text, false);
        assert_eq!(release(&c, &url).unwrap().version, "1");
        site.raw(
            "/r.json",
            "200 OK\r\nContent-Length: 999",
            &text[..20],
            false,
        );
        let why = release(&c, &url).err().unwrap();
        assert!(
            why.starts_with(&format!("download failed: {url} (")),
            "{why}"
        );
        for bad in [
            "",
            "broken",
            "[]",
            "{}",
            r#"{"version":"1"}"#,
            r#"{"version":"","download_url":"x"}"#,
            r#"{"version":null,"download_url":"x"}"#,
        ] {
            site.put("/r.json", bad.as_bytes());
            let why = release(&c, &url).err().unwrap();
            assert_eq!(why, format!("invalid release.json at {url}"), "{bad}");
        }
        let none = json!({"id": "a", "release_url": null, "github_repo": ""});
        assert_eq!(address(&none), None);
        let raw = "https://raw.githubusercontent.com/me/a";
        for (entry, want) in [
            (json!({"github_repo": "me/a"}), "main"),
            (json!({"github_repo": "me/a", "default_branch": "x"}), "x"),
        ] {
            assert_eq!(
                address(&entry).unwrap(),
                format!("{raw}/{want}/release.json")
            );
        }
    }

    // self-test 3b
    #[test]
    fn what_the_page_gets() {
        let (t, site) = (Folder::new(), Site::new());
        let p = below(&t.0);
        for (id, text) in [
            (
                "older",
                r#"{"version":"0.0.9","port":7799,"web_ui":{"label":"X","path":"/"}}"#,
            ),
            ("same", r#"{"version":"0.1.0"}"#),
            ("broken", "[]"),
            ("silent", r#"{"version":"0.0.9"}"#),
        ] {
            fs::create_dir_all(p.hack(id)).unwrap();
            fs::write(p.hack(id).join("hack.json"), text).unwrap();
        }
        site.put(
            "/r",
            br#"{"version":"0.1.0","released_at":"2026-01-01T00:00:00Z"}"#,
        );
        site.raw("/silent", "200 OK\r\nContent-Length: 5", b"", true);
        let text = br#"{"version":"0.1.0"}"#;
        site.raw("/short", "200 OK\r\nContent-Length: 999", text, false);
        let entry = |id: &str, path: &str| json!({"id": id, "name": "N", "author": "me", "release_url": site.url(path), "other": 1});
        let registry = serve(
            &site,
            json!([
                entry("older", "/r"),
                entry("silent", "/silent"),
                entry("same", "/r"),
                entry("broken", "/r"),
                entry("gone", "/gone"),
                entry("short", "/short"),
                {"id": "none"},
                entry("../hacks/older", "/r")
            ]),
        );
        let plain = |id: &str, more: Value| {
            let mut all = json!({"id": id, "name": "N", "description": null, "author": "me", "homepage": null,
                "github_repo": null, "requires": null, "version": null, "released_at": null,
                "installed_version": null, "port": null, "web_ui": null, "update_available": false});
            all.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            all
        };
        let new = |id: &str, more: Value| {
            let mut all = plain(
                id,
                json!({"version": "0.1.0", "released_at": "2026-01-01T00:00:00Z"}),
            );
            all.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            all
        };
        let want = json!([
            new(
                "older",
                json!({"installed_version": "0.0.9", "port": 7799, "web_ui": {"label": "X", "path": "/"}, "update_available": true})
            ),
            plain("silent", json!({"installed_version": "0.0.9"})),
            new("same", json!({"installed_version": "0.1.0"})),
            new("broken", json!({})),
            plain("gone", json!({})),
            plain("short", json!({})), // the server has promised more
            plain("none", json!({"name": null, "author": null})),
            new("../hacks/older", json!({})), // its id is no path of ours
        ]);
        assert_eq!(show(&p, &registry).unwrap(), want);
        let registry = serve(&site, json!([{"name": "x"}]));
        assert_eq!(
            show(&p, &registry).unwrap_err(),
            "error: the catalog has an add-on without an id"
        );
        let why = show(&p, &site.url("/none")).unwrap_err();
        assert!(why.starts_with("error: download failed: "), "{why}");
    }

    #[test]
    fn a_slow_one_does_not_hold_up_the_page() {
        let (t, site) = (Folder::new(), Site::new());
        site.slow("/r");
        let registry = serve(&site, json!([{"id": "a", "release_url": site.url("/r")}]));
        let start = Instant::now();
        assert_eq!(
            show(&below(&t.0), &registry).unwrap()[0]["version"],
            Value::Null
        );
        assert!(start.elapsed() < EACH * 5, "{:?}", start.elapsed());
    }

    // W7
    #[test]
    fn a_release_that_is_too_big() {
        let (t, site) = (Folder::new(), Site::new());
        let (c, url) = (client(&site.url("/")), site.url("/r"));
        let registry = serve(&site, json!([{"id": "a", "release_url": url}]));
        let page = || show(&below(&t.0), &registry).unwrap()[0]["version"].clone();
        let mut text = br#"{"version":"1","download_url":"x"}"#.to_vec();
        text.resize(RELEASE as usize, b' ');
        site.put("/r", &text);
        assert_eq!(release(&c, &url).unwrap().version, "1");
        assert_eq!(page(), "1");
        text.push(b' ');
        site.put("/r", &text);
        let why = release(&c, &url).err().unwrap();
        assert_eq!(why, format!("download failed: {url} (more than 256 KiB)"));
        assert_eq!(page(), Value::Null);
    }

    /// Of each release.json only what the page shows stays in memory.
    #[test]
    fn what_stays_of_a_release() {
        let all = json!({"version": "1", "released_at": 5, "more": [0, 0], "download_url": "x"});
        assert_eq!(shown(all), [json!("1"), json!(5)]);
        assert_eq!(
            shown(json!({"version": [0, 0]})),
            [Value::Null, Value::Null]
        );
        assert_eq!(shown(json!([])), [Value::Null, Value::Null]);
    }

    // W14
    #[test]
    fn eight_are_asked_at_the_same_time() {
        let (t, site) = (Folder::new(), Site::new());
        site.raw("/r", "200 OK\r\nContent-Length: 5", b"", true);
        let entry = json!({"id": "a", "release_url": site.url("/r")});
        let registry = serve(&site, json!(vec![entry; TOGETHER * 2]));
        let start = Instant::now();
        let all = show(&below(&t.0), &registry).unwrap();
        assert_eq!(all.as_array().unwrap().len(), 16);
        let took = start.elapsed();
        assert!(took >= EACH * 2 && took < EACH * 5, "{took:?}");
    }
}
