//! Wine and yabridge in windows-plugins/: runtime/ can be replaced, prefix/ is the Windows drive with
//! the user's settings and licenses. New ones are made beside them and change places at the end.

use super::Moment;
use super::deb::{Kind, Take, Unpack};
use super::installer::{FULL, Install, is_full, windows_path};
use super::run::{BROWSER, HOME, Programs, Runner, Screen, Wine};
use super::vulkan;
use super::{Brought, Own, Trouble, Windows, Wish};
use crate::files::place::{self, Folder, Owner, rename_new};
use crate::files::steps::{Batch, Made, New, Steps};
use crate::https::advice;
use crate::log;
use crate::plugins::disk::{Clock, enter, fault, hash_file, plain, there, top};
use crate::plugins::fetch::{Wanted, fetch};
use crate::plugins::helper::Source;
use crate::run::{RunError, Stop, User};
use crate::web::App;
use rustix::fs::{RenameFlags, fstatvfs, readlinkat, renameat, renameat_with, symlinkat};
use rustix::io::Errno;
use rustix::process::{getegid, geteuid};
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, fchown};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::Duration;

/// In runtime/version. Other parts or another way to prepare them: another text.
const VERSION: &str = "wine-11.0 yabridge-5.1.1-9 4";
/// All parts together.
pub const DOWNLOAD: u64 = 268_574_032;
/// Must be free before the start.
const FREE: u64 = 3 << 30;

const LINK: &str = "/data/.local/share/yabridge";
const LOADER: &str = "libyabridge-chainloader-vst3.so";
const NO_BRIDGE: &str = "This build has no address for its Wine bridge yet.";
const STOPPED: &str = "stopped";

const RUNTIME: &str = "runtime";
pub(super) const PREFIX: &str = "prefix";
const NEW_RUNTIME: &str = "runtime.new";
const NEW_PREFIX: &str = "prefix.new";
/// Of a cut. No program of ours looks for them.
const LEFT: [&str; 3] = [NEW_RUNTIME, "runtime.old", NEW_PREFIX];
/// Packages that somebody put there, to save the download.
const PARTS: &str = "parts";
/// In the runtime: DXVK's libraries for 64 bits. And those of them that go into the Windows drive.
const DXVK: &str = "dxvk";
const DIRECT3D: [&str; 4] = ["d3d9.dll", "d3d10core.dll", "d3d11.dll", "dxgi.dll"];
/// In the runtime, for Vulkan's loader: the driver in lib/. A path from this file's folder.
const DRIVER_LIST: &str = "intel_icd.json";
const DRIVER: &str = "libvulkan_intel.so";
/// See `Wine::vulkan_mark`.
const VULKAN: &str = "vulkan-works";
/// An empty file for each bundle that must not sleep. yabridge looks here, see
/// bridge/patches/0025: beside runtime/.
const AWAKE: &str = "awake";
/// While `import` runs.
const IMPORT: &str = "settings.reg";

/// For the Windows drive, for one change of its registry, and until Wine has ended by itself.
const PREPARE: Duration = Duration::from_secs(120);
const SHORT: Duration = Duration::from_secs(20);
const REST: Duration = Duration::from_secs(30);
/// Between two looks at the caller's `stop`.
const LOOK: Duration = Duration::from_millis(100);
/// After each 32 files or MB that go.
const PAUSE: Duration = Duration::from_millis(20);

/// One download.
#[derive(Clone)]
pub struct Part {
    pub name: String,
    /// Empty: this build has none.
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub kind: Kind,
    pub takes: &'static [Take],
}

fn parts(bridge_url: &str) -> Vec<Part> {
    const POOL: &str = "https://dl.winehq.org/wine-builds/ubuntu/pool/main/w/wine-staging/";
    const UBUNTU: &str = "https://launchpad.net/ubuntu/+archive/primary/+files/";
    let deb = |folder: &str, name: &str, size, sha256: &str, takes| Part {
        name: name.into(),
        url: format!("{folder}{name}"),
        sha256: sha256.into(),
        size,
        kind: Kind::Deb,
        takes,
    };
    vec![
        deb(
            POOL,
            "wine-staging-amd64_11.0.0~jammy-1_amd64.deb",
            124_508_908,
            "af94cb2ff2db6e353f079655cb0a49447ee4efccd6ee335235557c37f8caa35a",
            // Wine's own programs look for it there, from bin
            &[("opt/wine-staging/lib", "lib")],
        ),
        deb(
            POOL,
            "wine-staging_11.0.0~jammy-1_amd64.deb",
            4_792_490,
            "ca0c87cf2346e7828dd4c83bfb21b7d831dc5a887379360dad270bbc1683bf20",
            &[
                ("opt/wine-staging/bin", "bin"),
                ("opt/wine-staging/share", "share"),
            ],
        ),
        // for 32-bit installers. Without its programs for Linux: Push has no libraries for them
        deb(
            POOL,
            "wine-staging-i386_11.0.0~jammy-1_i386.deb",
            117_250_872,
            "1094be840ba7995d7e3f632df2d5616e8429c76d7ed9ba8e9c197ac99663ecf7",
            &[(
                "opt/wine-staging/lib/wine/i386-windows",
                "lib/wine/i386-windows",
            )],
        ),
        deb(
            UBUNTU,
            "libunwind8_1.3.2-2build2_amd64.deb",
            54_502,
            "475ae509da614dd5d7210f605fd5894a3c98b6fb8c18738b16d8d4b700553c30",
            &[
                (
                    "usr/lib/x86_64-linux-gnu/libunwind.so.8",
                    "lib/libunwind.so.8",
                ),
                (
                    "usr/lib/x86_64-linux-gnu/libunwind.so.8.0.1",
                    "lib/libunwind.so.8.0.1",
                ),
            ],
        ),
        // Vulkan: the loader, the driver for Intel's chips (Mesa) and the makers' test program. As
        // Ubuntu 22.04 has them, like Wine above. What the driver needs itself (libdrm, libxcb) is the
        // Push's own: its OpenGL driver uses the same, and ours in lib/ would stand in front.
        // Seen on a Push 3 with AbletonOS 3.23: Vulkan 1.3.255, Intel UHD Graphics (TGL GT2)
        deb(
            UBUNTU,
            "libvulkan1_1.3.204.1-2_amd64.deb",
            128_014,
            "192adcff489996b3398e7e7c0012b98e9586b46fe9a9eb13fb02c0feba88548b",
            &[
                (
                    "usr/lib/x86_64-linux-gnu/libvulkan.so.1",
                    "lib/libvulkan.so.1",
                ),
                (
                    "usr/lib/x86_64-linux-gnu/libvulkan.so.1.3.204",
                    "lib/libvulkan.so.1.3.204",
                ),
            ],
        ),
        deb(
            UBUNTU,
            "mesa-vulkan-drivers_23.2.1-1ubuntu3.1~22.04.4_amd64.deb",
            10_744_642,
            "f863c419ffafef9a83bfb8c67363f0798ea39e11da7c12766613e493dd643ca8",
            &[(
                "usr/lib/x86_64-linux-gnu/libvulkan_intel.so",
                "lib/libvulkan_intel.so",
            )],
        ),
        // the one library of the driver's own needs that AbletonOS 3.23 does not have
        deb(
            UBUNTU,
            "libwayland-client0_1.20.0-1ubuntu0.1_amd64.deb",
            25_950,
            "2c06ef99bc387136e6357014fcb9fa6f47e0cb4e54d9b5ee10c750743a216e5a",
            &[
                (
                    "usr/lib/x86_64-linux-gnu/libwayland-client.so.0",
                    "lib/libwayland-client.so.0",
                ),
                (
                    "usr/lib/x86_64-linux-gnu/libwayland-client.so.0.20.0",
                    "lib/libwayland-client.so.0.20.0",
                ),
            ],
        ),
        deb(
            UBUNTU,
            "vulkan-tools_1.3.204.0+dfsg1-1_amd64.deb",
            241_064,
            "0c83c0dc652efd7f503762a79deba3e67efc8d3ec8d8a8d5f0c5acef27136bcb",
            &[("usr/bin/vulkaninfo", "vulkan/vulkaninfo")],
        ),
        // ours, made by bridge/build.sh and bridge/pack.sh
        Part {
            name: bridge_name(bridge_url),
            url: bridge_url.into(),
            sha256: "5cfa05f622568a3882348bab8918d1577bf2063aef58c4baab4e247b2f915bb2".into(),
            size: 1_550_722,
            kind: Kind::TarGz,
            takes: &[("yabridge", "yabridge")],
        },
        // Direct3D 9 to 11 on Vulkan, by Philip Rebohle and others (zlib licence). 2.4.1: from 2.5 on
        // it counts on a part of Vulkan that Mesa 23.2 does not have, and 2.7 does not start without
        Part {
            name: "dxvk-2.4.1.tar.gz".into(),
            url: "https://github.com/doitsujin/dxvk/releases/download/v2.4.1/dxvk-2.4.1.tar.gz"
                .into(),
            sha256: "7b23db4e1386b5d9a3ec0d83daa8b06096b758639185c11a673373a5ae478d54".into(),
            size: 9_276_868,
            kind: Kind::TarGz,
            takes: &[("dxvk-2.4.1/x64", DXVK)],
        },
    ]
}

/// The file's name at the address, so brand.env has it. No address or a strange one: a plain name.
pub(super) fn bridge_name(url: &str) -> String {
    let name = url.rsplit('/').next().unwrap_or_default();
    let plain = |c: char| c.is_ascii_alphanumeric() || "._~+-".contains(c);
    match name.chars().all(plain) && !name.is_empty() && !name.starts_with('.') {
        true => name.into(),
        false => "yabridge.tar.gz".into(),
    }
}

type Report<'a> = dyn Fn(&str, u64, u64) + 'a;

pub struct Host {
    /// windows-plugins/, its parent is there
    pub(super) dir: PathBuf,
    /// Where yabridge looks for itself.
    pub(super) link: PathBuf,
    pub(super) parts: Vec<Part>,
    pub(super) source: Box<dyn Source + Send + Sync>,
    pub(super) steps: Arc<Steps>,
    pub(super) runner: Box<dyn Runner>,
    /// None: ableton
    pub(super) user: Option<User>,
    /// Free bytes that `turn_on` wants.
    pub(super) free: u64,
    /// One change at a time.
    pub(super) work: Mutex<()>,
    pub(super) counted: Mutex<Option<u64>>,
}

impl Host {
    /// `home`: /data/push-hack.
    pub fn new(app: &App, home: &Path) -> Host {
        Host {
            dir: home.join("windows-plugins"),
            link: LINK.into(),
            parts: parts(&app.hello.bridge_url),
            source: Box::new(app.link.clone()),
            steps: app.steps(),
            runner: Box::new(Programs {
                user: None,
                slow: 1,
            }),
            user: None,
            free: FREE,
            work: Mutex::default(),
            counted: Mutex::default(),
        }
    }

    fn yabridge(&self) -> PathBuf {
        self.dir.join(RUNTIME).join("yabridge")
    }

    /// The folder that holds the link. None: not there. With `make` it is made. User ableton can put
    /// links there and we are root: so through none.
    fn link_home(&self, make: Option<Owner>) -> Result<Option<Folder>, String> {
        let home = self.link.ancestors().nth(3).unwrap_or(Path::new("/"));
        let between = self.link.parent().and_then(|p| p.strip_prefix(home).ok());
        let mut at = top(home)?;
        for name in between.into_iter().flatten() {
            at = match (at.open(name), make) {
                (Ok(next), _) => next,
                (Err(Errno::NOENT), Some(owner)) => at
                    .make_hidden(name, 0o755, owner)
                    .map_err(|e| String::from(fault(name, e)))?,
                (Err(Errno::NOENT), None) => return Ok(None),
                (Err(Errno::LOOP), _) => {
                    let link = self.link.display();
                    let name = name.display();
                    return Err(format!("{link} cannot be made: {name} is a link"));
                }
                (Err(e), _) => return Err(fault(name, e).into()),
            };
        }
        Ok(Some(at))
    }

    fn link_name(&self) -> &OsStr {
        self.link.file_name().unwrap_or_default()
    }

    /// Ok(true): ours is there. Ok(false): nothing is.
    fn our_link(&self) -> Result<bool, String> {
        let Some(home) = self.link_home(None)? else {
            return Ok(false);
        };
        match readlinkat(&home, self.link_name(), Vec::new()) {
            Ok(target) if target.as_bytes() == self.yabridge().as_os_str().as_bytes() => Ok(true),
            Err(Errno::NOENT) => Ok(false),
            _ => {
                let link = self.link.display();
                Err(format!(
                    "Another yabridge is installed at {link}. Remove it first."
                ))
            }
        }
    }

    /// `stop` is asked in this thread, all the time.
    fn with_install<T: Send, E: From<String> + Send>(
        &self,
        stop: &dyn Fn() -> bool,
        run: impl FnOnce(&Install) -> Result<T, E> + Send,
    ) -> Result<T, E> {
        beside(stop, &|_, _, _| {}, |stop, _| {
            let _one = lock(&self.work);
            run(&Install {
                runner: &*self.runner,
                wine: Wine {
                    runtime: self.dir.join(RUNTIME),
                    prefix: self.dir.join(PREFIX),
                },
                dir: &top(&self.dir).map_err(String::from)?,
                steps: &self.steps,
                owner: root(),
                stop,
            })
        })
    }

    fn user(&self) -> Result<User, String> {
        let user = self.user.clone();
        user.map_or_else(|| User::find("ableton").map_err(|e| e.to_string()), Ok)
    }

    fn make(&self, stop: &Stop, tell: &Report) -> Result<(), String> {
        let _one = lock(&self.work);
        self.our_link()?;
        let user = self.user()?;
        self.open_dir()?;
        let dir = top(&self.dir)?;
        self.runner.end(&self.new_drive());
        for left in [NEW_RUNTIME, NEW_PREFIX] {
            remove(&dir, left)?; // of a cut before
        }
        self.room(&dir)?;
        let made = Make {
            host: self,
            dir: &dir,
            batch: self.steps.batch(),
            user: Owner {
                uid: user.uid,
                gid: user.gid,
                setgid: false,
            },
            stop,
            tell,
        };
        let done = made.all();
        if done.is_err() {
            self.runner.end(&self.new_drive()); // else it goes on writing there
            for left in [NEW_RUNTIME, NEW_PREFIX] {
                if let Err(e) = remove(&dir, left) {
                    log::line(&format!("wine: {e}"));
                }
            }
            made.batch.forget();
        }
        *lock(&self.counted) = None;
        match stop.stopped() {
            true => done.map_err(|_| STOPPED.into()),
            false => done,
        }
    }

    /// A plugin that Live still has would lose its files. Its server ends soon after the last one.
    fn unused(&self) -> Result<(), String> {
        let wine = Wine {
            runtime: self.dir.join(RUNTIME),
            prefix: self.dir.join(PREFIX),
        };
        if !wine.runtime.exists() || !wine.prefix.exists() {
            return Ok(());
        }
        match self.runner.rest(&wine, REST, &Stop::default()) {
            Err(RunError::Late(_)) => Err("a Windows plugin still runs".into()),
            _ => Ok(()), // also a Wine that is damaged: it can go
        }
    }

    fn open_dir(&self) -> Result<(), String> {
        let made = DirBuilder::new().mode(0o755).create(&self.dir);
        match made {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => {
                Err(format!("{}: {e}", self.dir.display()))
            }
            _ => Ok(()),
        }
    }

    fn room(&self, dir: &Folder) -> Result<(), String> {
        let disk = fstatvfs(dir).map_err(|e| format!("the free space cannot be read: {e}"))?;
        let free = disk.f_bavail.saturating_mul(disk.f_frsize);
        if free >= self.free {
            return Ok(());
        }
        let gb = |n: u64| n as f64 / f64::from(1 << 30);
        Err(format!(
            "Push cannot do this now: there is not enough free space, {:.0} GB are needed and {:.1} GB are free",
            gb(self.free),
            gb(free)
        ))
    }

    /// The folders above it belong to the user, as all in there.
    fn make_link(&self) -> Result<(), String> {
        if self.our_link()? {
            return Ok(());
        }
        let user = self.user()?;
        let owner = Owner {
            uid: user.uid,
            gid: user.gid,
            setgid: false,
        };
        let home = self.link_home(Some(owner))?;
        let made = home.map(|home| symlinkat(self.yabridge(), &home, self.link_name()));
        let own = |e| String::from(fault(self.link.as_os_str(), e));
        made.unwrap_or(Err(Errno::NOENT)).map_err(own)
    }

    /// The one that is not finished. No plugin has it.
    fn new_drive(&self) -> Wine {
        Wine {
            runtime: self.dir.join(NEW_RUNTIME),
            prefix: self.dir.join(NEW_PREFIX),
        }
    }
}

impl Host {
    /// Asks the Vulkan driver of this Wine, and makes or removes `vulkan-works` after its answer. No
    /// answer is a no: then plugins get Wine's own Direct3D, as before. The mark changes only when
    /// the answer does.
    pub(super) fn look_at_vulkan(&self, wine: &Wine, stop: &Stop) {
        let works = match wine.vulkan_tool().is_file() {
            true => {
                let said = self.runner.vulkan(wine, SHORT, stop);
                let said = said.map(|out| String::from_utf8_lossy(&out).into_owned());
                let device = said.as_ref().ok().and_then(|said| vulkan::device(said));
                if device.is_none() {
                    // the last line says what is missing
                    let why = match &said {
                        Ok(said) => said.lines().last().unwrap_or("it says nothing").to_owned(),
                        Err(e) => e.to_string(),
                    };
                    log::line(&format!("wine: Vulkan does not work here, no DXVK: {why}"));
                }
                device
            }
            false => None,
        };
        let set = || -> Result<(), String> {
            let dir = top(&self.dir)?;
            match (&works, there(&dir, VULKAN)?) {
                (Some(device), false) => {
                    let own = |e| String::from(fault(VULKAN.as_ref(), e));
                    let mut file = dir.new_file(VULKAN.as_ref()).map_err(own)?;
                    let written = file.write_all(device.as_bytes());
                    written.map_err(|e| e.to_string())?;
                    root().give(&file, 0o644);
                    log::line(&format!("wine: Vulkan works here ({device}): DXVK is used"));
                    Ok(())
                }
                (None, true) => remove(&dir, VULKAN),
                _ => Ok(()),
            }
        };
        if let Err(e) = set() {
            log::line(&format!("wine: {VULKAN}: {e}"));
        }
    }

    /// What runtime/version says. None: no file, or it cannot be read.
    fn version(&self) -> Option<String> {
        fs::read_to_string(self.dir.join(RUNTIME).join("version")).ok()
    }

    /// Link is ours, loader and Windows drive are there.
    fn whole(&self) -> bool {
        self.our_link() == Ok(true) && self.loader().is_file() && self.dir.join(PREFIX).is_dir()
    }
}

impl Windows for Host {
    fn ready(&self) -> bool {
        self.version().is_some_and(|v| v == VERSION) && self.whole()
    }

    fn old(&self) -> bool {
        // each VERSION of ours began so. Another text: the file is damaged
        let ours = |v: String| v != VERSION && v.starts_with("wine-") && v.contains(" yabridge-");
        self.version().is_some_and(ours) && self.whole()
    }

    fn installed(&self) -> bool {
        [RUNTIME, PREFIX]
            .iter()
            .any(|name| self.dir.join(name).exists())
    }

    fn bytes(&self) -> u64 {
        if !self.installed() {
            return 0;
        }
        *lock(&self.counted).get_or_insert_with(|| {
            let text = fs::read_to_string(self.dir.join(RUNTIME).join("bytes"));
            text.ok().and_then(|n| n.parse().ok()).unwrap_or(0)
        })
    }

    fn turn_on(&self, stop: &dyn Fn() -> bool, report: &Report) -> Result<(), String> {
        beside(stop, report, |stop, tell| self.make(stop, tell))
    }

    fn delete(&self) -> Result<(), String> {
        let _one = lock(&self.work);
        self.unused()?;
        if self.our_link() == Ok(true) {
            // first: from now on nobody finds it
            let gone = self
                .link_home(None)?
                .map(|home| home.unlink(self.link_name()));
            gone.unwrap_or(Ok(()))
                .map_err(|e| String::from(fault(self.link.as_os_str(), e)))?;
        }
        *lock(&self.counted) = None;
        if !self.dir.exists() {
            return Ok(());
        }
        let dir = top(&self.dir)?;
        let all = [
            RUNTIME,
            PREFIX,
            NEW_RUNTIME,
            NEW_PREFIX,
            "left.json",
            VULKAN,
            AWAKE,
        ];
        all.into_iter().try_for_each(|name| remove(&dir, name))
    }

    fn now(&self) -> Option<Moment> {
        self.disk_time()
    }

    fn leaves(&self, since: Moment) -> Result<(), String> {
        self.find_left(since)
    }

    fn left(&self) -> Vec<(String, u64)> {
        self.shown_left()
    }

    fn keep(&self) -> Result<(), String> {
        self.keep_left()
    }

    fn sweep(&self, stop: &dyn Fn() -> bool) -> Result<(), String> {
        self.delete_left(stop)
    }

    fn clean_up(&self) {
        let _one = lock(&self.work);
        let Ok(dir) = top(&self.dir) else { return };
        self.runner.end(&self.new_drive());
        for left in LEFT {
            let done = remove_slowly(&dir, left.as_ref()).and_then(|()| remove(&dir, left));
            if let Err(e) = done {
                log::line(&format!("wine: {left}: {e}"));
            }
        }
        // at each start of ours: an update of AbletonOS can take the driver's libraries away
        if self.ready() {
            let wine = Wine {
                runtime: self.dir.join(RUNTIME),
                prefix: self.dir.join(PREFIX),
            };
            self.look_at_vulkan(&wine, &Stop::default());
        }
    }

    fn install(&self, exe: &Path, out: &Path, stop: &dyn Fn() -> bool) -> Result<Brought, Trouble> {
        let full = Cell::new(false);
        let ends = || {
            full.set(full.get() || is_full(&self.dir));
            full.get() || stop()
        };
        match self.with_install(&ends, |install| install.go(exe, out)) {
            Err(_) if full.get() => Err(Trouble::Failed(FULL.into())),
            done => done,
        }
    }

    fn show(
        &self,
        exe: &Path,
        out: &Path,
        on: &Own,
        wish: &(dyn Fn() -> Wish + Sync),
    ) -> Result<Brought, String> {
        let stop = || wish() != Wish::Go;
        self.with_install(&stop, |install| install.show(exe, out, on, wish))
    }

    fn import(&self, data: &[u8], limit: Duration) -> Result<(), String> {
        // Live is off: wait for nobody
        let _one = match self.work.try_lock() {
            Err(TryLockError::WouldBlock) => return Err("Wine is busy".into()),
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Ok(one) => one,
        };
        let user = self.user()?;
        // the folder is root's: no link can be there
        let path = self.dir.join(IMPORT);
        let _ = fs::remove_file(&path);
        let mut new = OpenOptions::new();
        let file = new.write(true).create_new(true).mode(0o400).open(&path);
        let written = file.and_then(|mut file| {
            file.write_all(data)?;
            match user.uid == geteuid().as_raw() {
                true => Ok(()),
                false => fchown(&file, Some(user.uid), Some(user.gid)),
            }
        });
        let done = written.map_err(|e| e.to_string()).and_then(|()| {
            let wine = Wine {
                runtime: self.dir.join(RUNTIME),
                prefix: self.dir.join(PREFIX),
            };
            let path = windows_path(&path);
            let args = ["reg".as_ref(), "import".as_ref(), path.as_os_str()];
            // with Push's screen: Live's plugins may get this server, and it has the screen of its start
            let runner = &self.runner;
            let done = runner.run(&wine, limit, Screen::Push, &args, &Stop::default());
            done.map(drop).map_err(|e| e.to_string())
        });
        let _ = fs::remove_file(&path);
        done
    }

    fn sleeps(&self, bundle: &str) -> bool {
        fs::symlink_metadata(self.dir.join(AWAKE).join(bundle)).is_err()
    }

    fn set_sleep(&self, bundle: &str, on: bool) -> Result<(), String> {
        if self.sleeps(bundle) == on {
            return Ok(());
        }
        let _one = lock(&self.work);
        let dir = top(&self.dir)?;
        let own = |e| String::from(fault(AWAKE.as_ref(), e));
        if !there(&dir, AWAKE)? {
            dir.make_hidden(AWAKE.as_ref(), 0o755, root())
                .map_err(own)?;
        }
        let awake = enter(&dir, AWAKE)?;
        if on {
            return remove(&awake, bundle);
        }
        let file = awake.new_file(bundle.as_ref());
        let file = file.map_err(|e| String::from(fault(bundle.as_ref(), e)))?;
        root().give(&file, 0o644);
        Ok(())
    }

    fn loader(&self) -> PathBuf {
        self.yabridge().join(LOADER)
    }
}

/// One `turn_on`.
struct Make<'a> {
    host: &'a Host,
    dir: &'a Folder,
    batch: Batch,
    user: Owner,
    stop: &'a Stop,
    tell: &'a Report<'a>,
}

impl Make<'_> {
    fn all(&self) -> Result<(), String> {
        let files = self.here()?;
        let new = self.folder(NEW_RUNTIME, root())?;
        let files = self.download(&new, files)?;
        self.unpack(&new, files)?;
        (self.tell)("Preparing Wine", 0, 0);
        let drive = self.drive()?;
        let bytes = count(&new)? + count(&drive)?;
        self.write(&new, "bytes", bytes.to_string().as_bytes(), false)?;
        self.write(&new, "version", VERSION.as_bytes(), false)?;
        // all of it, before it gets its name: after a cut that name has no half files
        self.settle(&drive)?;
        self.settle(&new)?;
        if self.stop.stopped() {
            return Err(STOPPED.into());
        }
        self.swap()
    }

    /// A folder of its own, that is not there yet.
    fn folder(&self, name: &str, owner: Owner) -> Result<Folder, String> {
        let made = self.dir.make_hidden(name.as_ref(), 0o755, owner);
        made.map_err(|e| fault(name.as_ref(), e).into())
    }

    /// Those that lie in parts/. An address that is missing stops us before the long download.
    fn here(&self) -> Result<Vec<Option<fs::File>>, String> {
        let parts = match there(self.dir, PARTS)? {
            true => Some(enter(self.dir, PARTS)?),
            false => None,
        };
        let mut files = Vec::new();
        for part in &self.host.parts {
            let name = part.name.as_ref();
            let file = parts.as_ref().and_then(|parts| {
                let file = plain(parts, name).ok()?;
                let fits = file.metadata().is_ok_and(|m| m.len() == part.size)
                    && hash_file(parts, name, Clock(None)).is_ok_and(|sum| sum == part.sha256);
                fits.then_some(file)
            });
            if file.is_none() && part.url.is_empty() {
                return Err(NO_BRIDGE.into());
            }
            files.push(file);
        }
        Ok(files)
    }

    fn download(
        &self,
        new: &Folder,
        files: Vec<Option<fs::File>>,
    ) -> Result<Vec<fs::File>, String> {
        let steps = &*self.host.steps;
        let missing = |i: usize| files[i].is_none();
        let parts = || self.host.parts.iter().enumerate();
        let step = |part: &Part| match part.kind {
            Kind::Deb => "Downloading Wine",
            Kind::TarGz => "Downloading yabridge and DXVK",
        };
        let mut fetched = Vec::new();
        for (i, part) in parts().filter(|(i, _)| missing(*i)) {
            let same = parts().filter(|(j, p)| missing(*j) && p.kind == part.kind);
            let total = same.clone().map(|(_, p)| p.size).sum();
            let before: u64 = same.take_while(|(j, _)| *j < i).map(|(_, p)| p.size).sum();
            (self.tell)(step(part), before, total);
            let wanted = Wanted {
                url: &part.url,
                sha256: &part.sha256,
                size: part.size,
            };
            let from = (&*self.host.source as &dyn Source, self.stop);
            let told = |n| (self.tell)(step(part), before + n, total);
            let name = OsStr::new(&part.name);
            fetch(from, steps, wanted, new, name, told).map_err(|e| {
                let name = &part.name;
                format!("{name} could not be downloaded: {e}.{}", advice(&e))
            })?;
            fetched.push(plain(new, name)?);
            // its space is free as soon as it is closed
            new.unlink(name).map_err(|e| String::from(fault(name, e)))?;
        }
        let mut fetched = fetched.into_iter();
        let files = files
            .into_iter()
            .map(|file| file.or_else(|| fetched.next()));
        files
            .collect::<Option<_>>()
            .ok_or("a part is missing".into())
    }

    fn unpack(&self, new: &Folder, files: Vec<fs::File>) -> Result<(), String> {
        let total = self.host.parts.iter().map(|p| p.size).sum();
        let mut done = 0;
        let unpack = Unpack {
            steps: &self.host.steps,
            batch: &self.batch,
            to: new,
            owner: root(),
            stop: self.stop,
        };
        for (part, mut file) in self.host.parts.iter().zip(files) {
            (self.tell)("Unpacking Wine", done, total);
            file.rewind().map_err(|e| e.to_string())?;
            let unpacked = unpack.package(file, part.kind, part.takes);
            unpacked.map_err(|e| format!("{}: {e}", part.name))?;
            done += part.size;
        }
        // Ubuntu's own list names the driver by a path of Ubuntu. A build without the driver: no list
        if there(new, "lib")? && there(&enter(new, "lib")?, DRIVER)? {
            let list = format!(
                "{{\"file_format_version\":\"1.0.0\",\"ICD\":{{\"library_path\":\"../lib/{DRIVER}\",\"api_version\":\"1.3.255\"}}}}\n"
            );
            let name = OsStr::new("vulkan");
            let folder = match new.make_hidden(name, 0o755, root()) {
                Err(Errno::EXIST) => new.open(name),
                made => made,
            };
            let folder = folder.map_err(|e| String::from(fault(name, e)))?;
            self.write(&folder, DRIVER_LIST, list.as_bytes(), false)?;
        }
        // its own start script looks for things that can be missing
        let bridge = enter(new, "yabridge")?;
        let script = "yabridge-host.exe";
        let old = bridge.unlink(script.as_ref());
        old.map_err(|e| String::from(fault(script.as_ref(), e)))?;
        let wine = Wine {
            runtime: self.host.dir.join(RUNTIME),
            prefix: self.host.dir.join(PREFIX),
        };
        self.write(&bridge, script, wine.host_script().as_bytes(), true)?;
        // a plugin in Live that asks for a web page finds this in place of a browser
        if there(new, "bin")? {
            let window = self.host.dir.with_file_name("plugin-window");
            let text = Wine::browser_script(&window);
            self.write(&enter(new, "bin")?, BROWSER, text.as_bytes(), true)?;
        }
        Ok(())
    }

    fn write(&self, to: &Folder, name: &str, mut data: &[u8], runs: bool) -> Result<(), String> {
        let unpack = Unpack {
            steps: &self.host.steps,
            batch: &self.batch,
            to,
            owner: root(),
            stop: &Stop::default(),
        };
        unpack.file(to, name.as_ref(), &mut data, runs)
    }

    /// Makes the Windows drive, or brings the one that is there up to date.
    fn drive(&self) -> Result<Folder, String> {
        let old = there(self.dir, PREFIX)?;
        let name = if old { PREFIX } else { NEW_PREFIX };
        let drive = match old {
            true => enter(self.dir, PREFIX)?,
            false => self.folder(NEW_PREFIX, self.user)?,
        };
        let wine = Wine {
            runtime: self.host.dir.join(NEW_RUNTIME),
            prefix: self.host.dir.join(name),
        };
        let run = |limit, on, args: &[&str]| {
            let args: Vec<_> = args.iter().map(OsStr::new).collect();
            let runner = &self.host.runner;
            let done = runner.run(&wine, limit, on, &args, self.stop);
            done.map_err(|e| format!("Wine does not start: {e}"))
        };
        run(
            PREPARE,
            Screen::None,
            &["wineboot", if old { "-u" } else { "-i" }],
        )?;
        self.own_folders(&drive, !old)?;
        // Push's X server has no monitor: Wine would ask it for ever.
        // EGL (new in Wine 10): a window stays blank until the first click
        for value in ["UseXRandR", "UseXVidMode", "UseEGL"] {
            let key = r"HKCU\Software\Wine\X11 Driver";
            run(
                SHORT,
                Screen::None,
                &["reg", "add", key, "/v", value, "/d", "N", "/f"],
            )?;
        }
        // the server of a start without a screen gives none to the next program
        self.rest(&wine, old)?;
        run(SHORT, Screen::Push, &["cmd", "/c", "ver"])?;
        self.rest(&wine, old)?;
        self.direct3d(&drive)?;
        self.host.look_at_vulkan(&wine, self.stop);
        Ok(drive)
    }

    /// DXVK's libraries into the Windows drive, in place of Wine's copies there. That alone changes
    /// nothing: which of the two a plugin gets is in its start script (`Wine::script`). Each file comes
    /// in one step: a plugin that starts now loads the old or the new one.
    fn direct3d(&self, drive: &Folder) -> Result<(), String> {
        let new = enter(self.dir, NEW_RUNTIME)?;
        if !there(&new, DXVK)? {
            return Ok(()); // a build without it
        }
        let from = enter(&new, DXVK)?;
        // through no link: the drive is the user's
        let mut to = drive.again().map_err(|e| e.to_string())?;
        for name in ["drive_c", "windows", "system32"] {
            to = enter(&to, name)?;
        }
        let unpack = Unpack {
            steps: &self.host.steps,
            batch: &self.batch,
            to: &to,
            owner: self.user,
            stop: self.stop,
        };
        for name in DIRECT3D {
            let fresh = format!("{name}.push-hack");
            let own = |e| String::from(fault(name.as_ref(), e));
            match to.unlink(fresh.as_ref()) {
                Ok(()) | Err(Errno::NOENT) => {} // of a cut before
                Err(e) => return Err(own(e)),
            }
            let mut file = plain(&from, name.as_ref())?;
            unpack.file(&to, fresh.as_ref(), &mut file, false)?;
            renameat(&to, &fresh, &to, name).map_err(own)?;
        }
        Ok(())
    }

    /// Live's plugins can hold an old drive open: then its server had a screen before us.
    fn rest(&self, wine: &Wine, old: bool) -> Result<(), String> {
        match self.host.runner.rest(wine, REST, self.stop) {
            Err(RunError::Late(_)) if old => Ok(()),
            done => done.map_err(|e| format!("Wine does not come to rest: {e}")),
        }
    }

    /// Wine makes links from Documents, Desktop and more to folders of the user. An installer would write
    /// there, outside of the drive, and we would not find it. In a drive that the user has had, a link to
    /// another place is the user's own.
    fn own_folders(&self, drive: &Folder, new: bool) -> Result<(), String> {
        let users = match drive
            .open("drive_c".as_ref())
            .and_then(|c| c.open("users".as_ref()))
        {
            Ok(users) => users,
            Err(Errno::NOENT) => return Ok(()),
            Err(e) => return Err(fault("users".as_ref(), e).into()),
        };
        for (user, kind) in users.names().map_err(|e| e.to_string())? {
            if kind != place::Kind::Folder {
                continue;
            }
            let user = enter(&users, &user)?;
            for (name, kind) in user.names().map_err(|e| e.to_string())? {
                let target = || readlinkat(&user, &name, Vec::new());
                let wines = || target().is_ok_and(|t| t.as_bytes() == HOME.as_bytes());
                if kind == place::Kind::Link && (new || wines()) {
                    let made = user
                        .unlink(&name)
                        .and_then(|()| user.make_hidden(&name, 0o755, self.user));
                    made.map_err(|e| String::from(fault(&name, e)))?;
                }
            }
        }
        Ok(())
    }

    /// All below it is on the disk after this. In groups with one sync each: Live records there.
    fn settle(&self, top: &Folder) -> Result<(), String> {
        let mut made = Made::default();
        self.settle_in(top, top, &mut PathBuf::new(), &mut made)?;
        self.sync(top, New::Each(&made))?;
        let file = top.again().map_err(|e| e.to_string())?;
        self.sync_one(file)
    }

    fn settle_in(
        &self,
        top: &Folder,
        folder: &Folder,
        at: &mut PathBuf,
        made: &mut Made,
    ) -> Result<(), String> {
        for (name, kind) in folder.names().map_err(|e| e.to_string())? {
            let number = |name: &OsStr| folder.look(name).map(|s| s.st_ino);
            let number = match number(&name) {
                Ok(number) => number,
                Err(Errno::NOENT) => continue, // Live's plugins change the drive too
                Err(e) => return Err(fault(&name, e).into()),
            };
            at.push(&name);
            match kind {
                place::Kind::File => made.file(at.clone(), number),
                place::Kind::Folder => {
                    let next = enter(folder, &name)?;
                    self.settle_in(top, &next, at, made)?;
                    made.folder(at.clone(), number);
                }
                _ => {}
            }
            at.pop();
            if made.is_group() {
                if self.stop.stopped() {
                    return Err(STOPPED.into());
                }
                self.sync(top, New::Each(&std::mem::take(made)))?;
            }
        }
        Ok(())
    }

    fn sync(&self, on: &Folder, new: New) -> Result<(), String> {
        let done = self.host.steps.settle(&self.batch, on, new);
        done.map_err(|e| e.text)
    }

    fn sync_one(&self, folder: Folder) -> Result<(), String> {
        use std::os::fd::AsFd;
        let file = folder.as_fd().try_clone_to_owned();
        let file = file.map_err(|e| e.to_string())?.into();
        self.sync(&folder, New::One(&file))
    }

    /// The new ones get their names. After a cut in between: a drive without a runtime, and the next
    /// `turn_on` keeps that drive.
    fn swap(&self) -> Result<(), String> {
        let own = |name: &'static str| move |e| String::from(fault(name.as_ref(), e));
        if there(self.dir, NEW_PREFIX)? {
            let done = rename_new(self.dir, NEW_PREFIX.as_ref(), self.dir, PREFIX.as_ref());
            done.map_err(own(PREFIX))?;
        }
        if there(self.dir, RUNTIME)? {
            // in one step: a plugin that starts now finds the old or the new one
            let flags = RenameFlags::EXCHANGE;
            let done = renameat_with(self.dir, NEW_RUNTIME, self.dir, RUNTIME, flags);
            done.map_err(own(RUNTIME))?;
        } else {
            let done = rename_new(self.dir, NEW_RUNTIME.as_ref(), self.dir, RUNTIME.as_ref());
            done.map_err(own(RUNTIME))?;
        }
        self.sync_one(self.dir.again().map_err(|e| e.to_string())?)?;
        self.host.make_link()?;
        if let Err(e) = remove(self.dir, NEW_RUNTIME) {
            log::line(&format!("wine: the old one stays for now: {e}"));
        }
        Ok(())
    }
}

fn root() -> Owner {
    Owner {
        uid: geteuid().as_raw(),
        gid: getegid().as_raw(),
        setgid: false,
    }
}

/// Not there: fine.
fn remove(dir: &Folder, name: &str) -> Result<(), String> {
    match there(dir, name)? {
        true => dir.remove_tree(name.as_ref()).map_err(|e| e.text),
        false => Ok(()),
    }
}

/// The files in it, with pauses: Live records on this disk. Folders are left.
pub(super) fn remove_slowly(dir: &Folder, name: &OsStr) -> Result<(), String> {
    fn go(folder: &Folder, mount: u64, deep: usize, work: &mut u64) -> Result<(), Errno> {
        if deep > 60 || folder.mount()? != mount {
            return Ok(()); // `remove` knows what to do
        }
        for (name, kind) in folder.names()? {
            if kind == place::Kind::Folder {
                go(&folder.open(&name)?, mount, deep + 1, work)?;
                continue;
            }
            *work += 1 + (folder.look(&name)?.st_size as u64 >> 20);
            folder.unlink(&name)?;
            if *work >= 32 {
                *work = 0;
                thread::sleep(PAUSE);
            }
        }
        Ok(())
    }
    let done = match dir.open(name) {
        Ok(folder) => dir.mount().and_then(|mount| go(&folder, mount, 0, &mut 0)),
        Err(e) => Err(e),
    };
    match done {
        Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR) => Ok(()),
        done => done.map_err(|e| fault(name, e).into()),
    }
}

/// Bytes on the disk of all below it.
pub(super) fn count(folder: &Folder) -> Result<u64, String> {
    let mut bytes = 0;
    for (name, kind) in folder.names().map_err(|e| e.to_string())? {
        let Ok(s) = folder.look(&name) else { continue };
        bytes += s.st_blocks as u64 * 512;
        if kind == place::Kind::Folder {
            bytes += count(&enter(folder, &name)?)?;
        }
    }
    Ok(bytes)
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Does `work` on a thread of its own. This one asks the caller if it must stop, and tells how far it is:
/// both functions belong to it alone.
fn beside<T: Send>(
    stop: &dyn Fn() -> bool,
    report: &Report,
    work: impl FnOnce(&Stop, &Report) -> T + Send,
) -> T {
    let ends = Stop::default();
    thread::scope(|all| {
        let (send, news) = channel::<(String, u64, u64)>();
        let ours = &ends;
        let work = all.spawn(move || {
            let tell = |step: &str, done: u64, total: u64| {
                let _ = send.send((step.into(), done, total));
            };
            work(ours, &tell)
        });
        loop {
            match news.recv_timeout(LOOK) {
                Ok((step, done, total)) => report(&step, done, total),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !ends.stopped() && stop() {
                ends.stop();
            }
        }
        work.join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}
