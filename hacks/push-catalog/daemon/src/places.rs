//! all folders. Other ones only for tests, from the environment.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

const LIBRARY: &str = "/data/Music/Ableton/User Library";

pub struct Places {
    pub push_hack: PathBuf,
    pub initd: PathBuf,
    pub rc: PathBuf, // has rc2.d and so on
    /// Knows only the real /etc. None: we make the links.
    pub update_rc: Option<PathBuf>,
    pub vst3: PathBuf,
    pub presets: PathBuf,
    pub remote_scripts: PathBuf,
    pub pid_files: PidFiles,
    /// Init scripts and hacks get these too, as they always did.
    pub env: Vec<(&'static str, String)>,
}

pub enum PidFiles {
    VarRun,
    One(PathBuf), // PIDF, the init script reads it too
    #[cfg(test)]
    In(PathBuf),
}

impl Places {
    pub fn from_env() -> Places {
        Places::from(|name| std::env::var_os(name))
    }

    /// Empty is not set, as in the shell.
    fn from(env: impl Fn(&str) -> Option<OsString>) -> Places {
        let set = |name| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let place = |name, usual: &str| set(name).unwrap_or_else(|| usual.into());
        let initd = place("PUSH_HACK_INITD_DIR", "/etc/init.d");
        let rc = place("PUSH_HACK_RC_DIR", "/etc");
        let real = initd == Path::new("/etc/init.d") && rc == Path::new("/etc");
        Places {
            push_hack: place("PUSH_HACK_DIR", "/data/push-hack"),
            initd,
            rc,
            update_rc: real.then(|| "update-rc.d".into()),
            vst3: place("PUSH_CATALOG_VST3_DIR", "/data/.vst3"),
            presets: place("PUSH_CATALOG_PRESETS_DIR", &format!("{LIBRARY}/Presets")),
            remote_scripts: format!("{LIBRARY}/Remote Scripts").into(),
            pid_files: set("PIDF").map_or(PidFiles::VarRun, PidFiles::One),
            env: vec![("PUSH_CATALOG_VERSION", crate::VERSION.into())],
        }
    }

    pub fn hacks(&self) -> PathBuf {
        self.push_hack.join("hacks")
    }

    pub fn hack(&self, id: &str) -> PathBuf {
        self.hacks().join(id)
    }

    pub fn logs(&self) -> PathBuf {
        self.push_hack.join("logs")
    }

    /// Which hacks are on: one id per line, sorted. A system update empties /etc, not /data.
    pub fn list(&self) -> PathBuf {
        self.push_hack.join("enabled-hacks")
    }

    /// Hacks whose files are being replaced, one id per line. Left there: that was cut.
    pub fn half(&self) -> PathBuf {
        self.push_hack.join("half-installed")
    }

    pub fn script(&self, id: &str) -> PathBuf {
        self.initd.join(service(id))
    }

    pub fn pid_file(&self, id: &str) -> PathBuf {
        let name = format!("{}.pid", service(id));
        match &self.pid_files {
            PidFiles::VarRun => Path::new("/var/run").join(name),
            PidFiles::One(file) => file.clone(),
            #[cfg(test)]
            PidFiles::In(dir) => dir.join(name),
        }
    }
}

pub fn service(id: &str) -> String {
    format!("push-hack-{id}")
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// All folders under this one.
    pub fn below(dir: &Path) -> Places {
        Places {
            push_hack: dir.join("data"),
            initd: dir.join("initd"),
            rc: dir.join("etc"),
            update_rc: None,
            vst3: dir.join("vst3"),
            presets: dir.join("library/Presets"),
            remote_scripts: dir.join("library/Remote Scripts"),
            pid_files: PidFiles::In(dir.join("run")),
            env: Vec::new(),
        }
    }

    #[test]
    fn folders_of_a_push_and_others() {
        let p = Places::from(|name| (name == "PUSH_HACK_DIR").then(OsString::new));
        let is = |path: PathBuf, want: &str| assert_eq!(path, Path::new(want));
        is(p.hack("a"), "/data/push-hack/hacks/a");
        is(p.list(), "/data/push-hack/enabled-hacks");
        is(p.script("a"), "/etc/init.d/push-hack-a");
        is(p.pid_file("a"), "/var/run/push-hack-a.pid");
        is(p.rc, "/etc");
        is(p.update_rc.unwrap(), "update-rc.d");
        is(p.vst3, "/data/.vst3");
        is(p.presets, "/data/Music/Ableton/User Library/Presets");
        is(
            p.remote_scripts,
            "/data/Music/Ableton/User Library/Remote Scripts",
        );

        let p = Places::from(|name| Some(format!("/t/{name}").into()));
        is(p.logs(), "/t/PUSH_HACK_DIR/logs");
        is(p.script("a"), "/t/PUSH_HACK_INITD_DIR/push-hack-a");
        is(p.pid_file("a"), "/t/PIDF");
        is(p.rc, "/t/PUSH_HACK_RC_DIR");
        assert_eq!(p.update_rc, None);
        is(p.vst3, "/t/PUSH_CATALOG_VST3_DIR");
        is(p.presets, "/t/PUSH_CATALOG_PRESETS_DIR");
    }
}
