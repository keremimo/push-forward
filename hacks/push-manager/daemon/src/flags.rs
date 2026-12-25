//! Options of the program and hack.json: as Go's `flag` and `json` read them, because scripts of old
//! releases use them.

use crate::brand;
use crate::update::finish::FINISH;
use crate::update::sign;
use serde_json::{Value, json};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::{env, fs};

/// The worker, see watch.rs. No word of it says push-manager: /api/stats and scripts of hacks find our
/// program by that name.
pub const WORKER: &str = "-worker";

const HACKS: &str = "/data/push-hack/hacks";
const SCRIPTS: &str = "/data/Music/Ableton/User Library/Remote Scripts";

const USAGE: &str = "Usage of push-manager:
  -config string
    \tpath to hack.json config file (default \"hack.json\")
  -port int
    \toverride port from config
  -version
    \tprint the release this binary is from and exit
  -product
    \tprint the name of the product and exit
  -release-keys
    \tprint the numbers of the keys that updates must be signed with, one per line, and exit
  -setup look|install|repair|uninstall|state|report|clean
    \tinternal: for the installer app, must be first
  -finish-update
    \tinternal: restart services after an update and check them
  -update-dir string
    \tinternal: the update directory, with -finish-update";

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Do {
    /// Be Push Manager, with this hack.json and port. 0: the one in the file.
    Run(PathBuf, u16),
    /// Print it and end.
    Say(String),
    /// The helper of an update, with its folder.
    Finish(PathBuf),
    /// End with this code and text.
    End(i32, String),
}

/// `args`: without our own name.
pub fn read(args: &[OsString]) -> Do {
    let bad = |why: String| Do::End(2, format!("{why}\n{USAGE}"));
    let (mut config, mut port, mut dir) = (PathBuf::from("hack.json"), 0, PathBuf::new());
    let mut on: Vec<&str> = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let text = arg.as_bytes();
        let Some(name) = text.strip_prefix(b"-").filter(|name| !name.is_empty()) else {
            break; // the first that is no option ends them
        };
        let name = name.strip_prefix(b"-").unwrap_or(name);
        if name.is_empty() {
            break;
        }
        let (name, value) = match name.iter().position(|b| *b == b'=') {
            Some(at) => (&name[..at], Some(OsStr::from_bytes(&name[at + 1..]))),
            None => (name, None),
        };
        let name = String::from_utf8_lossy(name).into_owned();
        let known = [
            "version",
            "product",
            "release-keys",
            "finish-update",
            "finish-in-rust",
        ];
        if let Some(known) = known.into_iter().find(|known| *known == name) {
            match value.map(OsStr::as_bytes) {
                None | Some(b"1" | b"t" | b"T" | b"true" | b"TRUE" | b"True") => on.push(known),
                Some(b"0" | b"f" | b"F" | b"false" | b"FALSE" | b"False") => {
                    on.retain(|name| *name != known)
                }
                Some(_) => return bad(format!("invalid boolean value for -{name}")),
            }
            continue;
        }
        match &*name {
            "h" | "help" => return Do::End(0, USAGE.into()),
            "config" | "port" | "update-dir" => {}
            _ => return bad(format!("flag provided but not defined: -{name}")),
        }
        let Some(value) = value.or_else(|| rest.next().map(OsString::as_os_str)) else {
            return bad(format!("flag needs an argument: -{name}"));
        };
        match &*name {
            "config" => config = value.into(),
            "update-dir" => dir = value.into(),
            _ => match value.to_str().and_then(|v| v.parse().ok()) {
                Some(n) => port = n,
                None => return bad(format!("invalid value {value:?} for flag -port")),
            },
        }
    }
    let on = |name| on.contains(&name);
    if on("version") {
        Do::Say(brand::VERSION.into())
    } else if on("product") {
        Do::Say(brand::NAME.into())
    } else if on("release-keys") {
        match keys() {
            Ok(keys) => Do::Say(keys.join("\n")),
            Err(e) => Do::End(1, e),
        }
    } else if on(&FINISH[1..]) {
        Do::Finish(dir)
    } else {
        Do::Run(config, port)
    }
}

/// Of a bench build, and of all others.
fn key_texts() -> (&'static str, &'static str) {
    match sign::is_bench(brand::VERSION) {
        true => ("", brand::RELEASE_KEYS),
        false => (brand::RELEASE_KEYS, ""),
    }
}

/// That releases for this build must be signed with.
pub fn release_keys() -> Result<Vec<sign::Key>, String> {
    let (release, bench) = key_texts();
    sign::built_in(brand::VERSION, release, bench)
}

fn keys() -> Result<Vec<String>, String> {
    Ok(release_keys()?.into_iter().map(|key| key.number).collect())
}

/// What the worker gets: `hello` as `Hello::read` wants it, and what only the front needs.
pub fn settings(config: &Path, port: u16) -> Result<Value, String> {
    let named = |e: String| format!("load config: {}: {e}", config.display());
    let text = fs::read(config).map_err(|e| named(e.to_string()))?;
    let file: Value = serde_json::from_slice(&text).map_err(|e| named(e.to_string()))?;
    let here = env::current_dir().map_err(|e| named(e.to_string()))?;
    let dir = clean(&here.join(config));
    let dir = dir.parent().unwrap_or(Path::new("/"));
    let home = env::var_os("HOME").map(PathBuf::from);
    let environment = env::vars_os().map(|(name, value)| [name, value].join(OsStr::new("=")));
    let environment = environment
        .filter_map(|pair| pair.into_string().ok())
        .collect();
    of(&file, port, dir, home, environment).map_err(|field| named(format!("bad {field}")))
}

fn of(
    file: &Value,
    port: u16,
    dir: &Path,
    home: Option<PathBuf>,
    environment: Vec<String>,
) -> Result<Value, &'static str> {
    // not there or null: Go's zero
    let text = |key: &'static str| match &file[key] {
        Value::Null => Ok(""),
        value => value.as_str().ok_or(key),
    };
    let number = |from: &Value, key: &'static str| match &from[key] {
        Value::Null => Ok(0),
        value => value.as_i64().ok_or(key),
    };
    let settings = &file["settings"];
    let yes = |key: &'static str| match &settings[key] {
        Value::Null => Ok(false),
        value => value.as_bool().ok_or(key),
    };
    if !file.is_object() {
        return Err("text, no JSON object");
    }
    let port = match (port, number(file, "port")?) {
        (0, 0) => 7701,
        (0, n) => u16::try_from(n).map_err(|_| "port")?,
        (n, _) => n,
    };
    let most = match number(settings, "max_upload_size_mb")? {
        0 => 512,
        n => n.max(0),
    };
    let mut roots = Vec::new();
    let all = match &file["allowed_roots"] {
        Value::Null => &[][..],
        all => all.as_array().ok_or("allowed_roots")?,
    };
    for root in all {
        let root = root.as_str().ok_or("allowed_roots")?;
        let root = match (root.strip_prefix("~/"), &home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => root.into(),
        };
        roots.push(clean(&Path::new("/").join(root)));
    }
    let hacks = dir.parent().unwrap_or(dir);
    let top = hacks.parent().unwrap_or(hacks);
    let update = top.join("update");
    let (release_keys, bench_keys) = key_texts();
    let recipes = include_str!("../../src/plugins/recipes.json");
    let recipes: Value = serde_json::from_str(recipes).unwrap_or_default();
    let hello = json!({
        "version": brand::VERSION,
        "name": text("name")?,
        "config_dir": dir,
        "roots": roots,
        "show_hidden": yes("show_hidden_files")?,
        "read_only": yes("read_only")?,
        "max_upload_mb": most,
        "quiet": false,
        "files": "/data",
        "media": "/run/media",
        "owns": ["plugins", "presets", "screen", "updates"],
        "plugins": {
            "dir": "/data/push-hack/plugins",
            "vst3": "/data/.vst3",
            "library": "/data/Music/Ableton/User Library",
            "configs": "/data/.config/Ableton",
            "database": "/data/.local/share/Ableton/Live Database/Live-plugins-1.db",
            "folders": "/data/push-hack/plugin-folders.json",
            "racks": "/data/push-hack/pluginracks",
            "push_display": format!("{HACKS}/push-display"),
            "backup": "/data/push-hack/backup/Preferences.cfg.bak",
            "marker": "/data/push-hack/plugins/live-stopped",
        },
        "recipes": recipes,
        "environment": environment,
        "bridge_url": brand::BRIDGE_URL,
        "updates": {
            "url": brand::UPDATE_URL,
            "slug": brand::SLUG,
            "release_keys": release_keys,
            "bench_keys": bench_keys,
            "dir": update,
            "hacks": hacks,
            "logs": top.join("logs"),
            "script": format!("{SCRIPTS}/PushHack"),
            "init": "/etc/init.d",
        },
        "presets": {
            "index": dir.join("presets.json"),
            "meta": dir.join("preset_meta.json"),
            "music": "/data/Music/Ableton",
        },
        "script": SCRIPTS,
    });
    Ok(json!({
        "hello": hello,
        "front": { "version": text("version")?, "port": port },
    }))
}

/// Without "." and "..", as Go's filepath.Clean. `path` is absolute.
pub fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::ParentDir => _ = out.pop(),
            Component::Normal(name) => out.push(name),
            _ => {}
        }
    }
    out
}

/// PATH, or what Go took without one.
pub fn path() -> OsString {
    let path = env::var_os("PATH").filter(|path| !path.is_empty());
    path.unwrap_or_else(|| OsString::from_vec(b"/usr/sbin:/usr/bin:/sbin:/bin".to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Hello;

    fn asked(args: &str) -> Do {
        read(
            &args
                .split_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn options_as_go_reads_them() {
        let run = |config: &str, port| Do::Run(config.into(), port);
        assert_eq!(asked(""), run("hack.json", 0));
        assert_eq!(asked("-config /a/hack.json"), run("/a/hack.json", 0));
        assert_eq!(asked("--config=/a -port 7799"), run("/a", 7799));
        assert_eq!(asked("-port=1 rest -version"), run("hack.json", 1));
        assert_eq!(asked("-version"), Do::Say("dev".into()));
        assert_eq!(asked("--version=true"), Do::Say("dev".into()));
        assert_eq!(asked("-version=false"), run("hack.json", 0));
        assert_eq!(asked("-product"), Do::Say(brand::NAME.into()));
        assert_eq!(asked("-release-keys"), Do::Say(String::new()));
        let finish = Do::Finish("/data/u".into());
        assert_eq!(asked("-finish-update -update-dir /data/u"), finish);
        // so an update from a release with Go and Rust calls it
        assert_eq!(
            asked("-finish-update -finish-in-rust -update-dir /data/u"),
            finish
        );
        for bad in [
            "-nonsense",
            "-config",
            "-port x",
            "-port -1",
            "-version=maybe",
        ] {
            assert!(matches!(asked(bad), Do::End(2, _)), "{bad}");
        }
        assert!(matches!(asked("-h"), Do::End(0, _)));
    }

    #[test]
    fn settings_come_from_the_file() {
        let shipped: Value = serde_json::from_str(include_str!("../../hack.json")).unwrap();
        let dir = Path::new("/data/push-hack/hacks/push-manager");
        let home = Some(PathBuf::from("/home/ableton"));
        let read = |file: &Value, port| of(file, port, dir, home.clone(), vec!["A=b".into()]);
        let all = read(&shipped, 0).unwrap();
        assert_eq!(all["front"]["port"], 7701);
        let hello = Hello::read(&all["hello"]).unwrap();
        assert!(hello.plugins.is_some() && !hello.recipes.is_empty());
        let updates = hello.updates.unwrap();
        assert_eq!(updates.dir, Path::new("/data/push-hack/update"));
        assert_eq!(updates.hacks, Path::new("/data/push-hack/hacks"));
        assert_eq!(hello.presets.unwrap().index, dir.join("presets.json"));

        let own = json!({"name": "x", "allowed_roots": ["~/a", "/b/../c/", "/run/media"],
            "settings": {"max_upload_size_mb": -5, "read_only": true}});
        let all = read(&own, 7799).unwrap();
        assert_eq!(all["front"]["port"], 7799);
        let hello = Hello::read(&all["hello"]).unwrap();
        let roots = ["/home/ableton/a", "/c", "/run/media"].map(PathBuf::from);
        assert_eq!(hello.roots, roots);
        assert_eq!((hello.max_upload_mb, hello.read_only), (0, true));
        assert_eq!(read(&json!({}), 0).unwrap()["hello"]["max_upload_mb"], 512);
        for bad in [
            json!([]),
            json!({"port": "x"}),
            json!({"port": 70000}),
            json!({"name": 1}),
        ] {
            assert!(read(&bad, 0).is_err(), "{bad}");
        }
    }
}
