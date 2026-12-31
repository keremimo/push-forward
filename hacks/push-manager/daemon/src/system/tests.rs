//! The routes, asked over the network, with made-up /proc and /sys. Real drives: the test that is ignored.

use super::*;
use crate::tests::go::{Folder, answer, get_on, hello, until};
use crate::tests::worker::{self, Worker};
use rustix::fs::{CWD, FileType, Mode, OFlags, mknodat};
use rustix::mount::{MountFlags, UnmountFlags, mount, unmount};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Not a test: a server, started by `System::new`.
#[test]
#[ignore = "the others start it"]
fn started_part() {
    worker::begin(|app| {
        let dir = app.hello.config_dir.clone();
        let at = At {
            proc: dir.join("proc"),
            sys: dir.join("sys"),
            locks: dir.join("tmp"),
            modprobe: dir.join("modprobe"),
            unmount: |drive| {
                let mut calls = fs::File::options();
                let calls = calls.append(true).create(true);
                let mut calls = calls.open(drive.with_file_name("calls"))?;
                calls.write_all(b"x")?;
                let hangs = drive.join("hangs");
                if hangs.exists() {
                    fs::write(drive.join("begun"), "").unwrap();
                }
                until_gone(&hangs);
                let _ = fs::remove_file(drive.join("begun"));
                match drive.file_name().unwrap().to_str() {
                    Some("BUSY") => Err(io::Error::from_raw_os_error(16)),
                    Some("NONE\n x") => Err(io::Error::from_raw_os_error(2)),
                    _ => fs::remove_dir(drive),
                }
            },
            disk: |root| {
                until_gone(&root.join("hangs"));
                fs::metadata(root).map(|_| [1000, 300])
            },
            script: fs::read_to_string(dir.join("script")).ok().map(|port| {
                Arc::new(Script {
                    address: ([127, 0, 0, 1], port.parse().unwrap()).into(),
                    root: dir.clone(),
                    folders: dir.clone(),
                })
            }),
        };
        if let Ok(minutes) = fs::read_to_string(dir.join("minutes")) {
            app.on_battery(|| Some((62, "Discharging")));
            let minutes = minutes.parse().unwrap();
            app.minutes_left.store(minutes, Ordering::Relaxed);
        }
        if dir.join("real").exists() {
            routes(app)
        } else {
            routes_at(app, at)
        }
    })
}

fn until_gone(path: &Path) {
    while path.exists() {
        sleep(Duration::from_millis(5));
    }
}

/// The part, and a folder with all that it sees.
struct System {
    worker: Worker,
    dir: Folder,
}

impl System {
    fn new() -> System {
        System::with(|_| (), |hello| hello)
    }

    fn with(prepare: impl Fn(&Path), change: impl Fn(String) -> String) -> System {
        let dir = Folder::new();
        for d in ["proc", "sys", "tmp", "files", "media", "a"] {
            fs::create_dir(dir.0.join(d)).unwrap();
        }
        prepare(&dir.0);
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .arg0("pm-parts")
            .args(["--exact", "system::tests::started_part"])
            .args(["--ignored", "--nocapture"]);
        let at = dir.0.to_str().unwrap();
        let hello = hello(&dir.0, false)
            .replace("\"/data\"", &format!("\"{at}/files\""))
            .replace("\"/run/media\"", &format!("\"{at}/media\""));
        let worker = Worker::start(command, &dir.0, &change(hello));
        System { worker, dir }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.0.join(path)
    }

    #[track_caller]
    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Sends one request, without waiting for the answer.
    fn ask(&self, head: &str, body: &str) -> std::net::TcpStream {
        let mut stream = self.worker.connect();
        write!(
            stream,
            "{head} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        stream
    }

    #[track_caller]
    fn json(&self, path: &str) -> Value {
        let (status, body) = self.worker.get(path);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    #[track_caller]
    fn usbhid(&self, body: &str) -> (u16, String) {
        answer(&mut self.ask("POST /api/input/usbhid", body))
    }

    fn modprobe(&self, script: &str) {
        self.write("new", format!("#!/bin/sh\n{script}\n"));
        fs::set_permissions(self.at("new"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(self.at("new"), self.at("modprobe")).unwrap();
    }

    /// A program, with this processor time (half of it in the system).
    fn program(&self, pid: u32, command: &str, comm: &str, ticks: u32) {
        self.write(&format!("proc/{pid}/cmdline"), command);
        let (user, system) = (ticks - ticks / 2, ticks / 2);
        let stat = format!("{pid} ({comm}) S 1 1 1 0 -1 4194304 9 9 9 9 {user} {system} 7 7 20 0");
        self.write(&format!("proc/{pid}/stat"), stat);
    }

    fn hack(&self, id: &str, text: &str) {
        self.write(&format!("files/push-hack/hacks/{id}/hack.json"), text);
    }

    /// A new pipe as /proc/stat.
    fn pipe(&self) {
        let new = self.at("pipe");
        mknodat(CWD, &new, FileType::Fifo, Mode::from(0o600), 0).unwrap();
        fs::rename(new, self.at("proc/stat")).unwrap();
    }

    /// Opened once the part has it open too.
    #[track_caller]
    fn read_by_the_part(&self) -> fs::File {
        let mut open = fs::File::options();
        open.write(true)
            .custom_flags(OFlags::NONBLOCK.bits() as i32);
        let file = std::cell::OnceCell::new(); // kept: its one read waits for a text
        until("/proc/stat is read", || {
            open.open(self.at("proc/stat"))
                .is_ok_and(|f| file.set(f).is_ok())
        });
        file.into_inner().unwrap()
    }

    /// /api/stats. `cpu` is the first line of /proc/stat, for each of the two looks. `between` runs
    /// after all of the first look and before the second one has read anything of a process.
    #[track_caller]
    fn stats(&self, cpu: [&str; 2], between: impl FnOnce()) -> Value {
        let rest = "\ncpu0 9 9 9 9 9 9 9 9\nintr 5\n";
        self.pipe();
        let mut stream = self.ask("GET /api/stats", "");
        let first = self.read_by_the_part();
        self.pipe();
        // no reader for a moment: its open was interrupted. happens on an emulated processor
        let say = |to: fs::File, line: &str| {
            let text = format!("{line}{rest}");
            until("a reader", || (&to).write_all(text.as_bytes()).is_ok())
        };
        say(first, cpu[0]);
        let second = self.read_by_the_part();
        between();
        say(second, cpu[1]);
        let (status, body) = answer(&mut stream);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }
}

/// 1,000 ticks, 250 of them at work.
const LOOKS: [&str; 2] = [
    "cpu  100 0 100 1000 50 5 5 0 0 0",
    "cpu  200 50 150 1700 100 35 25 9 9 9",
];

#[test]
fn stats_of_programs() {
    let s = System::new();
    let ours = s.worker.child.id();
    s.hack(
        "push-manager",
        r#"{"name": "Push Manager", "binary": "push-manager"}"#,
    );
    s.hack("b", r#"{"binary": "hack-b"}"#);
    s.hack("B2", r#"{"NAME": "Capital", "Binary": "hack-g"}"#);
    s.hack("none", r#"{"name": "No program"}"#);
    s.hack("bad", "{broken");
    s.hack("wrong", r#"{"name": 5, "binary": "hack-w"}"#);
    s.hack("off", r#"{"name": "Not running", "binary": "hack-off"}"#);
    s.hack("ends", r#"{"name": "Ends", "binary": "hack-ends"}"#);
    s.hack("z", r#"{"name": "hack-b", "binary": "hack-z"}"#); // same label: same program
    fs::create_dir(s.at("files/push-hack/hacks/empty")).unwrap();

    s.program(
        std::process::id(),
        "/x/push-manager\0-config\0x",
        "push-manager",
        10,
    );
    s.program(ours, "pm-parts\0", "pm-parts", 1000);
    s.program(30, "/opt/push3/Ableton\0Index\0", "x y) S 1 2 (z", 10);
    s.program(9, "hack-b", "b", 10);
    s.program(10, "hack-b", "b", 10); // before 9: order of the names, as Go
    s.program(11, &("x".repeat(20_000) + "hack-g"), "g", 50); // is found all the same
    s.program(12, "hack-ends", "e", 10);
    s.program(13, "hack-w", "w", 10);
    s.program(14, "", "kworker/0:1", 10);
    s.write(
        "proc/meminfo",
        "MemTotal: 1000 kB\nMemFree: 1 kB\nMemAvailable:  400 kB\nHugePages_Total: 0\n",
    );
    s.write("proc/uptime", "1234.56 99.0\n");

    let got = s.stats(LOOKS, || {
        s.program(std::process::id(), "", "push-manager", 20);
        s.program(ours, "", "pm-parts", 1005);
        s.program(30, "", "x y) S 1 2 (z", 110);
        s.program(9, "", "b", 910);
        s.program(10, "", "b", 11);
        s.program(11, "", "g", 40); // less: another program has the number now
        fs::remove_dir_all(s.at("proc/12")).unwrap();
    });
    let want = json!([
        {"name": "Ableton Index", "cpu": 10.0},
        {"name": "hack-b", "cpu": 0.1},
        {"name": "Push Manager", "cpu": 1.5}, // both programs
        {"name": "hack-b", "cpu": 0.1},
    ]);
    assert_eq!(got["top_procs"], want);
    assert_eq!(got["cpu_percent"], json!(25.0));
    assert_eq!(
        got["memory"],
        json!({"total": 1_024_000, "used": 614_400, "free": 409_600})
    );
    assert_eq!(
        got["disk"],
        json!({"total": 1000, "used": 700, "free": 300})
    );
    assert_eq!(got["uptime_seconds"], json!(1234.56));
    let names: Vec<_> = got.as_object().unwrap().keys().collect();
    let all = [
        "cpu_percent",
        "top_procs",
        "memory",
        "disk",
        "ip_addresses",
        "uptime_seconds",
    ];
    assert_eq!(names, all);
}

/// Go does not look at the value of a number that it does not need.
#[test]
fn a_huge_number_spoils_no_file() {
    let s = System::new();
    let huge = format!(
        r#""a": [1e999, -1.5E+4000, {}, 12.5], "b": "1e999 \\\" 123""#,
        "9".repeat(400)
    );
    s.hack(
        "a",
        &format!(r#"{{{huge}, "name": "Hack 1234", "binary": "hack-1234"}}"#),
    );
    s.hack(
        "b",
        r#"{"a": 01e999, "name": "Bad", "binary": "hack-1234"}"#,
    );
    s.hack("c", r#"{"name": 1e999, "binary": "hack-1234"}"#);
    s.program(20, "/x/hack-1234", "h", 10);
    s.write(
        "files/.config/Ableton/Live 12.0/PushPreferences.json",
        format!(r#"{{{huge}, "hotspot_password": "a\"98765"}}"#),
    );
    let got = s.stats(LOOKS, || ());
    assert_eq!(got["top_procs"], json!([{"name": "Hack 1234", "cpu": 0.0}]));
    assert_eq!(got["hotspot_password"], "a\"98765");
}

#[test]
fn stats_with_nothing_to_read() {
    let s = System::with(|_| (), |hello| hello.replace("/a\"", "/none\""));
    let got = s.json("/api/stats");
    let names: Vec<_> = got.as_object().unwrap().keys().collect();
    assert_eq!(names, ["cpu_percent", "ip_addresses", "uptime_seconds"]);
    assert_eq!(
        (&got["cpu_percent"], &got["uptime_seconds"]),
        (&json!(0.0), &json!(0.0))
    );
}

// the kernel can take waiting time back
#[test]
fn the_processor_time_can_go_back() {
    let s = System::new();
    s.write(
        "proc/meminfo",
        "MemTotal: 5368709120 kB\nMemAvailable: 1 kB\n",
    ); // 5 TB
    for (second, want) in [
        ("cpu  200 0 100 1100 40 5 5", 52.6), // 190 in all, 100 idle, 10 back: 100 of 190
        ("cpu  300 0 100 950 50 5 5", 100.0), // 150 in all, 50 back: more than all
        ("cpu  100 0 100 1000 50 5 5", 0.0),
        ("cpu  100 0 100 900 50 5 5", 0.0),
        ("cpu  100 0", 0.0),
    ] {
        let got = s.stats([LOOKS[0], second], || ());
        assert_eq!(got["cpu_percent"], json!(want), "{second}");
        assert_eq!(got["memory"]["total"], json!(5_u64 << 40));
    }
}

/// The hottest sensor of the processor. Others in the folder are of the Wi-Fi and the board.
#[test]
fn temperature() {
    let s = System::new();
    let sensor = |chip: u8, file: &str, text: &str| {
        s.write(&format!("sys/class/hwmon/hwmon{chip}/{file}"), text);
        s.json("/api/stats")["temperature"].clone()
    };
    assert_eq!(sensor(0, "name", "acpitz\n"), Value::Null);
    assert_eq!(sensor(0, "temp1_input", "99000\n"), Value::Null);
    assert_eq!(sensor(1, "name", "coretemp\n"), Value::Null);
    assert_eq!(sensor(1, "temp1_input", "broken\n"), Value::Null);
    assert_eq!(sensor(1, "temp2_input", "46000\n"), 46);
    assert_eq!(sensor(1, "temp3_input", "54600\n"), 55);
    assert_eq!(sensor(1, "temp3_max", "100000\n"), 55);
}

#[test]
fn hotspot_password() {
    let s = System::new();
    let prefs = |version: &str, text: &str| {
        s.write(
            &format!("files/.config/Ableton/{version}/PushPreferences.json"),
            text,
        );
        s.json("/api/stats")["hotspot_password"].clone()
    };
    assert_eq!(
        prefs("Other 1", r#"{"hotspot_password": "no"}"#),
        Value::Null
    );
    assert_eq!(prefs("Live 11.0", "{broken"), Value::Null);
    assert_eq!(
        prefs("Live 11.1", r#"{"hotspot_password": ""}"#),
        Value::Null
    );
    assert_eq!(
        prefs("Live 11.2", r#"{"hotspot_password": 5}"#),
        Value::Null
    );
    assert_eq!(
        prefs(
            "Live 12.0",
            r#"{"hotspot_password": "pass \"word\" \u00e4", "x": 1}"#
        ),
        "pass \"word\" ä"
    );
    assert_eq!(
        prefs("Live 11.3", r#"{"HOTSPOT_password": "capital"}"#),
        "capital"
    );
    assert!(!s.worker.log().contains("capital") && !s.worker.log().contains("word"));
}

#[test]
fn many_stats_at_once_hold_no_threads() {
    let s = System::new();
    let start = Instant::now();
    let mut all: Vec<_> = (0..400).map(|_| s.ask("GET /api/stats", "")).collect();
    for stream in &mut all {
        assert_eq!(answer(stream).0, 200);
    }
    let took = start.elapsed();
    println!("{took:?}");
    let threads = Duration::from_millis(250) * (400 / 24); // if each held one of `work`
    assert!(
        took >= Duration::from_millis(250) && took < threads,
        "{took:?}"
    );
}

#[test]
fn addresses_of_this_computer() {
    let s = System::new();
    let said = Command::new("hostname").arg("-I").output().unwrap().stdout;
    let said = String::from_utf8(said).unwrap();
    let want: Vec<_> = said
        .split_whitespace()
        .filter(|ip| !ip.contains(':'))
        .collect();
    let got = s.json("/api/stats")["ip_addresses"].clone();
    println!("{got}");
    if want.is_empty() {
        return assert_eq!(got, Value::Null);
    }
    let got: Vec<_> = got
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().split_once(": ").unwrap())
        .collect();
    assert_eq!(got.iter().map(|(_, ip)| *ip).collect::<Vec<_>>(), want);
    for (name, _) in got {
        assert!(Path::new("/sys/class/net").join(name).exists(), "{name}");
    }
}

#[test]
fn a_disk_that_hangs_stops_only_stats() {
    let s = System::new();
    s.write("a/hangs", "");
    let done = answers(&s, 30, "GET /api/stats");
    let busy: Vec<_> = done.iter().take(30 - PLACES).collect();
    assert_eq!(busy, [503; 30 - PLACES]);
    others_answer(&s);
    fs::remove_file(s.at("a/hangs")).unwrap();
    assert_eq!(done.iter().collect::<Vec<_>>(), [200; PLACES]);
    assert_eq!(s.worker.get("/api/stats").0, 200);
}

// a process that is stuck can hold its command line, and a hack.json can be a pipe
#[test]
fn a_first_look_that_hangs_stops_only_stats() {
    for file in [
        "proc/stat",
        "proc/5/cmdline",
        "files/push-hack/hacks/x/hack.json",
    ] {
        let s = System::new();
        s.write(file, "");
        fs::remove_file(s.at(file)).unwrap();
        mknodat(CWD, s.at(file), FileType::Fifo, Mode::from(0o600), 0).unwrap();
        let done = answers(&s, 30, "GET /api/stats");
        let busy: Vec<_> = done.iter().take(30 - PLACES).collect();
        assert_eq!(busy, [503; 30 - PLACES], "{file}");
        others_answer(&s);
        s.write("media/GOOD/x", "");
        fs::remove_file(s.at("media/GOOD/x")).unwrap();
        let good = format!("/api/unmount?path={}", s.at("media/GOOD").display());
        assert_eq!(s.worker.get(&good).0, 200, "{file}");
        fs::rename(s.at(file), s.at("pipe")).unwrap(); // later looks find nothing
        let mut open = fs::File::options();
        open.write(true)
            .custom_flags(OFlags::NONBLOCK.bits() as i32);
        let mut last = Vec::new();
        let start = Instant::now();
        while last.len() < PLACES {
            let _ = open.open(s.at("pipe")); // and at once closed: its readers see the end
            last.extend(done.try_iter());
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{file}: {last:?}"
            );
            sleep(Duration::from_millis(5));
        }
        assert_eq!(last, [200; PLACES], "{file}");
    }
}

/// Asks so often at once. The states, as they come.
fn answers(s: &System, n: usize, head: &str) -> Receiver<u16> {
    let (say, said) = channel();
    for _ in 0..n {
        let (mut stream, say) = (s.ask(head, ""), say.clone());
        thread::spawn(move || say.send(answer(&mut stream).0));
    }
    said
}

#[track_caller]
fn others_answer(s: &System) {
    let start = Instant::now();
    for path in ["/api/status", "/api/roots", "/api/input/usbhid/status"] {
        assert_eq!(s.worker.get(path).0, 200, "{path}");
    }
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn roots() {
    let s = System::with(
        |_| (),
        |hello| {
            let at = hello.find("\"media\":").unwrap();
            let hello = format!("{}\"media\":\"/\"}}}}", &hello[..at]);
            hello.replace("\"roots\":[", "\"roots\":[\"/\",") // its drives: /proc and others
        },
    );
    let got = s.json("/api/roots");
    let list = got.as_array().unwrap();
    let find = |path: &str| list.iter().find(|r| r["path"] == path).cloned();
    assert_eq!(
        find("/proc"),
        Some(json!({"path": "/proc", "name": "proc", "exists": true, "removable": true}))
    );
    assert_eq!(find("/etc"), None);
    let (a, b) = (
        s.at("a").display().to_string(),
        s.at("b").display().to_string(),
    );
    assert_eq!(
        list[list.len() - 2],
        json!({"path": a, "name": "a", "exists": true})
    );
    assert_eq!(
        list[list.len() - 1],
        json!({"path": b, "name": "b", "exists": false})
    );
    let names: Vec<_> = list[..list.len() - 2]
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert!(names.is_sorted(), "{names:?}");
    let more = s.json("/api/roots?advanced=1&advanced=2");
    let files = s.at("files").display().to_string();
    assert_eq!(
        more[list.len()],
        json!({"path": files, "name": "data (read-only)", "exists": true})
    );
    for no in [
        "advanced=2&advanced=1",
        "advanced=%311%",
        "advanced=1;x",
        "advanced",
        "Advanced=1",
    ] {
        assert_eq!(s.json(&format!("/api/roots?{no}")), got, "{no}");
    }
    assert_eq!(s.json("/api/roots?x=%&%61dvanced=%31"), more);
}

#[test]
fn no_roots_is_an_empty_list() {
    let s = System::with(
        |_| (),
        |hello| {
            let (from, to) = (hello.find('[').unwrap(), hello.find(']').unwrap());
            format!("{}null{}", &hello[..from], &hello[to + 1..])
        },
    );
    assert_eq!(s.worker.get("/api/roots"), (200, "[]\n".into()));
    let head = s.ask("GET /api/roots HTTP/1.1\r\nConnection: close\r\nX:", "");
    let all = std::io::read_to_string(head).unwrap().to_lowercase();
    assert!(
        all.contains("content-type: application/json\r\n") && !all.contains("access-control"),
        "{all}"
    );
}

#[test]
fn unmount_only_drives() {
    let s = System::new();
    let media = s.at("media").display().to_string();
    let only = (403, "only /run/media/* paths allowed\n".to_string());
    let off = |path: &str| s.worker.get(&format!("/api/unmount?path={path}"));
    for no in ["", ".", "/", "/data", "STICK", "%00"] {
        assert_eq!(off(no), only, "{no}");
    }
    for no in ["", "/", "/..", "/a/b", "2/x", "/x/..", "/../x"] {
        assert_eq!(off(&format!("{media}{no}")), only, "{no}");
    }
    assert_eq!(s.worker.get("/api/unmount"), only);
    for (asked, name) in [
        ("/STICK", "STICK"),
        ("//x/.././My+drive%20%C3%A4/", "My drive ä"),
        ("/..x", "..x"),
    ] {
        fs::create_dir(s.at("media").join(name)).unwrap();
        s.write(&format!("tmp/.automount-{name}"), "");
        s.write("tmp/.automount-other", "");
        let (status, body) = off(&format!("{media}{asked}"));
        assert_eq!(status, 200, "{body}");
        let got: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(got, json!({"unmounted": format!("{media}/{name}")}));
        assert!(!s.at(&format!("tmp/.automount-{name}")).exists());
        assert!(s.at("tmp/.automount-other").exists());
    }
    s.write("tmp/.automount-BUSY", "");
    assert_eq!(
        off(&format!("{media}/BUSY")),
        (500, "BUSY: device or resource busy\n".into())
    );
    assert!(s.at("tmp/.automount-BUSY").exists(), "still mounted");
    assert_eq!(
        off(&format!("{media}/NONE%0A%20x")),
        (500, "NONE  x: No such file or directory\n".into())
    );
}

#[test]
fn a_drive_that_hangs_stops_nothing_else() {
    let s = System::new();
    s.write("media/HANGS/hangs", "");
    fs::create_dir(s.at("media/GOOD")).unwrap();
    let media = s.at("media").display().to_string();
    let done = answers(&s, 30, &format!("POST /api/unmount?path={media}/HANGS"));
    until("begun", || s.at("media/HANGS/begun").exists());
    let start = Instant::now();
    assert_eq!(
        s.worker.get(&format!("/api/unmount?path={media}/GOOD")).0,
        200
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(done.iter().take(29).collect::<Vec<_>>(), [503; 29]); // one runs
    others_answer(&s);
    assert_eq!(s.worker.get("/api/stats").0, 200);
    fs::remove_file(s.at("media/HANGS/hangs")).unwrap();
    assert_eq!(done.iter().collect::<Vec<_>>(), [200]);
    let again = s.worker.get(&format!("/api/unmount?path={media}/HANGS"));
    assert_eq!(again, (500, "HANGS: No such file or directory\n".into()));
}

/// Asks and goes away, when the part has it.
fn ask_and_leave(s: &System, head: &str, body: &str) {
    let _stream = s.ask(head, body);
    assert_eq!(s.worker.get("/api/status").0, 200);
    sleep(Duration::from_millis(100));
}

#[test]
fn a_gone_client_does_not_stop_a_waiting_unmount() {
    let s = System::new();
    s.write("media/HANGS/hangs", "");
    let head = format!("POST /api/unmount?path={}/HANGS", s.at("media").display());
    let mut first = s.ask(&head, "");
    until("begun", || s.at("media/HANGS/begun").exists());
    ask_and_leave(&s, &head, "");
    let calls = || fs::read_to_string(s.at("media/calls")).unwrap();
    assert_eq!(calls(), "x");
    fs::remove_file(s.at("media/HANGS/hangs")).unwrap();
    assert_eq!(answer(&mut first).0, 200);
    until("the second one", || calls() == "xx");
}

#[test]
fn a_gone_client_does_not_stop_a_waiting_modprobe() {
    let s = System::new();
    s.modprobe(r#"echo "$*" >>$(dirname "$0")/said; [ "$1" = -r ] || exec sleep 1000"#);
    let head = "POST /api/input/usbhid";
    ask_and_leave(&s, head, ON);
    ask_and_leave(&s, head, ON);
    ask_and_leave(&s, head, r#"{"enabled": false}"#); // waits longer than PLACE_WAIT
    let said = || fs::read_to_string(s.at("said")).unwrap_or_default();
    until("all three", || said() == "usbhid\nusbhid\n-r usbhid\n");
}

#[test]
fn a_waiting_change_does_not_hold_up_the_end() {
    let mut s = System::new();
    s.modprobe(&format!("echo \"$*\" >>$(dirname $0)/said; {HANGS}"));
    let _held = s.ask("POST /api/input/usbhid", ON);
    until("begun", || s.at("pid2").exists());
    ask_and_leave(&s, "POST /api/input/usbhid", r#"{"enabled": false}"#);
    s.worker.end();
    s.worker.want_end(Duration::from_secs(1));
    s.want_ended();
    sleep(Duration::from_millis(200));
    assert_eq!(fs::read_to_string(s.at("said")).unwrap(), "usbhid\n");
}

#[test]
fn a_gone_client_does_not_stop_an_unmount() {
    let s = System::new();
    s.write("media/HANGS/hangs", "");
    s.write("tmp/.automount-HANGS", "");
    let media = s.at("media").display().to_string();
    let stream = s.ask(&format!("POST /api/unmount?path={media}/HANGS"), "");
    until("begun", || s.at("media/HANGS/begun").exists());
    drop(stream);
    sleep(Duration::from_millis(100));
    fs::remove_file(s.at("media/HANGS/hangs")).unwrap();
    until("off", || {
        !s.at("media/HANGS").exists() && !s.at("tmp/.automount-HANGS").exists()
    });
}

#[test]
fn usbhid() {
    let s = System::new();
    let state = |on: bool| (200, format!("{{\n  \"enabled\": {on}\n}}\n"));
    assert_eq!(
        s.worker.get("/api/input/usbhid"),
        (405, "POST required\n".into())
    );
    s.modprobe(r#"d=$(dirname "$0"); echo "$*" >>$d/said
        case "$*" in "-r usbhid") rm -r $d/sys/module/usbhid ;; usbhid) mkdir -p $d/sys/module/usbhid ;; *) exit 9 ;; esac"#);
    let bad = (400, "bad JSON\n".to_string());
    let long = format!("{{\"enabled\": true, \"x\": \"{}\"}}", "x".repeat(64 << 10));
    for body in [
        "",
        "{",
        "[]",
        "true",
        r#"{"enabled": 1}"#,
        r#"{"enabled": "true"}"#,
        r#"{"enabled": true} x"#,
        r#"{"Enabled": true}"#,
        &long,
    ] {
        assert_eq!(s.usbhid(body), bad, "{body:.40}");
    }
    assert!(!s.at("said").exists());
    assert_eq!(s.worker.get("/api/input/usbhid/status"), state(false));
    assert_eq!(s.usbhid(r#"{"x": {}, "enabled": true}"#), state(true));
    assert_eq!(s.worker.get("/api/input/usbhid/status"), state(true));
    assert_eq!(s.usbhid(r#"{"enabled": false}"#), state(false));
    assert_eq!(
        fs::read_to_string(s.at("said")).unwrap(),
        "usbhid\n-r usbhid\n"
    );
    s.modprobe("exit 0"); // says yes, does nothing. no key is false, as in Go
    for body in ["{}", "null", r#"{"enabled": null}"#, r#"{"enabled": true}"#] {
        assert_eq!(s.usbhid(body), state(false), "{body}");
    }
}

#[test]
fn modprobe_that_fails() {
    let s = System::new();
    let on = || s.usbhid(r#"{"enabled": true}"#);
    assert_eq!(on(), (500, "modprobe: No such file or directory\n".into()));
    s.modprobe("echo out; echo 'modprobe: in use.' >&2; echo more; exit 1");
    assert_eq!(
        on(),
        (
            500,
            "out\nmodprobe: in use.\nmore\nmodprobe: exit status: 1\n".into()
        )
    );
    s.modprobe("kill -9 $$");
    assert_eq!(on(), (500, "modprobe: signal: 9 (SIGKILL)\n".into()));
    s.modprobe("head -c 120000 /dev/zero | tr '\\0' x; exit 3");
    let (status, text) = on();
    assert!(
        status == 500 && text.len() < 70_000 && text.ends_with("modprobe: exit status: 3\n"),
        "{status} {}",
        text.len()
    );
}

#[test]
fn modprobe_gets_nothing_of_ours() {
    let s = System::new();
    let _more = s.worker.connect();
    s.modprobe("env | grep -v '^PWD=\\|^_=\\|^SHLVL='; ls -l /proc/self/fd >&2; exit 1");
    let (_, text) = s.usbhid(r#"{"enabled": true}"#);
    let mut env: Vec<_> = text
        .lines()
        .take_while(|l| !l.starts_with("total"))
        .collect();
    env.sort();
    assert!(env.len() == 2 && env[0] == "PATH=/usr/bin:/bin", "{text}"); // TMPDIR: of worker.rs
    assert!(text.contains(" 0 -> /dev/null\n"), "{text}");
    assert_eq!(text.matches("-> pipe:").count(), 2, "{text}");
    for ours in ["socket:", "anon_inode", "files-tmp", "log", "memfd"] {
        assert!(!text.contains(ours), "{text}"); // an emulated processor adds files of its own
    }
}

#[test]
fn modprobe_that_hangs_is_stopped() {
    let s = System::new();
    let limit = "modprobe: stopped after 3 s\n";
    s.modprobe(HANGS);
    let mut held = s.ask("POST /api/input/usbhid", ON);
    until("begun", || s.at("pid2").exists());
    others_answer(&s);
    assert_eq!(answer(&mut held), (500, format!("begun\n{limit}")));
    s.want_ended();
    until("reaped", || !s.process("pid").exists());
    assert!(
        s.worker
            .log()
            .contains("parts: modprobe usbhid: stopped after 3 s\n")
    );
    s.modprobe("exec yes"); // never stops talking
    let (status, text) = s.usbhid(ON);
    assert!(status == 500 && text.ends_with(limit));
    s.modprobe("exec >/dev/null 2>&1; sleep 1000"); // closes its output
    assert_eq!(s.usbhid(ON), (500, limit.into()));
    s.modprobe("exit 0");
    assert_eq!(s.usbhid(ON).0, 200);
}

const ON: &str = r#"{"enabled": true}"#;
/// It and its child do not care for TERM.
const HANGS: &str = "trap '' TERM; cd $(dirname $0); echo begun; sleep 1000 & echo $$ >pid; echo $! >new2; mv new2 pid2; wait";

impl System {
    /// Of a process of HANGS.
    fn process(&self, file: &str) -> PathBuf {
        let pid = fs::read_to_string(self.at(file)).unwrap();
        Path::new("/proc").join(pid.trim())
    }

    /// modprobe and its child. The entry in /proc can stay until init looks.
    #[track_caller]
    fn want_ended(&self) {
        let all = ["pid", "pid2"].map(|file| self.process(file).join("exe"));
        until("ended", || !all.iter().any(|exe| exe.exists()));
    }
}

#[test]
fn modprobe_ends_with_us() {
    let mut s = System::new();
    s.modprobe(HANGS);
    let _held = s.ask("POST /api/input/usbhid", ON);
    until("begun", || s.at("pid2").exists());
    s.worker.end();
    s.worker.want_end(Duration::from_secs(1));
    let start = Instant::now();
    s.want_ended();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "only by the limit"
    );
}

// what it leaves running can keep its output open
#[test]
fn only_modprobe_itself_counts() {
    let s = System::new();
    let start = Instant::now();
    s.modprobe("sleep 30 & echo $! >$(dirname $0)/pid2; exit 0");
    assert_eq!(s.usbhid(ON).0, 200);
    sleep(Duration::from_millis(100));
    assert!(
        s.process("pid2").join("exe").exists(),
        "what it leaves running lives on"
    );
    s.modprobe("sleep 30 & echo out; exit 1");
    assert_eq!(
        s.usbhid(ON),
        (500, "out\nmodprobe: exit status: 1\n".into())
    );
    s.modprobe("yes & sleep 0.1; exit 1");
    assert_eq!(s.usbhid(ON).0, 500);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn the_last_wish_for_usbhid_counts() {
    let s = System::new();
    s.modprobe(
        r#"d=$(dirname "$0"); echo "$*" >>$d/said
        case "$*" in usbhid) sleep 0.3; mkdir -p $d/sys/module/usbhid ;; *) rm -r $d/sys/module/usbhid ;; esac"#,
    );
    let mut all = Vec::new();
    for on in [true, false, true, false] {
        all.push((
            s.ask("POST /api/input/usbhid", &format!(r#"{{"enabled": {on}}}"#)),
            on,
        ));
        sleep(Duration::from_millis(50));
    }
    for (mut stream, on) in all {
        let state = format!("{{\n  \"enabled\": {on}\n}}\n");
        assert_eq!(answer(&mut stream), (200, state));
    }
    let said = fs::read_to_string(s.at("said")).unwrap();
    assert_eq!(said, "usbhid\n-r usbhid\n".repeat(2));
    assert!(!s.at("sys/module/usbhid").exists());
}

/// `make test-rust` runs it in a container that may mount.
#[test]
#[ignore = "mounts: only in a container that may"]
fn real_drives() {
    let s = System::with(
        |dir| fs::write(dir.join("real"), "").unwrap(),
        |hello| hello.replace("/b\"", "/media\""),
    );
    let media = s.at("media");
    let disk = |name: &str| {
        let at = media.join(name);
        fs::create_dir_all(&at).unwrap();
        mount("t", &at, "tmpfs", MountFlags::empty(), None).unwrap();
        at
    };
    let stick = disk("STICK");
    let swap = disk("swap1");
    let other = s.at("other");
    fs::create_dir(&other).unwrap();
    mount("t", &other, "tmpfs", MountFlags::empty(), None).unwrap();
    symlink(&other, media.join("LINK")).unwrap();
    fs::create_dir(media.join("not mounted")).unwrap();
    let list = s.json("/api/roots");
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2, "{list:?}");
    assert_eq!(
        list[1],
        json!({"path": stick, "name": "STICK", "exists": true, "removable": true})
    );
    let off = |name: &str| {
        s.worker
            .get(&format!("/api/unmount?path={}/{name}", media.display()))
    };
    assert_eq!(off("LINK"), (500, "LINK: Invalid argument\n".into()));
    assert!(
        fs::metadata(&other).unwrap().permissions().mode() & 0o1000 != 0,
        "unmounted through a link"
    );
    let open = fs::File::create(stick.join("song")).unwrap();
    assert_eq!(
        off("STICK"),
        (500, "STICK: device or resource busy\n".into())
    );
    drop(open);
    let lock = Path::new("/tmp/.automount-STICK");
    fs::write(lock, "").unwrap();
    assert_eq!(off("STICK").0, 200);
    assert!(!lock.exists());
    assert_eq!(off("STICK"), (500, "STICK: Invalid argument\n".into()));
    for at in [swap, other] {
        unmount(&at, UnmountFlags::empty()).unwrap();
    }
}

#[test]
fn real_places() {
    let s = System::with(
        |dir| fs::write(dir.join("real"), "").unwrap(),
        |hello| hello,
    );
    let got = s.json("/api/stats");
    println!("{got:#}");
    let total = |what: &str| got[what]["total"].as_u64().unwrap();
    assert!(total("memory") > 100 << 20 && total("disk") > 1 << 20);
    assert_eq!(
        got["disk"]["used"].as_u64().unwrap() + got["disk"]["free"].as_u64().unwrap(),
        total("disk")
    );
    let root = s.at("a").display().to_string();
    let said = Command::new("stat")
        .args(["-f", "-c", "%a %S", &root])
        .output();
    let said = String::from_utf8(said.unwrap().stdout).unwrap();
    let (blocks, size) = said.trim().split_once(' ').unwrap();
    let free = blocks.parse::<u64>().unwrap() * size.parse::<u64>().unwrap();
    let near = got["disk"]["free"].as_u64().unwrap().abs_diff(free);
    assert!(near < 1 << 30, "not what others may use: {near}"); // somebody else writes too
    assert!(got["uptime_seconds"].as_f64().unwrap() > 1.0);
    let mut one = s.worker.connect();
    for _ in 0..2 {
        assert_eq!(get_on(&mut one, "/api/stats").0, 200); // the connection lives on
    }
}

/// Live's script with this answer. "": it takes the question and says nothing.
fn live(answer: &'static str) -> String {
    let all = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = all.local_addr().unwrap().port().to_string();
    std::thread::spawn(move || {
        for to in all.incoming() {
            let mut to = to.unwrap();
            let mut line = String::new();
            BufReader::new(&to).read_line(&mut line).unwrap();
            assert!(line.contains(r#""ns":"usage""#), "{line}");
            if answer.is_empty() {
                sleep(Duration::from_secs(20));
            }
            writeln!(to, "{answer}").unwrap();
        }
    });
    port
}

#[test]
fn stats_say_how_full_live_is() {
    let port = live(
        r#"{"id":1,"ok":true,"data":{"average":16.5,"peak":20.4,"tracks":[
        {"ref":1,"name":"Lead","impact":0.316},{"ref":"master","name":"Main","impact":0.02},
        {"ref":2,"name":"Quiet","impact":0.008}]}}"#
            .replace('\n', "")
            .leak(),
    );
    let s = System::with(|dir| fs::write(dir.join("script"), &port).unwrap(), |h| h);
    assert_eq!(
        s.json("/api/stats")["live"],
        json!({"average": 16.5, "peak": 20.4, "heaviest": ["Lead", "Main"]})
    );
}

/// An old script, and a Live that loads a Set: all the rest comes, and soon.
#[test]
fn stats_without_the_load() {
    for answer in [
        r#"{"id":1,"ok":false,"error":"unknown_ns"}"#,
        r#"{"ok":true,"data":{}}"#,
        "",
    ] {
        let port = live(answer);
        let s = System::with(|dir| fs::write(dir.join("script"), &port).unwrap(), |h| h);
        let start = Instant::now();
        let got = s.json("/api/stats");
        assert!(
            got["live"].is_null() && got["cpu_percent"].is_number(),
            "{got}"
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn stats_say_how_long_the_battery_lasts() {
    let battery = |minutes: &str| {
        let s = System::with(
            |dir| fs::write(dir.join("minutes"), minutes).unwrap(),
            |h| h,
        );
        s.json("/api/stats")["battery"].clone()
    };
    let mut want = json!({"percent": 62, "status": "Discharging"});
    assert_eq!(battery("0"), want);
    want["minutes_left"] = 75.into();
    assert_eq!(battery("75"), want);
}
