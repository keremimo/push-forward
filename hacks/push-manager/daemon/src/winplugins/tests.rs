//! As root, in a container. Packages are small ones, Wine is played. The last one is real.

use super::deb::{Kind, Take, Unpack};
use super::host::{Host, Part, bridge_name};
use super::installer::{How, KIND, NOTHING, UNKNOWN, WAITS, how};
use super::priority::{Watch, higher};
use super::run::{DESKTOP, Programs, Runner, Screen, Wine, ours, shared};
use super::*;
use crate::files::place::Owner;
use crate::files::steps::Steps;
use crate::plugins::disk::{cut, hex, top};
use crate::plugins::helper::Source;
use crate::run::{RunError, Stop, User};
use crate::tests::go::Folder;
use rustix::process::Rlimit;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const OLD_LOADER: &[u8] = b"/lib64/ld-linux-x86-64.so.2\0";
const PUSH_LOADER: &[u8] = b"/lib/ld-linux-x86-64.so.2\0\0\0";

enum Is<'a> {
    File(&'a [u8]),
    Link(&'a str),
}
use Is::{File, Link};

/// Names are written as they are, also bad ones.
fn tar(entries: &[(&str, Is)]) -> Vec<u8> {
    let mut all = tar::Builder::new(Vec::new());
    for (name, is) in entries {
        let mut head = tar::Header::new_ustar();
        head.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        let data = match is {
            File(data) => {
                head.set_mode(0o755);
                *data
            }
            Link(to) => {
                head.set_entry_type(tar::EntryType::Symlink);
                head.set_link_name_literal(to).unwrap();
                b""
            }
        };
        head.set_size(data.len() as u64);
        head.set_cksum();
        all.append(&head, data).unwrap();
    }
    all.into_inner().unwrap()
}

fn deb(entries: &[(&str, Is)]) -> Vec<u8> {
    let data = compress_to_vec(&tar(entries)[..], CompressionLevel::Fastest);
    ar("data.tar.zst", &data)
}

/// As older packages are: xz, not zstd.
fn deb_xz(entries: &[(&str, Is)]) -> Vec<u8> {
    let mut data = Vec::new();
    lzma_rs::xz_compress(&mut &tar(entries)[..], &mut data).unwrap();
    ar("data.tar.xz", &data)
}

fn ar(name: &str, data: &[u8]) -> Vec<u8> {
    let mut all = b"!<arch>\n".to_vec();
    // the first one has an odd length
    for (name, data) in [("debian-binary", &b"2.0"[..]), (name, data)] {
        let size = data.len();
        writeln!(
            all,
            "{name:<16}{:<12}{:<6}{:<6}{:<8}{size:<10}`",
            0, 0, 0, 100644
        )
        .unwrap();
        all.extend(data);
        all.resize(all.len() + size % 2, b'\n');
    }
    all
}

fn targz(entries: &[(&str, Is)]) -> Vec<u8> {
    let mut all = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    all.write_all(&tar(entries)).unwrap();
    all.finish().unwrap()
}

fn root() -> Owner {
    Owner {
        uid: 0,
        gid: 0,
        setgid: false,
    }
}

/// Into an empty folder. Gives what is there: path and content, or -> and target.
fn unpack(package: &[u8], takes: &[Take]) -> Result<HashMap<String, Vec<u8>>, String> {
    let t = Folder::new();
    let (from, to) = (t.0.join("package"), t.0.join("to"));
    fs::write(&from, package).unwrap();
    fs::create_dir(&to).unwrap();
    let to = top(&to).unwrap();
    let steps = Steps::new(&to);
    let unpack = Unpack {
        steps: &steps,
        batch: &steps.batch(),
        to: &to,
        owner: root(),
        stop: &Stop::default(),
    };
    let done = unpack.package(fs::File::open(from).unwrap(), Kind::Deb, takes);
    let mut all = HashMap::new();
    tree(&t.0.join("to"), "", &mut all);
    done.map(|()| all)
}

fn tree(folder: &Path, at: &str, all: &mut HashMap<String, Vec<u8>>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = format!("{at}{}", path.file_name().unwrap().to_str().unwrap());
        if let Ok(target) = fs::read_link(&path) {
            all.insert(name, format!("-> {}", target.display()).into_bytes());
        } else if path.is_dir() {
            tree(&path, &format!("{name}/"), all);
        } else {
            all.insert(name, fs::read(&path).unwrap());
        }
    }
}

const BIN: &[Take] = &[("opt/w/bin", "bin")];

/// the file is called as at its address. an address that gives no good name: a plain one
#[test]
fn bridge_has_the_name_of_its_address() {
    assert_eq!(
        bridge_name("https://a/b/v1/yabridge-1-x-8.tar.gz"),
        "yabridge-1-x-8.tar.gz"
    );
    for odd in [
        "",
        "https://a/b/",
        "https://a/..",
        "https://a/b?c=d",
        "https://a/.hidden",
        "a b",
    ] {
        assert_eq!(bridge_name(odd), "yabridge.tar.gz", "{odd}");
    }
}

/// xcompmgr's package is from 2019: xz. the same files come out
#[test]
fn unpack_deb_with_xz() {
    let entries = [
        ("./opt/w/bin/tool", File(b"program")),
        ("./opt/w/bin/link", Link("tool")),
        ("./other", File(b"not wanted")),
    ];
    let all = unpack(&deb_xz(&entries), BIN).unwrap();
    assert_eq!(all["bin/tool"], b"program");
    assert_eq!(all["bin/link"], b"-> tool");
    assert_eq!(all.len(), 2);
    // cut in the middle: an error, no panic
    let whole = deb_xz(&entries);
    assert!(unpack(&whole[..whole.len() - 40], BIN).is_err());
}

#[test]
fn unpack_deb() {
    let good = [
        ("./opt/w/bin/a", File(b"A")),
        ("./opt/w/bin/deep/b", Link("../a")),
        ("./opt/w/binary", File(b"no")),
        ("./usr/share/c", File(b"no")),
    ];
    let all = unpack(&deb(&good), BIN).unwrap();
    let want = [("bin/a", &b"A"[..]), ("bin/deep/b", b"-> ../a")];
    let want = want.map(|(name, data)| (name.to_owned(), data.to_vec()));
    assert_eq!(all, HashMap::from(want));

    let one = |name, is| unpack(&deb(&[("./opt/w/bin/a", File(b"A")), (name, is)]), BIN);
    for name in ["../x", "./opt/w/bin/../../../../x", "/etc/x"] {
        let e = one(name, File(b"x")).unwrap_err();
        assert!(e.ends_with("leads out of the package"), "{name}: {e}");
    }
    for target in ["/etc/passwd", "../../x", "x/../../../y"] {
        let e = one("./opt/w/bin/l", Link(target)).unwrap_err();
        assert_eq!(e, "the link ./opt/w/bin/l leads out", "{target}");
    }
    // through a link that the package has made
    let through = [
        ("./opt/w/bin/l", Link("x")),
        ("./opt/w/bin/l/y", File(b"y")),
    ];
    assert!(unpack(&deb(&through), BIN).is_err());
    let e = unpack(&deb(&[("./a", File(b"A"))]), BIN).unwrap_err();
    assert_eq!(e, "opt/w/bin is not in the package");
    let e = unpack(b"PK..", BIN).unwrap_err();
    assert!(!e.is_empty());
}

#[test]
fn loader_path() {
    let program = [b"\x7fELF....", OLD_LOADER, b"rest"].concat();
    let big = [&program[..], &vec![7; 600 << 10]].concat();
    let text = [b"#!/bin/sh ", OLD_LOADER].concat();
    let all = unpack(
        &deb(&[
            ("./opt/w/bin/program", File(&program)),
            ("./opt/w/bin/big", File(&big)),
            ("./opt/w/bin/library", File(b"\x7fELF without one")),
            ("./opt/w/bin/text", File(&text)),
        ]),
        BIN,
    )
    .unwrap();
    let changed = [b"\x7fELF....", PUSH_LOADER, b"rest"].concat();
    assert_eq!(all["bin/program"], changed);
    assert_eq!(all["bin/big"].len(), big.len());
    assert!(all["bin/big"].starts_with(&changed));
    assert_eq!(all["bin/library"], b"\x7fELF without one");
    assert_eq!(all["bin/text"], text);
}

type Play = dyn Fn(&Wine, &[String], &Stop) -> Result<(), RunError> + Send + Sync;

/// Writes down all calls. `play` does what the program would do.
#[derive(Clone)]
struct Played {
    calls: Arc<Mutex<Vec<String>>>,
    play: Arc<Play>,
    /// What vulkaninfo says.
    vulkan: Arc<Mutex<String>>,
}

impl Runner for Played {
    fn run(
        &self,
        wine: &Wine,
        _: Duration,
        on: Screen,
        args: &[&OsStr],
        stop: &Stop,
    ) -> Result<Vec<u8>, RunError> {
        let args: Vec<_> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let on = match on {
            Screen::None => String::new(),
            Screen::Push => " (display)".into(),
            Screen::Own(own) => format!(" ({})", own.display),
        };
        self.calls.lock().unwrap().push(args.join(" ") + &on);
        (self.play)(wine, &args, stop).map(|()| Vec::new())
    }

    fn rest(&self, _: &Wine, _: Duration, _: &Stop) -> Result<(), RunError> {
        self.calls.lock().unwrap().push("rest".into());
        Ok(())
    }

    fn vulkan(&self, wine: &Wine, _: Duration, _: &Stop) -> Result<Vec<u8>, RunError> {
        assert!(wine.vulkan_tool().exists());
        self.calls.lock().unwrap().push("vulkaninfo".into());
        Ok(self.vulkan.lock().unwrap().clone().into_bytes())
    }

    fn end(&self, wine: &Wine) {
        assert!(wine.prefix.ends_with("prefix.new"));
    }
}

/// Files by address.
#[derive(Clone, Default)]
struct Net {
    files: HashMap<String, Vec<u8>>,
    /// What goes wrong at an address that has no file. None: "no such file".
    fails: HashMap<String, String>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Source for Net {
    fn open(&self, url: &str, _: u64, _: &Stop) -> io::Result<Box<dyn Read>> {
        self.asked.lock().unwrap().push(url.into());
        let file = self.files.get(url).cloned();
        let why = self.fails.get(url).map_or("no such file", |why| why);
        let file = file.ok_or_else(|| io::Error::other(why))?;
        Ok(Box::new(io::Cursor::new(file)))
    }
}

struct Bench {
    t: Folder,
    net: Net,
    parts: Vec<Part>,
    calls: Arc<Mutex<Vec<String>>>,
    play: Arc<Play>,
    vulkan: Arc<Mutex<String>>,
}

fn failed(why: &str) -> RunError {
    RunError::Failed {
        said: Vec::new(),
        why: why.into(),
    }
}

/// What Wine does.
fn wine(wine: &Wine, args: &[String], _: &Stop) -> Result<(), RunError> {
    assert!(wine.program().exists());
    if args[0] == "wineboot" {
        let user = wine.prefix.join("drive_c/users/ableton");
        fs::create_dir_all(&user).unwrap();
        let _ = symlink("/data", user.join("Documents"));
        let system = wine.prefix.join("drive_c/windows/system32");
        fs::create_dir_all(&system).unwrap();
        for name in ["d3d8.dll", "d3d11.dll"] {
            fs::write(system.join(name), "wine's").unwrap();
        }
    }
    Ok(())
}

/// What vulkaninfo says of a chip that will do.
const CHIP: &str = "\nDevices:\n========\nGPU0:\n\tapiVersion = 4206847 (1.3.255)\n\
                    \tdeviceType = PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU\n\tdeviceName = chip\n";
const DIRECT3D: [&str; 4] = ["d3d9.dll", "d3d10core.dll", "d3d11.dll", "dxgi.dll"];

impl Bench {
    fn new() -> Bench {
        Bench::of(false)
    }

    /// With the Vulkan driver, its test program and DXVK, as a real build has them.
    fn with_direct3d() -> Bench {
        Bench::of(true)
    }

    fn of(direct3d: bool) -> Bench {
        let program = [b"\x7fELF", OLD_LOADER].concat();
        let more = [
            (
                "vulkan.deb",
                Kind::Deb,
                &[
                    ("usr/lib/libvulkan_intel.so", "lib/libvulkan_intel.so"),
                    ("usr/bin/vulkaninfo", "vulkan/vulkaninfo"),
                ][..],
                deb(&[
                    ("./usr/lib/libvulkan_intel.so", File(b"driver")),
                    ("./usr/bin/vulkaninfo", File(b"tool")),
                ]),
            ),
            (
                "dxvk.tar.gz",
                Kind::TarGz,
                &[("dxvk-1/x64", "dxvk")][..],
                targz(&[
                    ("dxvk-1/x32/d3d11.dll", File(b"for 32 bits")),
                    ("dxvk-1/x64/d3d8.dll", File(b"dxvk d3d8.dll")),
                    ("dxvk-1/x64/d3d9.dll", File(b"dxvk d3d9.dll")),
                    ("dxvk-1/x64/d3d10core.dll", File(b"dxvk d3d10core.dll")),
                    ("dxvk-1/x64/d3d11.dll", File(b"dxvk d3d11.dll")),
                    ("dxvk-1/x64/dxgi.dll", File(b"dxvk dxgi.dll")),
                ]),
            ),
        ];
        let packages = [
            (
                "wine.deb",
                Kind::Deb,
                BIN,
                deb(&[("./opt/w/bin/wine", File(&program))]),
            ),
            (
                "lib.deb",
                Kind::Deb,
                &[("usr/l", "lib/l")][..],
                deb(&[("./usr/l", File(b"library"))]),
            ),
            (
                "bridge.tar.gz",
                Kind::TarGz,
                &[("yabridge", "yabridge")][..],
                targz(&[
                    ("yabridge/yabridge-host.exe", File(b"theirs")),
                    ("yabridge/yabridge-host.exe.so", File(b"so")),
                    ("yabridge/libyabridge-chainloader-vst3.so", File(b"loader")),
                ]),
            ),
        ];
        let mut net = Net::default();
        let packages = packages.into_iter();
        let packages = packages.chain(more.into_iter().filter(|_| direct3d));
        let parts = packages.map(|(name, kind, takes, data)| {
            let url = format!("https://a/{name}");
            let part = Part {
                name: name.into(),
                url: url.clone(),
                sha256: hex(Sha256::new_with_prefix(&data)),
                size: data.len() as u64,
                kind,
                takes,
            };
            net.files.insert(url, data);
            part
        });
        let parts = parts.collect();
        let t = Folder::new();
        fs::create_dir(t.0.join("home")).unwrap();
        Bench {
            parts,
            net,
            t,
            calls: Arc::default(),
            play: Arc::new(wine),
            vulkan: Arc::default(),
        }
    }

    fn host(&self) -> Host {
        Host {
            dir: self.dir(),
            link: self.t.0.join("home/.local/share/yabridge"),
            parts: self.parts.clone(),
            source: Box::new(self.net.clone()),
            steps: Arc::new(Steps::new(fs::File::open(&self.t.0).unwrap())),
            runner: Box::new(Played {
                calls: self.calls.clone(),
                play: self.play.clone(),
                vulkan: self.vulkan.clone(),
            }),
            user: Some(ableton()),
            free: 0,
            work: Mutex::default(),
            counted: Mutex::default(),
        }
    }

    fn dir(&self) -> PathBuf {
        self.t.0.join("windows-plugins")
    }

    fn names(&self) -> Vec<String> {
        let names = fs::read_dir(self.dir()).unwrap();
        let mut names: Vec<_> = names
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.net.asked.lock().unwrap())
    }
}

fn ableton() -> User {
    User {
        name: "ableton".into(),
        uid: 1000,
        gid: 100,
        home: "/data".into(),
    }
}

fn go(host: &Host) -> Result<(), String> {
    host.turn_on(&|| false, &|_, _, _| {})
}

#[test]
fn turn_on() {
    let bench = Bench::new();
    let host = bench.host();
    assert!(!host.ready() && !host.installed());
    let steps = RefCell::new(Vec::new());
    let report = |step: &str, _, _| {
        let mut steps = steps.borrow_mut();
        if steps.last().is_none_or(|last| last != step) {
            steps.push(step.to_owned());
        }
    };
    host.turn_on(&|| false, &report).unwrap();
    let want = [
        "Downloading Wine",
        "Downloading yabridge and DXVK",
        "Unpacking Wine",
        "Preparing Wine",
    ];
    assert_eq!(*steps.borrow(), want);
    let want = [
        "wineboot -i",
        r"reg add HKCU\Software\Wine\X11 Driver /v UseXRandR /d N /f",
        r"reg add HKCU\Software\Wine\X11 Driver /v UseXVidMode /d N /f",
        r"reg add HKCU\Software\Wine\X11 Driver /v UseEGL /d N /f",
        "rest",
        "cmd /c ver (display)",
        "rest",
    ];
    assert_eq!(bench.calls(), want);
    assert_eq!(bench.names(), ["prefix", "runtime"]);
    let dir = bench.dir();
    let version = fs::read_to_string(dir.join("runtime/version")).unwrap();
    assert_eq!(version, "wine-11.0 yabridge-5.1.1-9 4");
    let program = fs::read(dir.join("runtime/bin/wine")).unwrap();
    assert_eq!(program, [b"\x7fELF", PUSH_LOADER].concat());
    // for a plugin in Live that asks for a web page: it runs, and names the window's program beside us
    let browser = dir.join("runtime/bin/xdg-open");
    assert_eq!(fs::metadata(&browser).unwrap().mode() & 0o777, 0o755);
    let window = dir.with_file_name("plugin-window");
    let wanted = format!("exec '{}/plugin-window' --page \"$@\"\n", window.display());
    assert!(fs::read_to_string(&browser).unwrap().ends_with(&wanted));
    let link = fs::read_link(&host.link).unwrap();
    assert_eq!(link, dir.join("runtime/yabridge"));
    let owner = |path: &Path| fs::symlink_metadata(path).unwrap().uid();
    assert_eq!(owner(&dir.join("prefix")), 1000);
    assert_eq!(owner(host.link.parent().unwrap()), 1000);
    assert_eq!(owner(&dir.join("runtime/bin")), 0);
    // an installer must not write into the user's own folder
    let documents = dir.join("prefix/drive_c/users/ableton/Documents");
    assert!(fs::symlink_metadata(&documents).unwrap().is_dir());
    assert_eq!(owner(&documents), 1000);
    assert!(host.ready() && host.installed() && host.bytes() > 0);
    assert_eq!(bench.host().bytes(), host.bytes()); // after a restart
    assert!(host.loader().is_file());

    host.delete().unwrap();
    assert!(!host.ready() && !host.installed() && host.bytes() == 0);
    assert!(fs::symlink_metadata(&host.link).is_err());
    assert!(bench.names().is_empty());
}

/// Whole, but made by another build of ours: old, not damaged.
#[test]
fn of_another_build_is_old() {
    let bench = Bench::new();
    let host = bench.host();
    assert!(!host.old()); // nothing there
    go(&host).unwrap();
    assert!(host.ready() && !host.old());
    let version = bench.dir().join("runtime/version");
    fs::write(&version, "wine-11.0 yabridge-5.1.1-push-hack-8 2").unwrap();
    assert!(!host.ready() && host.old());
    // not a text of ours
    for bad in ["", "\0\0\0\0"] {
        fs::write(&version, bad).unwrap();
        assert!(!host.ready() && !host.old(), "{bad:?}");
    }
    // a part is missing: damaged, whatever the version says
    fs::write(&version, "wine-9.21 yabridge-5.1.1-push-hack-7 2").unwrap();
    assert!(host.old());
    fs::remove_file(host.loader()).unwrap();
    assert!(!host.ready() && !host.old());
    go(&host).unwrap();
    assert!(host.ready() && !host.old());
}

/// A server that answered shows that the Push is on the internet.
#[test]
fn asks_for_the_internet_only_when_no_server_answered() {
    let mut bench = Bench::new();
    let third = bench.parts[2].url.clone();
    bench.net.files.remove(&third).unwrap();
    let mut ends = |why: &str, end: &str| {
        bench.net.fails.insert(third.clone(), why.into());
        let e = go(&bench.host()).unwrap_err();
        let want = format!("bridge.tar.gz could not be downloaded: {why}.{end}");
        assert!(e.ends_with(&want), "{e}");
    };
    let gone = " The file is not at its address. That is not a problem of your Push.";
    ends("the server answered 404 Not Found", gone);
    ends("the server answered 410 Gone", gone);
    ends("the server answered 503 Service Unavailable", " Try again later.");
    ends("the file changed: it has 5 bytes, not 9", "");
    ends("the address is not https", "");
    let ask = " Is the Push on the internet?";
    ends("io: failed to lookup address information", ask);
    ends("no data came for too long", ask);
    ends("the download ended early, at 3 of 9 bytes", ask);
}

#[test]
fn cut_short_keeps_old() {
    let mut bench = Bench::new();
    go(&bench.host()).unwrap();
    let mark = bench.dir().join("runtime/old");
    fs::write(&mark, "").unwrap();
    let state = |bench: &Bench| {
        let mut all = HashMap::new();
        tree(&bench.dir(), "", &mut all);
        all
    };
    let before = state(&bench);

    let third = bench.parts[2].url.clone();
    let file = bench.net.files.remove(&third).unwrap();
    let e = go(&bench.host()).unwrap_err();
    assert!(
        e.contains("bridge.tar.gz could not be downloaded: no such file"),
        "{e}"
    );
    assert_eq!(state(&bench), before);
    // another file than the one that we tested
    bench.net.files.insert(third.clone(), vec![0; file.len()]);
    let e = go(&bench.host()).unwrap_err();
    assert!(e.contains("wrong SHA-256"), "{e}");
    assert_eq!(state(&bench), before);
    bench.net.files.insert(third, file);

    for bad in ["wineboot", "reg", "cmd"] {
        bench.play = Arc::new(move |w, args, stop| match args[0] == bad {
            true => Err(failed("no")),
            false => wine(w, args, stop),
        });
        let e = go(&bench.host()).unwrap_err();
        assert_eq!(e, "Wine does not start: no");
        assert_eq!(state(&bench), before, "{bad}");
    }
    assert!(bench.host().ready());

    // the power went while it unpacked
    bench.play = Arc::new(wine);
    fs::create_dir_all(bench.dir().join("runtime.new/bin")).unwrap();
    fs::create_dir_all(bench.dir().join("prefix.new/drive_c")).unwrap();
    go(&bench.host()).unwrap();
    assert!(!mark.exists());
    assert_eq!(bench.names(), ["prefix", "runtime"]);

    // the first time: nothing stays
    let mut bench = Bench::new();
    bench.play = Arc::new(|_, _, _| Err(failed("no")));
    go(&bench.host()).unwrap_err();
    assert!(bench.names().is_empty() && !bench.host().installed());
}

#[test]
fn stop_ends_it() {
    let mut bench = Bench::new();
    bench.play = Arc::new(|_, _, stop| {
        while !stop.stopped() {
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(RunError::Stopped)
    });
    let prepares = std::cell::Cell::new(false);
    let report = |step: &str, _, _| prepares.set(step == "Preparing Wine");
    let e = bench.host().turn_on(&|| prepares.get(), &report);
    assert_eq!(e.unwrap_err(), "stopped");
    assert!(bench.names().is_empty());
}

#[test]
fn repair_keeps_prefix() {
    let bench = Bench::new();
    go(&bench.host()).unwrap();
    let license = bench.dir().join("prefix/drive_c/license");
    fs::write(&license, "mine").unwrap();
    fs::remove_file(
        bench
            .dir()
            .join("runtime/yabridge/libyabridge-chainloader-vst3.so"),
    )
    .unwrap();
    assert!(!bench.host().ready());
    bench.calls();
    go(&bench.host()).unwrap();
    assert!(bench.host().ready());
    assert_eq!(bench.calls()[0], "wineboot -u");
    assert_eq!(fs::read(license).unwrap(), b"mine");
}

/// The bridge looks for these files, see bridge/patches/0025. Live reads them as another user.
#[test]
fn a_file_keeps_a_plugin_awake() {
    let bench = Bench::new();
    let host = bench.host();
    assert!(host.sleeps("A B.vst3"));
    host.set_sleep("A B.vst3", true).unwrap(); // nothing there: fine
    go(&host).unwrap();
    host.set_sleep("A B.vst3", false).unwrap();
    host.set_sleep("A B.vst3", false).unwrap();
    assert!(!host.sleeps("A B.vst3") && host.sleeps("A.vst3"));
    let awake = bench.dir().join("awake");
    assert_eq!(fs::read(awake.join("A B.vst3")).unwrap(), b"");
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!(mode(&awake), 0o755);
    assert_eq!(mode(&awake.join("A B.vst3")), 0o644);
    go(&host).unwrap(); // an update of Wine keeps it
    assert!(!host.sleeps("A B.vst3"));
    host.set_sleep("A B.vst3", true).unwrap();
    assert!(host.sleeps("A B.vst3"));
    host.set_sleep("B.vst3", false).unwrap();
    host.delete().unwrap();
    assert!(!awake.exists());
}

#[test]
fn delete_waits_for_live() {
    let bench = Bench::new();
    let mut host = bench.host();
    go(&host).unwrap();
    host.runner = Box::new(InUse);
    assert_eq!(host.delete().unwrap_err(), "a Windows plugin still runs");
    assert!(host.ready());
    fs::remove_dir_all(bench.dir().join("runtime")).unwrap(); // nobody to ask
    host.delete().unwrap();
    assert!(!host.installed());
}

/// Its server does not end.
struct InUse;

impl Runner for InUse {
    fn run(
        &self,
        _: &Wine,
        _: Duration,
        _: Screen,
        _: &[&OsStr],
        _: &Stop,
    ) -> Result<Vec<u8>, RunError> {
        Ok(Vec::new())
    }

    fn rest(&self, _: &Wine, limit: Duration, _: &Stop) -> Result<(), RunError> {
        Err(RunError::Late(limit))
    }

    fn vulkan(&self, _: &Wine, _: Duration, _: &Stop) -> Result<Vec<u8>, RunError> {
        Ok(Vec::new())
    }

    fn end(&self, _: &Wine) {}
}

#[test]
fn foreign_link() {
    let bench = Bench::new();
    let host = bench.host();
    let link = &host.link;
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    let want = format!(
        "Another yabridge is installed at {}. Remove it first.",
        link.display()
    );
    symlink("/data/push-hack/wine-test/yabridge", link).unwrap();
    assert_eq!(go(&host).unwrap_err(), want);
    host.delete().unwrap();
    assert!(fs::read_link(link).is_ok()); // not ours
    fs::remove_file(link).unwrap();
    fs::create_dir(link).unwrap();
    assert_eq!(go(&host).unwrap_err(), want);
    assert!(bench.asked().is_empty() && !bench.dir().exists());
}

#[test]
fn parts_save_the_download() {
    let mut bench = Bench::new();
    let parts = bench.dir().join("parts");
    let put = |name: &str, data: &[u8]| {
        fs::create_dir_all(&parts).unwrap();
        fs::write(parts.join(name), data).unwrap();
    };
    let bridge = bench.net.files[&bench.parts[2].url].clone();
    put("wine.deb", &bench.net.files[&bench.parts[0].url]);
    put("lib.deb", b"another one");
    bench.parts[2].url.clear();
    // no address, and not there: before any download
    let e = go(&bench.host()).unwrap_err();
    assert_eq!(e, "This build has no address for its Wine bridge yet.");
    assert!(bench.asked().is_empty());
    put("bridge.tar.gz", &bridge);
    go(&bench.host()).unwrap();
    assert_eq!(bench.asked(), ["https://a/lib.deb"]);
    assert!(bench.host().ready());
    assert_eq!(bench.names(), ["parts", "prefix", "runtime"]);
}

#[test]
fn full_disk() {
    let bench = Bench::new();
    let mut host = bench.host();
    host.free = 1 << 60;
    let e = go(&host).unwrap_err();
    assert!(
        e.starts_with("Push cannot do this now: there is not enough free space"),
        "{e}"
    );
    assert!(bench.asked().is_empty());
}

#[test]
fn host_script() {
    let bench = Bench::new();
    go(&bench.host()).unwrap();
    let runtime = bench.dir().join("runtime");
    let path = runtime.join("yabridge/yabridge-host.exe");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("#!/bin/sh\n"), "{text}");
    let last = text.lines().last().unwrap();
    assert!(
        last.starts_with("exec ") && last.contains("yabridge-host.exe.so'"),
        "{last}"
    );
    // it needs nothing but Wine: run it with a Wine that says what it got
    let fake = "#!/bin/sh\necho \"$@\"; env; ";
    fs::write(runtime.join("bin/wine"), fake).unwrap();
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(runtime.join("bin/wine"), mode).unwrap();
    let said = std::process::Command::new(&path)
        .args(["a b", "c"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PYTHONHOME", "/x")
        .env("PYTHONPATH", "/x")
        .env("XDG_RUNTIME_DIR", "/run/u")
        .output()
        .unwrap();
    assert!(said.status.success(), "{said:?}");
    let said = String::from_utf8(said.stdout).unwrap();
    let so = format!("{} a b c", path.with_extension("exe.so").display());
    assert_eq!(said.lines().next(), Some(&*so));
    let has = |line: &str| said.lines().any(|l| l == line);
    assert!(has("DISPLAY=:0") && has("HOME=/data") && has("XDG_RUNTIME_DIR=/run/u"));
    let prefix = bench.dir().join("prefix");
    assert!(has(&format!("WINEPREFIX={}", prefix.display())));
    assert!(has("LC_ALL=en_US.UTF-8"), "{said}");
    assert!(!said.contains("PYTHON"));
}

/// What a plugin's start script gives Wine: its environment, one line each.
fn script_says(bench: &Bench) -> String {
    script_with(bench, &[])
}

fn script_with(bench: &Bench, more: &[(&str, &str)]) -> String {
    let runtime = bench.dir().join("runtime");
    let fake = "#!/bin/sh\nenv\n";
    fs::write(runtime.join("bin/wine"), fake).unwrap();
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(runtime.join("bin/wine"), mode).unwrap();
    let said = std::process::Command::new(runtime.join("yabridge/yabridge-host.exe"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(more.iter().copied())
        .output()
        .unwrap();
    assert!(said.status.success(), "{said:?}");
    String::from_utf8(said.stdout).unwrap()
}

const WINES: &str = "WINEDLLOVERRIDES=mscoree,mshtml=;winemenubuilder.exe=d;d3d9,d3d10core,d3d11,dxgi=b";
const DXVKS: &str = "WINEDLLOVERRIDES=mscoree,mshtml=;winemenubuilder.exe=d;d3d9,d3d10core,d3d11,dxgi=n,b";

/// DXVK's libraries lie in the Windows drive, the driver has its list, and a plugin gets DXVK: the
/// driver said yes
#[test]
fn direct3d_with_vulkan() {
    let bench = Bench::with_direct3d();
    *bench.vulkan.lock().unwrap() = CHIP.into();
    let host = bench.host();
    go(&host).unwrap();
    let dir = bench.dir();
    let calls = bench.calls();
    assert_eq!(calls.last().unwrap(), "vulkaninfo", "{calls:?}");
    let system = dir.join("prefix/drive_c/windows/system32");
    for name in DIRECT3D {
        let data = fs::read(system.join(name)).unwrap();
        assert_eq!(data, format!("dxvk {name}").into_bytes());
        assert_eq!(fs::metadata(system.join(name)).unwrap().uid(), 1000);
    }
    // not one of those that DXVK replaces here, and nothing half is left
    assert_eq!(fs::read(system.join("d3d8.dll")).unwrap(), b"wine's");
    assert_eq!(fs::read_dir(&system).unwrap().count(), 5);
    let list = fs::read_to_string(dir.join("runtime/vulkan/intel_icd.json")).unwrap();
    assert!(
        list.contains(r#""library_path":"../lib/libvulkan_intel.so""#),
        "{list}"
    );
    assert_eq!(fs::read_to_string(dir.join("vulkan-works")).unwrap(), "chip");
    let said = script_says(&bench);
    assert!(said.lines().any(|l| l == DXVKS), "{said}");
    let list = dir.join("runtime/vulkan/intel_icd.json");
    assert!(said.contains(&format!("VK_ICD_FILENAMES={}\n", list.display())));
    // a picture is in the window at once, and a plugin draws 60 a second at most
    assert!(
        said.lines().any(|l| l == "MESA_VK_WSI_PRESENT_MODE=immediate"),
        "{said}"
    );
    assert!(said.lines().any(|l| l == "DXVK_FRAME_RATE=60"), "{said}");
    // a window on a screen without the graphics chip
    let said = script_with(&bench, &[("PUSH_HACK_PLAIN_DIRECT3D", "1")]);
    assert!(said.lines().any(|l| l == WINES), "{said}");

    // an update of AbletonOS took a library of the driver away: our next start sees it, and a plugin
    // that starts then has Wine's own Direct3D again
    *bench.vulkan.lock().unwrap() = "ERROR: libwayland-client.so.0: cannot open".into();
    host.clean_up();
    assert!(!dir.join("vulkan-works").exists());
    let said = script_says(&bench);
    assert!(said.lines().any(|l| l == WINES), "{said}");
    // and back
    *bench.vulkan.lock().unwrap() = CHIP.into();
    host.clean_up();
    assert!(dir.join("vulkan-works").exists());

    host.delete().unwrap();
    assert!(bench.names().is_empty());
}

/// no yes from the driver at the start: the libraries lie there, and nobody takes them
#[test]
fn direct3d_without_vulkan() {
    let bench = Bench::with_direct3d();
    let host = bench.host();
    go(&host).unwrap();
    assert_eq!(bench.calls().last().unwrap(), "vulkaninfo");
    assert_eq!(bench.names(), ["prefix", "runtime"]);
    let said = script_says(&bench);
    assert!(said.lines().any(|l| l == WINES), "{said}");
}

/// a build without these parts: nobody is asked, and the script is as before
#[test]
fn no_direct3d_parts() {
    let bench = Bench::new();
    go(&bench.host()).unwrap();
    assert!(!bench.calls().contains(&"vulkaninfo".to_owned()));
    assert!(!bench.dir().join("runtime/vulkan").exists());
    let system = bench.dir().join("prefix/drive_c/windows/system32");
    assert_eq!(fs::read(system.join("d3d11.dll")).unwrap(), b"wine's");
    let said = script_says(&bench);
    assert!(said.lines().any(|l| l == WINES), "{said}");
}

const INNO: &[u8] = b"MZ....Inno Setup Setup Data (6.2.0)";

#[test]
fn installer_args() {
    let t = Folder::new();
    let ask = |data: &[u8]| {
        let path = t.0.join("setup.exe");
        fs::write(&path, data).unwrap();
        how(&path)
    };
    let inno = How::Silent(&["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"]);
    assert_eq!(ask(INNO).unwrap(), inno);
    // over the end of a piece
    let mut far = vec![0; (256 << 10) - 10];
    far[..2].copy_from_slice(b"MZ");
    far.extend(&INNO[6..]);
    assert_eq!(ask(&far).unwrap(), inno);
    assert_eq!(ask(b"MZ....NullsoftInst").unwrap(), How::Silent(&["/S"]));
    assert_eq!(ask(b"MZ another one").unwrap(), How::Unknown);
    let msi = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1 Inno Setup Setup Data";
    assert_eq!(ask(msi).unwrap(), How::Msi);
    for other in [&b"\xd0\xcf\x11\xe0 Inno Setup Setup Data"[..], b""] {
        assert_eq!(ask(other).unwrap_err(), KIND);
    }
}

/// A bench with Wine, `play` for the installer, and an empty out/.
fn with_installer(play: impl Fn(&Path) -> Result<(), RunError> + Send + Sync + 'static) -> Bench {
    let mut bench = Bench::new();
    bench.play = Arc::new(move |w, args, stop| match args[0].ends_with("setup.exe") {
        true => play(&w.prefix.join("drive_c")),
        false => wine(w, args, stop),
    });
    go(&bench.host()).unwrap();
    fs::write(bench.t.0.join("setup.exe"), INNO).unwrap();
    fs::create_dir(bench.t.0.join("out")).unwrap();
    bench.calls();
    bench
}

fn install(bench: &Bench) -> (Result<Brought, Trouble>, Vec<String>) {
    let out = bench.t.0.join("out");
    let exe = bench.t.0.join("setup.exe");
    let done = bench.host().install(&exe, &out, &|| false);
    let mut all = HashMap::new();
    tree(&out, "", &mut all);
    let mut all: Vec<_> = all.into_keys().collect();
    all.sort();
    (done, all)
}

fn put(drive: &Path, path: &str) {
    let path = drive.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "x").unwrap();
}

#[test]
fn install_collects() {
    let bench = with_installer(|drive| {
        put(drive, "Program Files/Common Files/VST3/Maker/A.vst3");
        put(
            drive,
            "Program Files/Common Files/VST3/B.vst3/Contents/x86_64-win/B.vst3",
        );
        put(drive, "Program Files (x86)/Common Files/VST3/A.vst3");
        put(drive, "Program Files/VstPlugins/A.dll");
        put(drive, "windows/temp/C.vst3");
        put(drive, "users/ableton/AppData/Local/Temp/is-1/setup.tmp");
        put(drive, "users/ableton/Documents/A/user.vstpreset");
        put(drive, "ProgramData/A/one.vpreset");
        let old = fs::File::open(drive.join("ProgramData/A/one.vpreset")).unwrap();
        old.set_modified(std::time::UNIX_EPOCH).unwrap();
        Ok(())
    });
    let drive = bench.dir().join("prefix/drive_c");
    put(&drive, "ProgramData/A/before");
    put(&drive, "Program Files/Common Files/VST3/Before.vst3");
    std::thread::sleep(Duration::from_millis(30)); // the clock of a disk is slow
    let (done, all) = install(&bench);
    done.unwrap();
    let want = [
        "files/ProgramData/A/one.vpreset",
        "files/users/ableton/Documents/A/user.vstpreset",
        "vst3/A.vst3",
        "vst3/B.vst3/Contents/x86_64-win/B.vst3",
    ];
    assert_eq!(all, want);
    let exe = bench.t.0.join("setup.exe").display().to_string();
    let call = format!("{exe} /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- (display)");
    assert_eq!(bench.calls(), [call]);
    let mut left = HashMap::new();
    tree(&drive, "", &mut left);
    let mut plugins: Vec<_> = left.keys().filter(|n| n.contains(".vst3")).collect();
    plugins.sort();
    let want = [
        "Program Files/Common Files/VST3/Before.vst3",
        "windows/temp/C.vst3",
    ];
    assert_eq!(plugins, want);
    // the plugin looks for them there
    assert!(left.contains_key("ProgramData/A/one.vpreset"));
}

/// A synth with samples brings thousands of files. A program may have 1024 open.
#[test]
fn install_with_many_files() {
    let bench = with_installer(|drive| {
        put(drive, "Program Files/Z.vst3");
        for n in 0..1500 {
            put(drive, &format!("users/ableton/Documents/Z/{n}.flac"));
            put(drive, &format!("users/ableton/Documents/Z/{n}.VPRESET"));
        }
        Ok(())
    });
    let (soft, hard) = {
        let old = rustix::process::getrlimit(rustix::process::Resource::Nofile);
        (old.current, old.maximum)
    };
    let set = |current| {
        let new = rustix::process::Rlimit {
            current,
            maximum: hard,
        };
        rustix::process::setrlimit(rustix::process::Resource::Nofile, new).unwrap();
    };
    set(Some(1024));
    let (done, all) = install(&bench);
    set(soft);
    done.unwrap();
    let presets = all.iter().filter(|n| n.ends_with(".VPRESET")).count();
    assert_eq!((presets, all.len()), (1500, 1501), "no samples");
}

#[test]
fn leftovers() {
    let bench = with_installer(|drive| {
        put(drive, "users/ableton/Documents/New/a/one.flac");
        put(drive, "users/ableton/Documents/New/two.flac");
        put(drive, "ProgramData/Maker/new.dat");
        fs::write(drive.join("ProgramData/Maker/settings"), "changed").unwrap();
        put(drive, "windows/temp/x");
        put(drive, "users/ableton/AppData/Local/Temp/x");
        symlink("/etc", drive.join("ProgramData/link")).unwrap();
        Err(RunError::Stopped)
    });
    let (drive, host) = (bench.dir().join("prefix/drive_c"), bench.host());
    put(&drive, "ProgramData/Maker/settings");
    put(&drive, "users/ableton/Documents/Old/mine");
    put(&drive, "users/ableton/AppData/Local/before");
    let pause = || std::thread::sleep(Duration::from_millis(30)); // the clock of a disk is slow
    pause();
    let since = host.now().expect("this disk knows when a file was made");
    install(&bench).0.unwrap_err();
    host.leaves(since).unwrap();
    let names = || {
        let mut all: Vec<_> = host.left().into_iter().map(|left| left.0).collect();
        all.sort();
        all
    };
    let want = [
        r"C:\ProgramData\Maker\new.dat",
        r"C:\users\ableton\Documents\New",
    ];
    assert_eq!(names(), want);
    assert!(host.left().iter().all(|left| left.1 > 0));

    // a second one: the list grows, and nothing is in it twice
    let since = host.now().unwrap();
    put(&drive, "users/ableton/Documents/New/three.flac");
    put(&drive, "users/ableton/Documents/Second/x");
    host.leaves(since).unwrap();
    assert_eq!(names().len(), 3);

    // the user made a new one with the old name: that is not ours
    fs::remove_dir_all(drive.join("users/ableton/Documents/Second")).unwrap();
    pause();
    put(&drive, "users/ableton/Documents/Second/mine");
    host.sweep(&|| true).unwrap();
    assert_eq!(names().len(), 3, "stopped before the first");
    host.sweep(&|| false).unwrap();
    assert!(host.left().is_empty());
    let there = |name: &str| drive.join(name).exists();
    assert!(!there("users/ableton/Documents/New") && !there("ProgramData/Maker/new.dat"));
    assert!(there("users/ableton/Documents/Second/mine"));
    assert!(there("users/ableton/Documents/Old/mine"));
    assert!(there("ProgramData/Maker/settings") && there("ProgramData/link"));

    // kept: no list any more, all stays
    pause();
    let since = host.now().unwrap();
    put(&drive, "ProgramData/Third/x");
    host.leaves(since).unwrap();
    assert_eq!(names(), [r"C:\ProgramData\Third"]);
    host.keep().unwrap();
    assert!(host.left().is_empty() && there("ProgramData/Third/x"));
}

#[test]
fn install_no_links() {
    let bench = with_installer(|drive| {
        put(drive, "ProgramData/A/good.fxp");
        put(drive, "Program Files/Z.vst3");
        symlink("/etc/passwd", drive.join("ProgramData/A/link.fxp")).unwrap();
        symlink("/etc", drive.join("ProgramData/A/folder")).unwrap();
        symlink("/etc", drive.join("Program Files.vst3")).unwrap();
        Ok(())
    });
    let (done, all) = install(&bench);
    done.unwrap();
    assert_eq!(all, ["files/ProgramData/A/good.fxp", "vst3/Z.vst3"]);
    let bench = with_installer(|drive| {
        put(drive, "ProgramData/big.fxp");
        put(drive, "Program Files/Z.vst3");
        let big = fs::File::create(drive.join("ProgramData/big.fxp")).unwrap();
        big.set_len((2 << 30) + 1).unwrap(); // takes no space
        Ok(())
    });
    let (done, all) = install(&bench);
    assert!(matches!(done, Err(Trouble::Failed(e)) if e.contains("more than 2 GB")));
    assert!(all.is_empty());
}

#[test]
fn install_that_fails() {
    let asks = |text: &str| Trouble::Asks(text.into(), Vec::new());
    for (error, want) in [
        (0, asks("by itself it failed: exit status 5")),
        (1, asks(WAITS)),
        (2, Trouble::Failed("stopped".into())),
    ] {
        let bench = with_installer(move |drive| {
            put(drive, "Program Files/A.vst3");
            Err(match error {
                0 => failed("exit status 5"),
                1 => RunError::Late(Duration::ZERO),
                _ => RunError::Stopped,
            })
        });
        let (done, all) = install(&bench);
        assert_eq!(done.unwrap_err(), want);
        assert!(all.is_empty());
        // the next installer would bring it too
        let plugin = bench.dir().join("prefix/drive_c/Program Files/A.vst3");
        assert!(!plugin.exists());
    }
}

/// Live records on the same disk.
#[test]
fn install_ends_on_a_full_disk() {
    let bench = with_installer(|_| Ok(()));
    let mut bench = bench;
    bench.play = Arc::new(|_, _, stop| {
        for _ in 0..500 {
            if stop.stopped() {
                return Err(RunError::Stopped);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    });
    let (done, _) = cut::with_free(|| 1 << 30, || install(&bench));
    assert_eq!(done, Err(Trouble::Failed(FULL.into())));
}

#[test]
fn installer_with_the_user() {
    let bench = with_installer(|_| Ok(()));
    let own = Own {
        display: ":7".into(),
        key: "/key".into(),
        job: "job-1".into(),
    };
    let desktop = format!("explorer /desktop={DESKTOP},1024x768");
    let msi = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
    for (n, (data, silent, shown)) in [
        (&b"MZ another one"[..], "", ""),
        (
            msi,
            "msiexec /i FILE /qn /norestart (display)",
            "msiexec /i ",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let exe = bench.t.0.join("a.bin");
        fs::write(&exe, data).unwrap();
        let file = format!("Z:{}", exe.display()).replace('/', "\\");
        let out = bench.t.0.join(format!("out{n}"));
        fs::create_dir(&out).unwrap();
        let host = bench.host();
        let done = host.install(&exe, &out, &|| false);
        let why = if silent.is_empty() { UNKNOWN } else { NOTHING };
        assert_eq!(done, Err(Trouble::Asks(why.into(), Vec::new())));
        let want: Vec<_> = [silent.replace("FILE", &file)].into();
        assert_eq!(bench.calls(), &want[usize::from(silent.is_empty())..]);
        let done = host.show(&exe, &out, &own, &|| Wish::Go);
        assert_eq!(done, Ok(Brought::default()));
        // the server never starts on a screen that goes away
        let want = format!("{desktop} {shown}{file} (:7)");
        assert_eq!(bench.calls(), ["cmd /c ver (display)", &want]);
        let done = host.show(&exe, &out, &own, &|| Wish::Cancel);
        assert_eq!(done, Err("stopped".into()));
        bench.calls();
    }
}

#[test]
fn installer_says_what_else_it_brought() {
    let bench = with_installer(|drive| {
        put(drive, "Program Files/VSTPlugins/Foo.dll");
        let dll = drive.join("Program Files/VSTPlugins/Foo.dll");
        // over the end of a piece
        let mut data = vec![0; (256 << 10) - 5];
        data.extend(b"VSTPluginMain");
        fs::write(dll, data).unwrap();
        put(drive, "Program Files/VSTPlugins/other.dll");
        put(
            drive,
            "Program Files/Common Files/Avid/Foo.aaxplugin/a/b.dll",
        );
        Ok(())
    });
    let want = ["the AAX plugin Foo", "the VST2 plugin Foo"];
    let want = want.map(String::from).to_vec();
    assert_eq!(install(&bench).0, Err(Trouble::Asks(NOTHING.into(), want)));
}

#[test]
fn kill_leaves_others() {
    let mine = b"HOME=/data\0PUSH_HACK_JOB=job-1\0";
    for line in [
        &br"C:\users\ableton\AppData\Local\Temp\is-1.tmp\setup.tmp"[..],
        br"Z:\data\setup.exe",
        br"C:\windows\system32\msiexec.exe",
        b"C:\\windows\\syswow64\\msiexec.exe\0/i\0a.msi",
        br"C:\windows\Temp\a.exe",
    ] {
        let text = String::from_utf8_lossy(line);
        assert!(ours(line, mine, "job-1"), "{text}");
        assert!(!ours(line, b"HOME=/data\0", "job-1"), "{text}");
        assert!(!ours(line, b"PUSH_HACK_JOB=job-12\0", "job-1"), "{text}");
    }
    for line in [
        &b"/data/push-hack/windows-plugins/runtime/bin/wineserver"[..],
        br"C:\windows\system32\services.exe",
        br"C:\windows\system32\winedevice.exe",
        br"C:\windows\explorer.exe",
        b"C:\\windows\\system32\\explorer.exe\0/desktop",
        b"",
    ] {
        assert!(
            !ours(line, mine, "job-1"),
            "{}",
            String::from_utf8_lossy(line)
        );
    }
}

#[test]
fn only_wines_own_get_nice_0() {
    let mine = b"PUSH_HACK_JOB=job-1\0";
    for line in [
        &b"/data/push-hack/windows-plugins/runtime/bin/wineserver\0"[..],
        br"C:\windows\system32\services.exe",
    ] {
        assert!(shared(line, mine, "job-1") && !shared(line, mine, "job-2"));
    }
    for line in [
        &b"python3\0-I\0/data/push-hack/plugins/helper/plugin_job.py\0_try\0"[..],
        br"C:\windows\Temp\a.exe",
        br"Z:\data\setup.exe",
        b"",
    ] {
        assert!(!shared(line, mine, "job-1"));
    }
}

/// Of a drive that is not finished: also Wine's own programs, as nobody else has it.
#[test]
fn a_cut_drive_has_no_programs_left() {
    let run = |prefix: &str| {
        let mut command = std::process::Command::new("sleep");
        command.arg("60").env("WINEPREFIX", prefix).spawn().unwrap()
    };
    let t = Folder::new();
    let path = |name: &str| t.0.join(name).to_str().unwrap().to_owned();
    let (mut new, mut old) = (run(&path("prefix.new")), run(&path("prefix")));
    let wine = Wine {
        runtime: t.0.clone(),
        prefix: t.0.join("prefix.new"),
    };
    // we are its parent: it is dead, but there until we ask
    Programs {
        user: None,
        slow: 1,
    }
    .end(&wine);
    assert!(!new.wait().unwrap().success());
    assert!(old.try_wait().unwrap().is_none());
    old.kill().unwrap();
    old.wait().unwrap();
}

#[test]
fn start_removes_what_a_cut_left() {
    let bench = Bench::new();
    let host = bench.host();
    host.clean_up(); // nothing there
    go(&host).unwrap();
    for name in ["runtime.new/lib/a", "runtime.old/b", "prefix.new/drive_c/c"] {
        put(&bench.dir(), name);
    }
    symlink("/etc", bench.dir().join("prefix.new/link")).unwrap();
    host.clean_up();
    assert_eq!(bench.names(), ["prefix", "runtime"]);
    assert!(host.ready() && Path::new("/etc/passwd").exists());
    fs::remove_dir_all(bench.dir().join("prefix")).unwrap();
    assert!(!host.ready());
}

/// User ableton owns these places, and we are root.
#[test]
fn no_links_of_the_user() {
    let bench = Bench::new();
    let away = bench.t.0.join("away");
    fs::create_dir(&away).unwrap();
    symlink(&away, bench.t.0.join("home/.local")).unwrap();
    let e = go(&bench.host()).unwrap_err();
    assert!(
        e.ends_with("yabridge cannot be made: .local is a link"),
        "{e}"
    );
    assert_eq!(fs::read_dir(&away).unwrap().count(), 0);

    let bench = with_installer(|drive| {
        let away = drive.join("../../../away");
        put(&away, "ProgramData/secret");
        fs::rename(drive, drive.with_extension("old")).unwrap();
        symlink(away, drive).unwrap();
        Ok(())
    });
    let (done, all) = install(&bench);
    assert!(done.is_err() && all.is_empty(), "{all:?}");
}

/// With real processes: a shell plays Wine.
#[test]
fn a_run_ends_what_it_brought() {
    let t = Folder::new();
    fs::create_dir(t.0.join("bin")).unwrap();
    let wine = Wine {
        runtime: t.0.clone(),
        prefix: t.0.join("prefix"),
    };
    // names as Wine shows them. sleep stays in the group of its parent
    let script = r#"#!/bin/bash
(exec -a 'Z:\setup.exe' sleep 300) >/dev/null 2>&1 &
(exec -a 'C:\windows\system32\services.exe' sleep 299) >/dev/null 2>&1 &
sleep 2.3; nice; cut -d" " -f19 /proc/$!/stat; [ "$1" != wait ] || sleep 60
"#;
    fs::write(wine.program(), script).unwrap();
    fs::set_permissions(wine.program(), fs::Permissions::from_mode(0o755)).unwrap();
    // as root: a container may not read the environment of others, on the Push root can
    let programs = Programs {
        user: Some(User {
            uid: 0,
            gid: 0,
            ..ableton()
        }),
        slow: 1,
    };
    let left = || {
        let mut all = Vec::new();
        for entry in fs::read_dir("/proc").unwrap().flatten() {
            let read = |name: &str| fs::read(entry.path().join(name)).unwrap_or_default();
            let environ = String::from_utf8_lossy(&read("environ")).into_owned();
            if !environ.contains(&*t.0.to_string_lossy()) {
                continue;
            }
            let line = String::from_utf8_lossy(&read("cmdline")).replace('\0', " ");
            let stat = String::from_utf8_lossy(&read("stat")).into_owned();
            let nice = stat
                .rsplit(')')
                .next()
                .unwrap()
                .split(' ')
                .nth(17)
                .unwrap()
                .to_owned();
            if !line.is_empty() {
                all.push((entry.file_name().into_string().unwrap(), line, nice));
            }
        }
        all
    };
    let stop = Stop::default();
    for (arg, limit) in [("go", 20), ("wait", 3)] {
        let limit = Duration::from_secs(limit);
        let done = programs.run(&wine, limit, Screen::Push, &[arg.as_ref()], &stop);
        match arg {
            "go" => assert_eq!(done.unwrap(), b"19\n0\n"),
            _ => assert!(matches!(done, Err(RunError::Late(_)))),
        }
        std::thread::sleep(Duration::from_millis(100));
        let all = left();
        let services: Vec<_> = all
            .iter()
            .filter(|(_, l, _)| l.contains("services"))
            .collect();
        assert!(
            !all.iter().any(|(_, line, _)| line.contains("setup")),
            "{all:?}"
        );
        assert_eq!(services.len(), 1, "{all:?}");
        assert_eq!(services[0].2, "0"); // others need it
        for (number, _, _) in all {
            let _ = std::process::Command::new("kill")
                .args(["-9", &number])
                .status();
        }
    }
}

#[test]
fn watch_sets_limits_once() {
    let (mut watch, set) = (Watch::default(), RefCell::new(Vec::new()));
    let mut look = |live, on| {
        watch.look(live, || on, |number| set.borrow_mut().push(number));
        std::mem::take(&mut *set.borrow_mut())
    };
    assert!(look(None, true).is_empty());
    assert_eq!(look(Some(7), true), [7]);
    assert!(look(Some(7), true).is_empty());
    assert_eq!(look(Some(8), true), [8]);
    assert!(look(None, true).is_empty());
    assert_eq!(look(Some(8), true), [8]);
    assert!(look(Some(9), false).is_empty());
    assert_eq!(look(Some(9), true), [9]); // switched on while Live runs

    let limit = |current, maximum| Rlimit { current, maximum };
    assert_eq!(
        higher(limit(Some(0), Some(0)), 60),
        limit(Some(60), Some(60))
    );
    assert_eq!(higher(limit(Some(99), None), 60), limit(Some(99), None));
}

/// The real packages, in PUSH_TEST_PARTS. Needs a system with glibc 2.35, as the Push. With
/// PUSH_TEST_EXE also an installer.
#[test]
#[ignore = "needs 218 MB of packages"]
fn real_packages() {
    let home = Path::new("/data/push-hack");
    fs::create_dir_all(home.join("windows-plugins")).unwrap();
    chown("/data", Some(1000), Some(100)).unwrap();
    let parts = std::env::var("PUSH_TEST_PARTS").unwrap();
    copy_parts(Path::new(&parts), &home.join("windows-plugins/parts"));
    let part = crate::tests::part::Part::new();
    let mut host = Host::new(&part.app, home);
    host.user = Some(ableton());
    host.runner = Box::new(Programs {
        user: Some(ableton()),
        slow: 6,
    });
    let begun = std::time::Instant::now();
    let last = RefCell::new(String::new());
    let report = |step: &str, done, total| {
        if *last.borrow() != step {
            eprintln!("{:?} {step} {done} {total}", begun.elapsed());
            *last.borrow_mut() = step.into();
        }
    };
    host.turn_on(&|| false, &report).unwrap();
    eprintln!("{:?} on, {} MB", begun.elapsed(), host.bytes() >> 20);
    assert!(host.ready());
    let Ok(exe) = std::env::var("PUSH_TEST_EXE") else {
        return;
    };
    let wine = Wine {
        runtime: host.dir.join("runtime"),
        prefix: host.dir.join("prefix"),
    };
    let stop = Stop::default();
    // no X server here
    let args = [
        "reg",
        "add",
        r"HKCU\Software\Wine\Drivers",
        "/v",
        "Graphics",
        "/d",
        "null",
        "/f",
    ];
    let limit = Duration::from_secs(20);
    host.runner
        .run(&wine, limit, Screen::None, &args.map(OsStr::new), &stop)
        .unwrap();
    let out = home.join("out");
    fs::create_dir(&out).unwrap();
    let done = host.install(Path::new(&exe), &out, &|| false);
    let mut all = HashMap::new();
    tree(&out, "", &mut all);
    let mut all: Vec<_> = all.into_keys().collect();
    all.sort();
    eprintln!(
        "{:?} installed: {} files, {:?}",
        begun.elapsed(),
        all.len(),
        &all[..all.len().min(5)]
    );
    eprintln!(
        "{:?}",
        all.iter()
            .filter(|n| n.starts_with("vst3/"))
            .collect::<Vec<_>>()
    );
    done.unwrap();
}

/// Copies: a link there is no plain file.
fn copy_parts(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, to.join(path.file_name().unwrap())).unwrap();
    }
}
