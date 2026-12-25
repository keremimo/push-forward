//! What an install puts where, and what is written there. The service scripts and hack.json are built
//! in, the same bytes as install.sh writes: `lib/service.initd.in`, `service.initd`, `hack.json`.

use crate::brand;
use crate::update::swap::{self, cut};
use serde_json::Value;
use std::fs::{self, File, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, lchown, symlink};
use std::path::{Path, PathBuf};

const SERVICE: &str = include_str!("../../../../../lib/service.initd.in");
const DISPLAY: &str = include_str!("../../../../push-display/service.initd");
const META: &str = include_str!("../../../../../releasemeta.json");
const KNOWN_OS: &str = include_str!("../../../../push-display/known-os");
const CONFIGS: [(&str, &str); 3] = [
    (
        "push-catalog",
        include_str!("../../../../push-catalog/hack.json"),
    ),
    ("push-manager", include_str!("../../../hack.json")),
    (
        "push-display",
        include_str!("../../../../push-display/hack.json"),
    ),
];

/// Our three. The Catalog first: Push Manager's page asks it.
pub const HACKS: [&str; 3] = ["push-catalog", "push-manager", "push-display"];
/// On the Push. In the texts that we write, also in tests.
const BASE: &str = "/data/push-hack";
const SCRIPTS: &str = "data/Music/Ableton/User Library/Remote Scripts";

/// The Push, or in tests a folder that looks like it.
#[derive(Clone)]
pub struct Place(pub PathBuf);

impl Place {
    pub fn base(&self) -> PathBuf {
        self.0.join("data/push-hack")
    }
    pub fn data(&self) -> PathBuf {
        self.0.join("data")
    }
    /// Any VST3 plugin, also one that the user copied by hand.
    pub fn has_plugins(&self) -> bool {
        let all = std::fs::read_dir(self.data().join(".vst3"));
        let mut all = all.into_iter().flatten().flatten();
        all.any(|one| one.path().extension().is_some_and(|e| e == "vst3"))
    }
    pub fn hack(&self, id: &str) -> PathBuf {
        self.base().join("hacks").join(id)
    }
    pub fn guard(&self, name: &str) -> PathBuf {
        self.hack("push-display/guard").join(name)
    }
    pub fn init(&self, id: &str) -> PathBuf {
        self.0.join("etc/init.d").join(service_name(id))
    }
    pub fn push3(&self) -> PathBuf {
        self.0.join("etc/init.d/push3")
    }
    pub fn script(&self) -> PathBuf {
        self.0.join(SCRIPTS).join("PushHack")
    }

    /// Such as 3.23. The rule of start-guard.
    pub fn os(&self) -> Option<String> {
        let all = fs::read_to_string(self.0.join("etc/os-release")).ok()?;
        let line = all.lines().find_map(|l| l.strip_prefix("VERSION_ID="))?;
        let line = line.replace(['"', '\''], "");
        let version = line.rsplit_once("-v")?.1;
        let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        (!version.is_empty() && version.chars().all(plain)).then(|| version.into())
    }

    pub fn os_is_known(&self, version: &str) -> bool {
        KNOWN_OS.lines().any(|known| known == version)
            || self.word("allowed-os").as_deref() == Some(version)
    }

    /// Of the start check: `off`, `last`, ...
    pub fn word(&self, name: &str) -> Option<String> {
        let text = fs::read_to_string(self.guard(name)).ok()?;
        Some(text.trim().into())
    }

    /// Of files for the user of the Push app. It is fixed, whoever logs in.
    pub fn owner(&self) -> Result<Owner, String> {
        let number = |file: &str, name: &str| {
            let all = fs::read_to_string(self.0.join(file)).ok()?;
            let mut lines = all.lines().map(|l| l.split(':'));
            lines.find_map(|mut l| (l.next() == Some(name)).then(|| l.nth(1)?.parse().ok())?)
        };
        let both = (
            number("etc/passwd", "ableton"),
            number("etc/group", "users"),
        );
        let (Some(user), Some(group)) = both else {
            return Err("This does not look like a Push. Nothing was changed.".into());
        };
        Ok(Owner { user, group })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Owner {
    pub user: u32,
    pub group: u32,
}

pub const ROOT: Owner = Owner { user: 0, group: 0 };

pub fn service_name(id: &str) -> String {
    format!("push-hack-{id}")
}

fn layout() -> String {
    let all: Value = serde_json::from_str(META).unwrap_or_default();
    all["layout"].to_string()
}

/// For /etc/init.d.
pub fn service(id: &str) -> String {
    let (hack, logs) = (format!("{BASE}/hacks/{id}"), format!("{BASE}/logs"));
    let text = match id {
        "push-display" => DISPLAY,
        _ => SERVICE,
    };
    [
        ("SVC_NAME", service_name(id)),
        ("HACK_ID", id.into()),
        ("BINARY", format!("{hack}/{id}")),
        ("CONFIG", format!("{hack}/hack.json")),
        ("LOG", format!("{logs}/{id}.log")),
        ("HACK_DIR", hack),
        ("LOG_DIR", logs),
        ("LAYOUT", layout()),
    ]
    .iter()
    .fold(text.into(), |text, (name, value)| {
        text.replace(&format!("{{{{{name}}}}}"), value)
    })
}

/// hack.json for the Push: with the paths there.
pub fn config(id: &str) -> String {
    let text = CONFIGS.iter().find(|(name, _)| *name == id);
    let (first, rest) = text
        .and_then(|(_, t)| t.split_once('\n'))
        .unwrap_or_default();
    let paths = [
        ("_push_hack_dir", BASE.into()),
        ("_hack_dir", format!("{BASE}/hacks/{id}")),
    ];
    let paths = paths.map(|(name, path): (_, String)| format!("  \"{name}\": \"{path}\",\n"));
    let rest = rest.replace("${USER_DATA}", "/data");
    let rest = rest.replace("${CATALOG_URL}", brand::CATALOG_URL);
    format!("{first}\n{}{rest}", paths.concat())
}

/// A whole new file or the old one, at each moment.
pub fn put(from: &mut dyn Read, to: &Path, mode: u32, owner: Owner) -> Result<(), String> {
    let new = swap::beside(to, ".new");
    let mut made = || {
        swap::remove_all(&new)?;
        let mut file = File::create_new(&new)?;
        io::copy(from, &mut file)?;
        chown(&new, Some(owner.user), Some(owner.group))?;
        fs::set_permissions(&new, Permissions::from_mode(mode))?;
        file.sync_all()?;
        cut(|| format!("before {}", to.display()));
        fs::rename(&new, to)
    };
    let made = made().inspect_err(|_| _ = swap::remove_all(&new));
    cut(|| format!("after {}", to.display()));
    made.map_err(|e| format!("{}: {e}", to.display()))
}

/// Also those above it that are missing: with this owner.
pub fn folder(path: &Path, owner: Owner) -> Result<(), String> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(above) = path.parent() {
        folder(above, owner)?;
    }
    let made = fs::create_dir(path);
    let made = made.and_then(|()| chown(path, Some(owner.user), Some(owner.group)));
    made.map_err(|e| format!("{}: {e}", path.display()))
}

/// File, link or folder with all in it. Keeps owner and mode.
pub fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let is = fs::symlink_metadata(from)?;
    if is.is_symlink() {
        symlink(fs::read_link(from)?, to)?;
        return lchown(to, Some(is.uid()), Some(is.gid()));
    }
    if is.is_dir() {
        fs::create_dir(to)?;
        for one in fs::read_dir(from)? {
            let name = one?.file_name();
            copy(&from.join(&name), &to.join(&name))?;
        }
    } else {
        io::copy(&mut File::open(from)?, &mut File::create_new(to)?)?;
        File::open(to)?.sync_all()?;
    }
    chown(to, Some(is.uid()), Some(is.gid()))?;
    fs::set_permissions(to, Permissions::from_mode(is.mode() & 0o7777))
}
