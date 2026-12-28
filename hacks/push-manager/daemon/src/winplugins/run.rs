//! Starts programs of Wine as user ableton. Live's plugins use the same Wine server: it is never ended,
//! and nothing that it needs.

use crate::log;
use crate::run::{Run, RunError, Stop, User};
use rustix::process::{Pid, Signal, kill_process, setpriority_process};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

/// Of the user. Wine keeps nothing there.
pub const HOME: &str = "/data";
/// Push's own X server.
const DISPLAY: &str = ":0";
/// Marks all that one run has started.
pub const JOB: &str = "PUSH_HACK_JOB";
/// In run/ of a plugin's window, while that window shows a plugin that plays in Live: a link to the
/// socket for web pages (`Pages` in plugins/window/pages.rs).
pub const DOOR: &str = "pages.sock";
/// In bin/ of the runtime: the first name under which Wine looks for a browser.
pub const BROWSER: &str = "xdg-open";
/// Wine's own libraries stand for these, and we have none: always so.
const OVERRIDES: &str = "mscoree,mshtml=;winemenubuilder.exe=d";
/// Direct3D. DXVK's libraries of these lie in the Windows drive (`direct3d` in host.rs). "b": Wine's own
/// are taken all the same. "n,b": DXVK's.
const DIRECT3D: &str = "d3d9,d3d10core,d3d11,dxgi";
/// Between two looks for programs that others need too.
const LOOK: Duration = Duration::from_secs(1);
const TWICE: Duration = Duration::from_millis(500);

/// One Wine, with one Windows drive.
#[derive(Clone, Debug, PartialEq)]
pub struct Wine {
    pub runtime: PathBuf,
    pub prefix: PathBuf,
}

impl Wine {
    pub fn program(&self) -> PathBuf {
        self.runtime.join("bin/wine")
    }

    /// Set for a plugin that draws on a screen without the graphics chip: no DXVK there, though Vulkan
    /// works. Such a screen cannot show what Vulkan draws.
    pub const PLAIN_DIRECT3D: &'static str = "PUSH_HACK_PLAIN_DIRECT3D";

    /// There while Vulkan works on this Push: Push Manager asks the driver at each of its starts
    /// (`look_at_vulkan` in host.rs). A plugin's start script takes DXVK only with it.
    pub fn vulkan_mark(&self) -> PathBuf {
        self.runtime.with_file_name("vulkan-works")
    }

    /// The test program of Vulkan's makers. Not there in a build without the driver.
    pub fn vulkan_tool(&self) -> PathBuf {
        self.runtime.join("vulkan/vulkaninfo")
    }

    /// The one place for these. What we start ourselves (Wine's set-up, installers) has Wine's own
    /// Direct3D: the script below changes that for plugins.
    fn environment(&self) -> Vec<(&'static str, OsString)> {
        let bin = self.runtime.join("bin");
        let mut path = bin.clone().into_os_string();
        path.push(":/usr/local/bin:/usr/bin:/bin");
        vec![
            ("HOME", HOME.into()),
            ("PATH", path),
            ("WINEPREFIX", self.prefix.clone().into()),
            ("WINELOADER", self.program().into()),
            ("WINESERVER", bin.join("wineserver").into()),
            ("WINEDLLPATH", self.runtime.join("yabridge").into()),
            ("LD_LIBRARY_PATH", self.runtime.join("lib").into()),
            // the list that names our Vulkan driver in lib/. Vulkan's loader looks nowhere else then
            (
                "VK_ICD_FILENAMES",
                self.runtime.join("vulkan/intel_icd.json").into(),
            ),
            // Wine copies a picture to the window right after the plugin shows it. With "wait for the
            // screen" the driver puts it in later: the window was one picture behind, and black until
            // the plugin drew twice (Serum 2, measured on a Push)
            ("MESA_VK_WSI_PRESENT_MODE", "immediate".into()),
            // nothing waits for the screen now: DXVK holds a plugin that draws on and on to 60 a second
            ("DXVK_FRAME_RATE", "60".into()),
            // without it Wine makes no file with a letter outside ASCII in its name
            ("LC_ALL", "en_US.UTF-8".into()),
            ("WINEARCH", "win64".into()),
            ("WINEDEBUG", "-all".into()),
            ("WINEDLLOVERRIDES", format!("{OVERRIDES};{DIRECT3D}=b").into()),
        ]
    }

    /// bin/xdg-open. A plugin that plays in Live asks for a web page, to sign in: Wine looks for a
    /// browser in PATH, the Push has none, and bin/ is in the PATH of each plugin. The address goes to
    /// the window of ours that is open for a plugin of Live. No such window: nothing happens, as before.
    /// `window`: the home of the window's program. Its names are in plugins/window too: change both.
    pub fn browser_script(window: &Path) -> String {
        let quoted = |path: PathBuf| path.to_string_lossy().replace('\'', r"'\''");
        let door = quoted(window.join("run").join(DOOR));
        let program = quoted(window.join("plugin-window"));
        let mut text = String::from("#!/bin/sh\n# Made by Push Manager\n");
        // what we start ourselves (an installer) is no plugin of Live
        let _ = writeln!(text, "[ -z \"${JOB}\" ] || exit 1");
        // Wine's libraries are not for our program
        text.push_str("unset LD_LIBRARY_PATH\n");
        let _ = writeln!(text, "export PUSH_HACK_PAGES='{door}'");
        let _ = writeln!(text, "exec '{program}' --page \"$@\"");
        text
    }

    /// yabridge-host.exe: yabridge starts it from Live, for each plugin. It has all in itself, no other
    /// file can be missing, and it writes no log.
    pub fn host_script(&self) -> String {
        self.script(Some(DISPLAY), None)
    }

    /// `display` None: it has the one of the program that starts it. `first`: before all others in PATH.
    pub fn script(&self, display: Option<&str>, first: Option<&Path>) -> String {
        let mut text = String::from("#!/bin/sh\n# Made by Push Manager\n");
        text.push_str("unset LD_PRELOAD PYTHONHOME PYTHONPATH\n");
        let quoted = |value: &OsStr| value.to_string_lossy().replace('\'', r"'\''");
        for (name, value) in self.environment() {
            let _ = writeln!(text, "export {name}='{}'", quoted(&value));
        }
        if let Some(first) = first {
            let _ = writeln!(
                text,
                "export PATH='{}':\"$PATH\"",
                quoted(first.as_os_str())
            );
        }
        // looked at when a plugin starts: after an update of AbletonOS the driver may not work any more
        let mark = self.vulkan_mark();
        let _ = writeln!(
            text,
            "[ -e '{}' ] && [ -z \"${}\" ] && export WINEDLLOVERRIDES='{OVERRIDES};{DIRECT3D}=n,b'",
            quoted(mark.as_os_str()),
            Self::PLAIN_DIRECT3D
        );
        let program = self.runtime.join("yabridge/yabridge-host.exe.so");
        if let Some(display) = display {
            let _ = writeln!(text, "export DISPLAY={display}");
        }
        let _ = writeln!(
            text,
            "exec '{}' '{}' \"$@\"",
            quoted(self.program().as_os_str()),
            quoted(program.as_os_str())
        );
        text
    }
}

/// Where a program of Wine may open windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Screen<'a> {
    None,
    /// Push's own X server: nobody sees them.
    Push,
    Own(&'a Own),
}

/// The screen of a window in the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    /// ":5"
    pub display: String,
    /// for XAUTHORITY
    pub key: PathBuf,
    /// Name of the run: all that it starts has it.
    pub job: String,
}

/// A desktop of its own in Wine, with programs that the user clicks through. The windows of Live's
/// plugins are on another one, so the two never send each other messages. Wine ends it with its last
/// program.
pub const DESKTOP: &str = "push-setup";

/// For tests to play.
pub trait Runner: Send + Sync {
    /// `wine` with these arguments. Gives its output.
    fn run(
        &self,
        wine: &Wine,
        limit: Duration,
        on: Screen,
        args: &[&OsStr],
        stop: &Stop,
    ) -> Result<Vec<u8>, RunError>;

    /// Until all programs of this drive have ended by themselves, and the server with them.
    fn rest(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Result<(), RunError>;

    /// What `vulkaninfo --summary` says, with our driver. No program of Wine.
    fn vulkan(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Result<Vec<u8>, RunError>;

    /// Kills all of this drive, its server too. Only for a drive that no plugin has.
    fn end(&self, wine: &Wine);
}

/// The real ones.
pub struct Programs {
    /// None: ableton
    pub user: Option<User>,
    /// Times all limits. 1, but more where a test is slow.
    pub slow: u32,
}

impl Programs {
    fn with(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Run {
        let mut run = Run::helper(limit * self.slow);
        run.user = self.user.clone();
        run.stop = stop.clone();
        run.alone = true;
        let all = wine.environment().into_iter();
        run.environment = all.map(|(name, value)| (name.into(), value)).collect();
        run
    }
}

impl Runner for Programs {
    fn run(
        &self,
        wine: &Wine,
        limit: Duration,
        on: Screen,
        args: &[&OsStr],
        stop: &Stop,
    ) -> Result<Vec<u8>, RunError> {
        let mut run = self.with(wine, limit, stop);
        let program = wine.program();
        if args.starts_with(&["reg".as_ref(), "import".as_ref()]) {
            run.nice = 0; // Live is off, and the user waits
        }
        let args = [&[program.as_os_str()], args].concat();
        match on {
            Screen::None => {}
            Screen::Push => run.environment.push(("DISPLAY".into(), DISPLAY.into())),
            Screen::Own(own) => {
                let display = own.display.clone().into();
                run.environment.push(("DISPLAY".into(), display));
                let key = own.key.clone().into();
                run.environment.push(("XAUTHORITY".into(), key));
                return run_as(run, &own.job, true, &args);
            }
        }
        run_beside(run, on != Screen::None, &args)
    }

    fn rest(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Result<(), RunError> {
        // -w only waits
        let server = wine.runtime.join("bin/wineserver");
        let run = self.with(wine, limit, stop);
        run.go(&[server.as_ref(), "-w".as_ref()]).map(drop)
    }

    fn vulkan(&self, wine: &Wine, limit: Duration, stop: &Stop) -> Result<Vec<u8>, RunError> {
        let tool = wine.vulkan_tool();
        let run = self.with(wine, limit, stop);
        run.go(&[tool.as_ref(), "--summary".as_ref()])
    }

    fn end(&self, wine: &Wine) {
        let pair = [b"WINEPREFIX=", wine.prefix.as_os_str().as_bytes()].concat();
        for _ in 0..40 {
            let mut any = false;
            each(|number, _, environ| {
                if has(environ, &pair) {
                    any = true;
                    let _ = kill_process(number, Signal::KILL);
                }
            });
            if !any {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        log::line("wine: programs of a drive that is not finished do not end");
    }
}

/// A program that starts Wine, or that loads a plugin through yabridge. It can be the first to start the
/// server that plugins in Live use after that. `shared`: they can use it while this still runs.
pub fn run_beside(run: Run, shared: bool, args: &[&OsStr]) -> Result<Vec<u8>, RunError> {
    run_as(run, &new_job(), shared, args)
}

pub fn new_job() -> String {
    crate::plugins::disk::new_name("job-")
}

fn run_as(mut run: Run, job: &str, shared: bool, args: &[&OsStr]) -> Result<Vec<u8>, RunError> {
    run.environment.push((JOB.into(), job.into()));
    run.alone = true;
    let done = thread::scope(|all| {
        let (over, ends) = channel::<()>();
        if shared {
            all.spawn(|| {
                let ends = ends;
                while ends.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                    lift(job);
                }
            });
        }
        let done = run.go(args);
        drop(over);
        done
    });
    // also when all went well: what an installer left behind could still write
    if end(job) {
        thread::sleep(TWICE);
        end(job);
    }
    lift(job);
    done
}

/// At our start: no job of ours runs yet, so all that has a mark is of a Push Manager that died.
pub fn end_dead() {
    let mark = format!("{JOB}=");
    let mut jobs = BTreeSet::new();
    each(|_, _, environ| {
        let mut pairs = environ.split(|b| *b == 0);
        let job = pairs.find_map(|pair| pair.strip_prefix(mark.as_bytes()));
        jobs.extend(job.map(|job| String::from_utf8_lossy(job).into_owned()));
    });
    if jobs.iter().filter(|job| end(job)).count() > 0 {
        log::line("wine: ended an installer that was left over");
        thread::sleep(TWICE);
        jobs.iter().for_each(|job| _ = end(job));
    }
    jobs.iter().for_each(|job| lift(job));
}

/// The path of Windows in a command line, in small letters. Wine puts it there. Before that it is the
/// one of `wine`.
fn windows_path(cmdline: &[u8]) -> Option<String> {
    let path = cmdline.split(|b| *b == 0).find(
        |arg| matches!(arg, [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic()),
    )?;
    let path = String::from_utf8_lossy(path).to_ascii_lowercase();
    Some(path.replace('/', "\\"))
}

/// Programs of Windows that installers start. Wine itself does not need them.
const TOOLS: [&str; 14] = [
    "msiexec",
    "cmd",
    "conhost",
    "start",
    "regsvr32",
    "rundll32",
    "regedit",
    "reg",
    "notepad",
    "iexplore",
    "winhlp32",
    "wscript",
    "cscript",
    "powershell",
];

/// Command line and environment of a process: a program that this job has brought. Not one of Wine's
/// own: Live's plugins can use those by now.
pub fn ours(cmdline: &[u8], environ: &[u8], job: &str) -> bool {
    if !of_job(environ, job) {
        return false;
    }
    let Some(path) = windows_path(cmdline) else {
        return false;
    };
    let Some(own) = path.strip_prefix("c:\\windows\\") else {
        return true;
    };
    // installers unpack there too
    let path = own.split(".exe").next().unwrap_or_default();
    let program = path.rsplit('\\').next().unwrap_or_default();
    own.starts_with("temp\\")
        || TOOLS.contains(&program)
        || program == "explorer"
            && cmdline
                .windows(DESKTOP.len())
                .any(|w| w == DESKTOP.as_bytes())
}

/// Wine's own: its server, and programs of Windows. Not our helper in Python.
pub fn shared(cmdline: &[u8], environ: &[u8], job: &str) -> bool {
    let first = cmdline.split(|b| *b == 0).next().unwrap_or_default();
    let server = first.rsplit(|b| *b == b'/').next() == Some(b"wineserver");
    let own = || windows_path(cmdline).is_some_and(|path| path.starts_with("c:\\windows\\"));
    of_job(environ, job) && (server || own()) && !ours(cmdline, environ, job)
}

fn of_job(environ: &[u8], job: &str) -> bool {
    has(environ, format!("{JOB}={job}").as_bytes())
}

fn has(environ: &[u8], pair: &[u8]) -> bool {
    environ.split(|b| *b == 0).any(|own| own == pair)
}

/// Number, command line and environment of all processes.
fn each(mut f: impl FnMut(Pid, &[u8], &[u8])) {
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let number = entry.file_name();
        let number = number.to_str().and_then(|n| n.parse().ok());
        let Some(number) = number.and_then(Pid::from_raw) else {
            continue;
        };
        let read = |name: &str| fs::read(entry.path().join(name)).unwrap_or_default();
        f(number, &read("cmdline"), &read("environ"));
    }
}

/// Kills `ours`. true: there was one.
fn end(job: &str) -> bool {
    let mut any = false;
    each(|number, cmdline, environ| {
        if !ours(cmdline, environ, job) {
            return;
        }
        any = true;
        if let Err(e) = kill_process(number, Signal::KILL) {
            log::line(&format!("wine: {}: {e}", number.as_raw_nonzero()));
        }
    });
    any
}

/// Resident bytes of `ours`.
pub fn memory(job: &str) -> u64 {
    let mut pages = 0;
    each(|number, cmdline, environ| {
        if ours(cmdline, environ, job) {
            let path = format!("/proc/{}/statm", number.as_raw_nonzero());
            let text = fs::read_to_string(path).unwrap_or_default();
            let its = text.split(' ').nth(1).and_then(|n| n.parse::<u64>().ok());
            pages += its.unwrap_or(0);
        }
    });
    pages * rustix::param::page_size() as u64
}

/// `shared` serve the plugins in Live too: so not at our nice 19. Each thread has its own.
fn lift(job: &str) {
    each(|number, cmdline, environ| {
        if !shared(cmdline, environ, job) {
            return;
        }
        let threads = Path::new("/proc").join(number.to_string()).join("task");
        for thread in fs::read_dir(threads).into_iter().flatten().flatten() {
            let thread = thread.file_name();
            let thread = thread.to_str().and_then(|n| n.parse().ok());
            if let Some(thread) = thread.and_then(Pid::from_raw) {
                let _ = setpriority_process(Some(thread), 0);
            }
        }
    });
}
