//! The window of a Windows plugin, through Wine and yabridge in windows-plugins/. The copy of the plugin
//! that plays in Live must feel nothing of it, so the window has a Wine folder of its own, and with it
//! its own wineserver: we may hold and end that one, never Live's. All in run/, new for each window:
//!
//!     wine/bin/yabridge-host.exe     what yabridge starts. First in PATH, so it takes this one
//!     wine/prefix/dosdevices/c:      a link to Live's drive C: files of licences and presets are the same
//!     wine/prefix/*.reg              copies of Live's registry. Changes in it end with the window
//!     wine/yabridge.toml             editor on. In Live it is off
//!     wine/X.vst3                    links to the plugin's two folders, below that file

use super::super::bundles::exists;
use super::super::disk::{read, top};
use crate::log;
use crate::run::User;
use rustix::process::{Pid, PidfdFlags, Signal, geteuid, getpgid, pidfd_open, pidfd_send_signal};
use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, lchown, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

const WIN: &str = "Contents/x86_64-win";
const HOST: &str = "yabridge-host.exe";
const BRIDGE: &str = "libyabridge-vst3.so";
/// What makes a Wine folder. Without the last one Wine would set it up again, for a minute.
const REGISTRY: [&str; 4] = ["system.reg", "user.reg", "userdef.reg", ".update-timestamp"];
/// yabridge takes the size of the screen at its start as the largest window.
pub const SCREEN: (u16, u16) = (3200, 2000);
/// Wine's points for each inch, without scale. And the largest scale: more only costs the processor.
const POINTS: f64 = 96.0;
const SCALE: f64 = 2.0;

pub fn is_windows(bundle: &Path) -> bool {
    exists(bundle.join(WIN))
}

/// The folder with Wine and Live's Wine folder, `runtime` and `prefix`.
pub struct Wine {
    dir: PathBuf,
}

/// For the plugin's program.
pub struct Ready {
    pub bundle: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
    pub crowd: Crowd,
}

impl Wine {
    /// `home`: our folder plugin-window.
    pub fn beside(home: &Path) -> Wine {
        let parent = home.parent().unwrap_or(home);
        Wine {
            dir: parent.join("windows-plugins"),
        }
    }

    pub fn is_there(&self) -> bool {
        let needs = ["runtime/bin/wine", "runtime/yabridge", "prefix/drive_c"];
        needs.iter().all(|path| exists(self.dir.join(path)))
    }

    /// `place` is still root's alone: nobody can put a link in our way.
    pub fn ready(
        &self,
        place: &Path,
        bundle: &Path,
        scale: f64,
        user: &User,
    ) -> Result<Ready, String> {
        if !self.is_there() {
            return Err("Windows plugins are not set up on this Push.".into());
        }
        let own = place.join("wine");
        self.make(&own, bundle, scale, user)
            .map_err(|e| format!("The window's Wine folder: {e}"))?;
        let prefix = own.join("prefix");
        let mut path = own.join("bin").into_os_string();
        path.push(":/usr/local/bin:/usr/bin:/bin");
        let environment = vec![
            ("PATH".into(), path),
            ("WINEPREFIX".into(), prefix.clone().into()),
            ("YABRIDGE_TEMP_DIR".into(), place.into()),
        ];
        Ok(Ready {
            bundle: own.join(bundle.file_name().unwrap_or_default()),
            environment,
            crowd: Crowd::of(place),
        })
    }

    fn make(&self, own: &Path, bundle: &Path, scale: f64, user: &User) -> Result<(), String> {
        let (runtime, live) = (self.dir.join("runtime"), self.dir.join("prefix"));
        let (bin, prefix) = (own.join("bin"), own.join("prefix"));
        let copy = own.join(bundle.file_name().unwrap_or_default());
        let folder = |path: &Path| -> Result<(), String> {
            let made = DirBuilder::new().recursive(true).mode(0o755).create(path);
            made.map_err(|e| e.to_string())
        };
        let link = |to: &Path, path: PathBuf| symlink(to, path).map_err(|e| e.to_string());
        let write = |path: PathBuf, data: &[u8], mode| {
            let written = fs::write(&path, data)
                .and_then(|()| fs::set_permissions(&path, Permissions::from_mode(mode)));
            written.map_err(|e| e.to_string())
        };
        folder(&bin)?;
        write(bin.join(HOST), script(&runtime, &prefix).as_bytes(), 0o755)?;
        link(&runtime.join("yabridge").join(BRIDGE), bin.join(BRIDGE))?; // yabridge looks beside it

        write(
            own.join("yabridge.toml"),
            b"[\"*\"]\neditor_enabled = true\n",
            0o644,
        )?;
        folder(&copy.join("Contents"))?;
        link(&bundle.join(WIN), copy.join(WIN))?;
        let linux = "Contents/x86_64-linux";
        link(&bundle.join(linux), copy.join(linux))?;

        let drives = prefix.join("dosdevices");
        folder(&drives)?;
        link(&live.join("drive_c"), drives.join("c:"))?;
        link(Path::new("/"), drives.join("z:"))?;
        let live = top(&live)?;
        for name in REGISTRY {
            let mut data = read(&live, name.as_ref())?;
            if name == "user.reg" {
                data.extend(values(scale).as_bytes());
            }
            write(prefix.join(name), &data, 0o600)?;
        }
        // Wine refuses the folder of another user
        if user.uid != geteuid().as_raw() {
            let mut all = vec![prefix.clone(), drives.clone()];
            all.extend(["c:", "z:"].map(|name| drives.join(name)));
            all.extend(REGISTRY.map(|name| prefix.join(name)));
            for path in all {
                lchown(path, Some(user.uid), Some(user.gid)).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

/// At the end of the registry: Wine takes the last ones. Windows programs draw for so many points. Wine
/// does not follow the size of our screen, which we change for menus. And there is no window manager:
/// Wine would wait 2 s for it at each window that closes, and a menu has five.
fn values(scale: f64) -> String {
    let points = (POINTS * scale.clamp(1.0, SCALE)).round() as u32;
    format!(
        "\n[Control Panel\\\\Desktop] 1\n\"LogPixels\"=dword:{points:08x}\n\n\
         [Software\\\\Wine\\\\X11 Driver] 1\n\"UseXRandR\"=\"N\"\n\"UseXVidMode\"=\"N\"\n\"Managed\"=\"N\"\n"
    )
}

/// The same as for Live, see winplugins/run.rs, but with another folder. DISPLAY and XAUTHORITY come from
/// the plugin's program.
fn script(runtime: &Path, prefix: &Path) -> String {
    let quoted = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', r"'\''"));
    let at = |path: &str| quoted(&runtime.join(path));
    let values = [
        ("HOME", "/data".into()),
        (
            "PATH",
            format!("{}:/usr/local/bin:/usr/bin:/bin", at("bin")),
        ),
        ("WINEPREFIX", quoted(prefix)),
        ("WINELOADER", at("bin/wine")),
        ("WINESERVER", at("bin/wineserver")),
        ("WINEDLLPATH", at("yabridge")),
        ("LD_LIBRARY_PATH", at("lib64")),
        ("WINEARCH", "win64".into()),
        ("WINEDEBUG", "-all".into()),
        (
            "WINEDLLOVERRIDES",
            "'mscoree,mshtml=;winemenubuilder.exe=d'".into(),
        ),
    ];
    let mut text = String::from("#!/bin/sh\n# Made by Push Manager\nunset LD_PRELOAD\n");
    for (name, value) in values {
        text.push_str(&format!("export {name}={value}\n"));
    }
    let host = at("yabridge/yabridge-host.exe.so");
    text.push_str(&format!("exec {} {host} \"$@\"\n", at("bin/wine")));
    text
}

/// All processes of a window's Wine folder: yabridge's, the server, and Wine's own. They leave the
/// group of the program that started them, but not its environment.
#[derive(Clone)]
pub struct Crowd {
    place: PathBuf,
    /// "WINEPREFIX=...", ours alone.
    mark: Vec<u8>,
    /// yabridge's folders in `place` until now. It can remove one and leave its shared memory.
    folders: Arc<Mutex<BTreeSet<String>>>,
}

/// Of yabridge, in this folder.
fn names(path: &Path) -> io::Result<Vec<String>> {
    let all = match fs::read_dir(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        all => all?,
    };
    let all = all
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok());
    Ok(all.filter(|name| name.starts_with("yabridge-")).collect())
}

impl Crowd {
    pub fn of(place: &Path) -> Crowd {
        let mut mark = b"WINEPREFIX=".to_vec();
        mark.extend(place.join("wine/prefix").as_os_str().as_bytes());
        Crowd {
            place: place.into(),
            mark,
            folders: Arc::default(),
        }
    }

    fn has(&self, number: &OsStr) -> bool {
        let environ = fs::read(Path::new("/proc").join(number).join("environ"));
        let environ = environ.unwrap_or_default();
        environ.split(|b| *b == 0).any(|pair| pair == self.mark)
    }

    /// With a handle on each: a number can be another process a moment later.
    pub fn look(&self) -> HashMap<Pid, OwnedFd> {
        let mut all = HashMap::new();
        for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
            let name = entry.file_name();
            let number = name.to_str().and_then(|n| n.parse().ok());
            let Some(pid) = number.and_then(Pid::from_raw) else {
                continue;
            };
            if !self.has(&name) {
                continue;
            }
            if let Ok(handle) = pidfd_open(pid, PidfdFlags::empty())
                && self.has(&name)
            {
                all.insert(pid, handle);
            }
        }
        all
    }

    /// Bytes that only they have. Libraries are shared by all of them. None: the plugin's own process has
    /// ended. It is the one that stays in the group of `program`, which does not end with it.
    pub fn memory(&self, program: Pid) -> Option<u64> {
        let own = |pid: &Pid| {
            let path = format!("/proc/{}/statm", pid.as_raw_nonzero());
            let text = fs::read_to_string(path).unwrap_or_default();
            let mut pages = text
                .split(' ')
                .skip(1)
                .map(|n| n.parse::<u64>().unwrap_or(0));
            let (all, shared) = (pages.next().unwrap_or(0), pages.next().unwrap_or(0));
            all.saturating_sub(shared) * rustix::param::page_size() as u64
        };
        let _ = self.folders(); // for the end
        let mut all = self.look();
        all.remove(&program);
        let lives = all.keys().any(|pid| getpgid(Some(*pid)) == Ok(program));
        lives.then(|| all.keys().map(own).sum())
    }

    /// Ends them, also what a cut left behind. Live's have another folder.
    pub fn end(&self) {
        for _ in 0..40 {
            let all = self.look();
            if all.is_empty() {
                break;
            }
            for handle in all.values() {
                let _ = pidfd_send_signal(handle, Signal::KILL);
            }
            thread::sleep(Duration::from_millis(50));
        }
        if let Err(e) = self.sweep() {
            log::line(&format!("window: {e}"));
        }
    }

    fn folders(&self) -> io::Result<BTreeSet<String>> {
        let mut all = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
        all.extend(names(&self.place)?);
        Ok(all.clone())
    }

    /// yabridge's shared memory has the name of its folder and a number. Killed, it leaves it.
    fn sweep(&self) -> io::Result<()> {
        let shared = Path::new("/dev/shm");
        let folders = self.folders()?;
        for name in names(shared)? {
            let is_ours = |folder: &String| {
                let rest = name.strip_prefix(&**folder);
                rest.is_some_and(|rest| rest.starts_with('-'))
            };
            if folders.iter().any(is_ours) {
                fs::remove_file(shared.join(&name))?;
            }
        }
        Ok(())
    }
}

/// Ends them all when dropped.
pub struct Held(pub Crowd);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        path
    }

    fn me() -> User {
        User {
            uid: geteuid().as_raw(),
            ..User::find("root").unwrap()
        }
    }

    #[test]
    fn a_window_has_a_wine_folder_of_its_own() {
        let top = folder("window-wine");
        let dir = top.join("windows-plugins");
        let put = |path: PathBuf, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        put(dir.join("runtime/bin/wine"), "");
        put(dir.join("runtime/yabridge").join(BRIDGE), "");
        put(dir.join("prefix/drive_c/licence"), "mine");
        for name in REGISTRY {
            put(dir.join("prefix").join(name), "live\n");
        }
        let bundle = top.join("it's.vst3");
        put(bundle.join(WIN).join("it's.vst3"), "windows");
        put(bundle.join("Contents/x86_64-linux/it's.so"), "loader");
        assert!(is_windows(&bundle));

        let place = top.join("plugin-window/run");
        fs::create_dir_all(&place).unwrap();
        let wine = Wine::beside(&top.join("plugin-window"));
        let ready = wine.ready(&place, &bundle, 3.0, &me()).unwrap();
        let read = |path: PathBuf| fs::read_to_string(path).unwrap();
        assert_eq!(
            read(ready.bundle.join("Contents/x86_64-linux/it's.so")),
            "loader"
        );
        assert!(
            read(ready.bundle.with_file_name("yabridge.toml")).contains("editor_enabled = true")
        );
        let prefix = place.join("wine/prefix");
        assert_eq!(read(prefix.join("dosdevices/c:/licence")), "mine");
        assert_eq!(read(prefix.join("system.reg")), "live\n");
        assert!(read(prefix.join("user.reg")).contains("\"LogPixels\"=dword:000000c0\n"));
        assert_eq!(read(dir.join("prefix/user.reg")), "live\n");
        let host = place.join("wine/bin").join(HOST);
        assert!(read(host.clone()).contains("/plugin-window/run/wine/prefix'"));
        assert!(!read(host).contains("DISPLAY"));
        fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn only_those_of_the_window_end() {
        let top = folder("window-crowd");
        let start = |prefix: PathBuf| {
            let mut command = Command::new("sleep");
            command.arg("60").env("WINEPREFIX", prefix).spawn().unwrap()
        };
        let mut ours = start(top.join("wine/prefix"));
        let mut live = start(top.join("wine/prefix2"));
        fs::create_dir(top.join("yabridge-A-test1")).unwrap();
        let shared = ["yabridge-A-test1-0", "yabridge-A-test12-0"];
        let shared = shared.map(|name| Path::new("/dev/shm").join(name));
        shared.iter().for_each(|path| fs::write(path, "").unwrap());
        let crowd = Crowd::of(&top);
        thread::sleep(Duration::from_millis(200));
        assert_eq!(crowd.look().len(), 1);
        let group = getpgid(None).unwrap();
        assert!(crowd.memory(group).is_some());
        assert!(crowd.memory(Pid::from_child(&live)).is_none());
        fs::remove_dir(top.join("yabridge-A-test1")).unwrap(); // seen by `memory`
        crowd.end();
        assert!(!ours.wait().unwrap().success());
        assert!(live.try_wait().unwrap().is_none());
        live.kill().unwrap();
        live.wait().unwrap();
        assert_eq!([shared[0].exists(), shared[1].exists()], [false, true]);
        fs::remove_file(&shared[1]).unwrap();
        fs::remove_dir_all(top).unwrap();
    }
}
