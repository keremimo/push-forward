//! The window of a Windows plugin, through Wine and yabridge in windows-plugins/. The copy of the plugin
//! that plays in Live must feel nothing of it, so the window has a Wine folder of its own, and with it
//! its own wineserver: we may hold and end that one, never Live's. All in run/, new for each window:
//!
//!     wine/bin/yabridge-host.exe     what yabridge starts. First in PATH, so it takes this one
//!     wine/prefix/dosdevices/c:      a link to Live's drive C: files of licences and presets are the same
//!     wine/prefix/*.reg              copies of Live's registry. What the plugin changes: see registry.rs
//!     wine/yabridge.toml             editor on. In Live it is off
//!     wine/X.vst3                    links to the plugin's two folders, below that file
//!     wine/webview/                  our library, where the plugin looks for WebView2, see web.rs
//!     pages/                         first in PATH: what stands for a browser, see pages.rs

use super::super::bundles::exists;
use super::super::disk::{read, top};
use super::pages;
use super::registry::{self, Both, Keys};
use super::web;
use crate::log;
use crate::run::User;
use crate::winplugins;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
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
const WEB: &str = "webview";
/// What makes a Wine folder. Without the last one Wine would set it up again, for a minute.
const REGISTRY: [&str; 4] = ["system.reg", "user.reg", "userdef.reg", ".update-timestamp"];
/// yabridge takes the size of the screen at its start as the largest window.
pub const SCREEN: (u16, u16) = (3200, 2000);
/// Wine's points for each inch, without scale. And the largest scale: more only costs the processor.
const POINTS: f64 = 96.0;
const SCALE: f64 = 2.0;
/// For the server to write the registry. It takes 50 ms when the processor is free.
const SAVE: Duration = Duration::from_secs(5);

/// The folder with Wine and Live's Wine folder, `runtime` and `prefix`.
pub struct Wine {
    pub dir: PathBuf,
}

/// For the plugin's program.
pub struct Ready {
    pub bundle: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
    pub crowd: Crowd,
    /// The registry at the start.
    pub before: Both,
    /// Where the plugin's web page is, see web.rs. Not there yet.
    pub web: PathBuf,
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
        let before = self
            .make(&own, bundle, scale, user)
            .map_err(|e| format!("The window's Wine folder: {e}"))?;
        let prefix = own.join("prefix");
        let file = place.join(format!("view-{}", super::secret()));
        let mut path = own.join("bin").into_os_string();
        path.push(":/usr/local/bin:/usr/bin:/bin");
        let environment = vec![
            ("PATH".into(), path),
            ("WINEPREFIX".into(), prefix.clone().into()),
            ("YABRIDGE_TEMP_DIR".into(), place.into()),
            (web::FOLDER.into(), windows(&own.join(WEB)).into()),
            (web::FILE.into(), file.clone().into()),
        ];
        Ok(Ready {
            bundle: own.join(bundle.file_name().unwrap_or_default()),
            environment,
            crowd: Crowd::of(place),
            before,
            web: file,
        })
    }

    /// "WINEPREFIX=...", of Live's Wine folder: its Wine server has it, and that server has the sockets of
    /// each Windows plugin that plays in Live (ports.rs).
    pub fn live_mark(&self) -> Vec<u8> {
        let mut mark = b"WINEPREFIX=".to_vec();
        mark.extend(self.dir.join("prefix").as_os_str().as_bytes());
        mark
    }

    fn make(&self, own: &Path, bundle: &Path, scale: f64, user: &User) -> Result<Both, String> {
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
        let wine = winplugins::Wine {
            runtime: runtime.clone(),
            prefix: prefix.clone(),
        };
        // DISPLAY and XAUTHORITY come from the plugin's program
        let pages = pages::folder(own.parent().unwrap_or(own));
        let script = wine.script(None, Some(&pages));
        write(bin.join(HOST), script.as_bytes(), 0o755)?;
        link(&runtime.join("yabridge").join(BRIDGE), bin.join(BRIDGE))?; // yabridge looks beside it

        write(
            own.join("yabridge.toml"),
            b"[\"*\"]\neditor_enabled = true\n",
            0o644,
        )?;
        let program = own.join(WEB).join(web::PROGRAM_AT);
        folder(program.parent().unwrap_or(own))?;
        write(program, web::PROGRAM, 0o644)?;

        folder(&copy.join("Contents"))?;
        link(&bundle.join(WIN), copy.join(WIN))?;
        let linux = "Contents/x86_64-linux";
        link(&bundle.join(linux), copy.join(linux))?;

        let drives = prefix.join("dosdevices");
        folder(&drives)?;
        link(&live.join("drive_c"), drives.join("c:"))?;
        link(Path::new("/"), drives.join("z:"))?;
        let live = top(&live)?;
        let (waiting, mut before) = (registry::waiting(&self.dir), Both::default());
        for name in REGISTRY {
            let mut data = read(&live, name.as_ref())?;
            if name == "user.reg" {
                data.extend(values(scale).as_bytes());
            }
            // of windows since the last restart
            if let Some(i) = registry::FILES.iter().position(|(file, _)| *file == name) {
                data.extend(waiting[i].text().as_bytes());
                before[i] = Keys::read(&data);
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
        Ok(before)
    }
}

/// A path of the Push as a program for Windows wants it. Z: is / there.
fn windows(path: &Path) -> String {
    format!("Z:{}", path.to_string_lossy().replace('/', "\\"))
}

/// At the end of the registry: Wine takes the last ones. Windows programs draw for so many points. Wine
/// does not follow the size of our screen, which we change for menus. And there is no window manager:
/// Wine would wait 2 s for it at each window that closes, and a menu has five.
fn values(scale: f64) -> String {
    let points = (POINTS * scale.clamp(1.0, SCALE)).round() as u32;
    format!(
        "\n[Control Panel\\\\Desktop] 1\n\"LogPixels\"=dword:{points:08x}\n\n\
         [Software\\\\Wine\\\\X11 Driver] 1\n\"UseXRandR\"=\"N\"\n\"UseXVidMode\"=\"N\"\n\"UseEGL\"=\"N\"\n\"Managed\"=\"N\"\n"
    )
}

/// `place` is run/. Not while a window is open.
pub fn forget(place: &Path) -> io::Result<()> {
    Crowd::of(place).end(); // of a cut before
    match fs::remove_dir_all(place.join("wine")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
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

/// Has the process with this number `mark`, a "NAME=value", in its environment?
pub fn is_marked(number: &OsStr, mark: &[u8]) -> bool {
    let environ = fs::read(Path::new("/proc").join(number).join("environ"));
    let environ = environ.unwrap_or_default();
    environ.split(|b| *b == 0).any(|pair| pair == mark)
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
        is_marked(number, &self.mark)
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

    /// The server writes the registry when it is asked to end. true: it has ended.
    pub fn save(&self) -> bool {
        let is_server = |pid: &Pid| {
            let name = fs::read(format!("/proc/{}/comm", pid.as_raw_nonzero()));
            name.is_ok_and(|name| name == b"wineserver\n")
        };
        for (pid, server) in self.look() {
            if !is_server(&pid) {
                continue;
            }
            let _ = pidfd_send_signal(&server, Signal::TERM);
            let mut ends = [PollFd::new(&server, PollFlags::IN)];
            let limit = Timespec::try_from(SAVE).ok();
            if !matches!(poll(&mut ends, limit.as_ref()), Ok(1)) {
                return false;
            }
        }
        true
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

    #[test]
    fn the_mark_of_lives_wine_is_in_its_start_script() {
        let ours = Wine::beside(Path::new("/x/push-hack/plugin-window"));
        let live = winplugins::Wine {
            runtime: ours.dir.join("runtime"),
            prefix: ours.dir.join("prefix"),
        };
        assert_eq!(
            ours.live_mark(),
            b"WINEPREFIX=/x/push-hack/windows-plugins/prefix"
        );
        // what each plugin of Live, and so Live's Wine server, has in its environment
        let line = "export WINEPREFIX='/x/push-hack/windows-plugins/prefix'\n";
        assert!(live.host_script().contains(line));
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
        let waits = "[Software\\\\Maker] 1\n\"s\"=\"new\"\n";
        let waits = serde_json::json!({ "user.reg": waits }).to_string();
        put(dir.join("settings.json"), &waits);
        let bundle = top.join("it's.vst3");
        put(bundle.join(WIN).join("it's.vst3"), "windows");
        put(bundle.join("Contents/x86_64-linux/it's.so"), "loader");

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
        // it has what waits, and that is not new at its end
        assert!(read(prefix.join("user.reg")).contains("[Software\\\\Maker] 1\n\"s\"=\"new\"\n"));
        let now = Keys::read(read(prefix.join("user.reg")).as_bytes());
        assert_eq!(now, ready.before[0]);
        assert_ne!(now, Keys::default());
        let host = place.join("wine/bin").join(HOST);
        assert!(read(host.clone()).contains("/plugin-window/run/wine/prefix'"));
        let script = read(host);
        assert!(!script.contains("DISPLAY"));
        // Wine's winebrowser finds our script before all others
        let pages = format!(
            "export PATH='{}':\"$PATH\"\n",
            place.join("pages").display()
        );
        assert!(script.contains(&pages), "{script}");
        forget(&place).unwrap();
        forget(&place).unwrap();
        assert!(!place.join("wine").exists() && dir.join("prefix/drive_c/licence").exists());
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
