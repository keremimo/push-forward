//! The routes, asked as Go asks them. This program starts itself as the Rust part, see src/tests.rs.

mod fuse;

use super::*;
use crate::tests::go::{Folder as Temp, Go, until};
use std::fs::{self, File, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Not a test: the Rust part, started by `Push::new`.
#[test]
#[ignore = "the others start it"]
fn files_part() {
    let e = crate::web::run(&["files"], |app| {
        let top = app.hello.config_dir.parent().unwrap().to_owned();
        if top.join("on-sync").exists() {
            let steps = steps::tests::with_script(app.tmp(), top);
            return routes_with(app, steps);
        }
        if top.join("all-routes").exists() {
            let more =
                crate::system::routes(app.clone()).merge(crate::picture::routes(app.clone()));
            return routes(app).merge(more);
        }
        routes(app)
    });
    crate::log::line(&format!("ends: {e}"));
    std::process::exit(1);
}

/// Roots data/music, other, media, as Go's `hello` says it.
struct Push {
    go: Go,
    top: Temp,
}

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
    /// The connection broke in the body.
    broken: bool,
}

impl Answer {
    #[track_caller]
    fn want(&self, status: u16, body: &str) {
        let got = String::from_utf8_lossy(&self.body);
        assert_eq!((self.status, got.trim_end()), (status, body));
    }
}

const BOUNDARY: &str = "multipart/form-data; boundary=bbb";

fn file(name: &str, data: &[u8]) -> Vec<u8> {
    let head = format!(
        "--bbb\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
    );
    [head.as_bytes(), data, b"\r\n"].concat()
}

fn field(name: &str, value: &str) -> Vec<u8> {
    format!("--bbb\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").into()
}

fn form(parts: &[Vec<u8>]) -> Vec<u8> {
    [&parts.concat()[..], b"--bbb--\r\n"].concat()
}

impl Push {
    fn new() -> Push {
        Push::with("")
    }

    /// `more`: settings that count instead of the usual ones.
    fn with(more: &str) -> Push {
        Push::on(Temp::new(), more)
    }

    /// `script` runs before and after each sync, see `steps::tests::with_script`.
    fn watched(script: &str, drives: bool, more: &str) -> Push {
        let top = Temp::new();
        fs::write(top.0.join("on-sync"), script).unwrap();
        if drives {
            fs::write(top.0.join("drives"), "").unwrap();
        }
        Push::on(top, more)
    }

    fn on(top: Temp, more: &str) -> Push {
        for name in ["config", "data/music", "other", "media"] {
            fs::create_dir_all(top.0.join(name)).unwrap();
        }
        let few = fs::exists(top.0.join("few")).unwrap();
        let limit = if few { "ulimit -n 64;" } else { "" };
        let mut command = Command::new("sh");
        command.args(["-c", &format!("{limit} exec \"$0\" \"$@\"")]);
        command.arg(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "files::tests::files_part",
            "--ignored",
            "--nocapture",
        ]);
        let go = Go::new(command, &top.0);
        let mut hello = serde_json::json!({
            "version": "1", "name": "Test", "show_hidden": false, "read_only": false,
            "max_upload_mb": 64, "quiet": false,
            "config_dir": top.0.join("config"), "files": top.0.join("data"),
            "media": top.0.join("media"),
            "roots": [top.0.join("data/music"), top.0.join("other"), top.0.join("media")],
        });
        if !more.is_empty() {
            let more: serde_json::Value = serde_json::from_str(more).unwrap();
            for (key, value) in more.as_object().unwrap() {
                hello[key] = value.clone();
            }
        }
        go.send(&serde_json::json!({ "hello": hello }).to_string(), &[]);
        go.want_ready(r#"{"ready":["files"]}"#);
        Push { go, top }
    }

    fn at(&self, p: &str) -> PathBuf {
        self.top.0.join(p)
    }

    fn write(&self, p: &str, text: impl AsRef<[u8]>) {
        fs::create_dir_all(self.at(p).parent().unwrap()).unwrap();
        fs::write(self.at(p), text).unwrap();
    }

    #[track_caller]
    fn has(&self, p: &str, want: &str) {
        let got = fs::read_to_string(self.at(p)).unwrap_or("-".into());
        assert_eq!(got, want, "{p}");
    }

    /// Names in a folder, and that no temporary file is left anywhere.
    #[track_caller]
    fn names(&self, p: &str) -> String {
        until("files-tmp is empty", || {
            fs::read_dir(self.at("config/files-tmp")).unwrap().count() == 0
        });
        let all = fs::read_dir(self.at(p)).unwrap();
        let mut all: Vec<_> = all
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all.join(" ")
    }

    fn begin(&self, path: &str, kind: &str, length: usize) -> UnixStream {
        let mut to = self.go.connect();
        let top = self.top.0.to_str().unwrap();
        let path = path.replace("TOP", top);
        write!(
            to,
            "POST {path} HTTP/1.1\r\nHost: push\r\nConnection: close\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\r\n"
        )
        .unwrap();
        to
    }

    fn ask(&self, path: &str, kind: &str, body: &[u8]) -> Answer {
        let mut to = self.begin(path, kind, body.len());
        let _ = to.write_all(body); // refused early: the answer counts
        answer(to)
    }

    fn get(&self, path: &str) -> Answer {
        self.ask(path, "", b"")
    }

    fn json(&self, path: &str, body: &str) -> Answer {
        let top = self.top.0.to_str().unwrap();
        self.ask(
            path,
            "application/json",
            body.replace("TOP", top).as_bytes(),
        )
    }

    fn upload(&self, folder: &str, body: &[u8]) -> Answer {
        self.ask(&format!("/api/upload?path=TOP/{folder}"), BOUNDARY, body)
    }
}

fn answer(mut from: UnixStream) -> Answer {
    let mut all = Vec::new();
    let _ = from.read_to_end(&mut all);
    let n = all.windows(4).position(|w| w == b"\r\n\r\n");
    let n = n.unwrap_or_else(|| panic!("no answer: {}", String::from_utf8_lossy(&all)));
    let head: String = all[..n].iter().map(|b| *b as char).collect();
    let mut rest = &all[n + 4..];
    let (mut body, mut broken) = (rest.to_vec(), false);
    if head.contains("transfer-encoding: chunked") {
        body.clear();
        broken = true;
        while let Some(n) = rest.windows(2).position(|w| w == b"\r\n") {
            let size = usize::from_str_radix(std::str::from_utf8(&rest[..n]).unwrap(), 16).unwrap();
            if size == 0 {
                broken = false;
                break;
            }
            let Some(data) = rest.get(n + 2..n + 2 + size) else {
                break;
            };
            body.extend(data);
            rest = rest.get(n + 4 + size..).unwrap_or_default();
        }
    }
    Answer {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        head,
        body,
        broken,
    }
}

struct Mounted(PathBuf);

impl Mounted {
    fn new(at: PathBuf, size: &str) -> Mounted {
        fs::create_dir_all(&at).unwrap();
        let mount = Command::new("mount")
            .args(["-t", "tmpfs", "-o", size, "none"])
            .arg(&at)
            .status();
        assert!(mount.unwrap().success());
        Mounted(at)
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg("-l").arg(&self.0).status();
    }
}

#[test]
fn list() {
    let p = Push::new();
    p.write("data/music/b.WAV", "123");
    p.write("data/music/A.txt", "");
    p.write("data/music/z/x", "");
    p.write("data/music/.hidden", "");
    p.write("data/x", "private");
    symlink("z", p.at("data/music/link")).unwrap();
    File::options()
        .write(true)
        .open(p.at("data/music/b.WAV"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(1500))
        .unwrap();
    let names = |a: &Answer| {
        let all: serde_json::Value = serde_json::from_slice(&a.body).unwrap();
        let all = all.as_array().unwrap().iter();
        all.map(|e| e["name"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let a = p.get("/api/list?path=TOP/data/music/");
    assert_eq!(names(&a), "z A.txt b.WAV link");
    assert!(a.head.contains("content-type: application/json"));
    let top = p.top.0.display();
    let want = format!(
        r#"{{"name":"b.WAV","path":"{top}/data/music/b.WAV","is_dir":false,"size":3,"mod_time":"1970-01-01T00:00:01.5Z","extension":".wav"}}"#
    );
    assert!(String::from_utf8_lossy(&a.body).contains(&want));
    assert_eq!(names(&p.get("/api/list")), "z A.txt b.WAV link"); // first root
    assert_eq!(
        names(&p.get("/api/list?advanced=1&path=TOP/data")),
        "music x"
    );
    assert_eq!(names(&p.get("/api/list?path=TOP/data/music/link")), "x");
    assert_eq!(p.get("/api/list?path=TOP/data").status, 500);
    p.get("/api/list?path=TOP/data/music/none")
        .want(404, "not found");
    let a = p.get("/api/list?path=TOP/other/../data/music/A.txt");
    a.want(
        500,
        &format!("not a directory: {top}/other/../data/music/A.txt"),
    );
    p.get("/api/list?path=TOP/other").want(200, "[]");
}

#[test]
fn download() {
    let p = Push::new();
    p.write("data/music/a b\n.wav", "sound");
    let a = p.get("/api/download?path=TOP/data/music/a+b%0A.wav");
    a.want(200, "");
    assert!(
        a.head.contains("attachment; filename=\"a b .wav\""),
        "{}",
        a.head
    );
    assert!(!a.head.contains("content-type"));
    let (text, with) = p.go.receive().unwrap();
    let n = a
        .head
        .split("push-part-file: ")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap();
    assert!(text.contains(n) && with.len() == 1, "{text} {n}");
    let mut data = String::new();
    File::from(with.into_iter().next().unwrap())
        .read_to_string(&mut data)
        .unwrap();
    assert_eq!(data, "sound");

    p.write("data/music/set/sub/x", "x");
    p.write("data/music/set/big", vec![3; 30 << 20]);
    p.write("data/private/x", "private");
    let a = p.get("/api/download?path=TOP/data/music/set");
    assert!(a.status == 200 && !a.broken);
    assert!(a.head.contains("content-type: application/zip"));
    assert!(a.head.contains("attachment; filename=\"set.zip\""));
    p.write("set.zip", &a.body);
    let test = Command::new("unzip")
        .arg("-tq")
        .arg(p.at("set.zip"))
        .status();
    assert!(test.unwrap().success());
    p.get("/api/download?path=TOP/data/private&advanced=1")
        .want(403, "folder download not allowed outside the allowed roots");
    p.get("/api/download?path=TOP/none").want(
        403,
        &format!(
            "path not allowed: {}/none (must be under an allowed root)",
            p.top.0.display()
        ),
    );
    p.get("/api/download?path=TOP/other/none")
        .want(404, "not found");
    p.get("/api/download").want(400, "path required");
}

/// F3: the client must see that it has not all.
#[test]
fn a_zip_that_cannot_be_whole_breaks_off() {
    let p = Push::new();
    p.write("data/music/set/a", b"");
    // does not pack well, so that the client can be slow
    let noise: Vec<u8> = (0..40u32 << 20)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    p.write("data/music/set/a", noise);
    p.write("data/music/set/b", "b");
    let from = p.begin("/api/download?path=TOP/data/music/set", "", 0);
    std::thread::sleep(Duration::from_millis(300));
    fs::remove_file(p.at("data/music/set/b")).unwrap();
    let a = answer(from);
    assert!(a.status == 200 && a.broken);
    until("logged", || p.go.log().contains("ZIP breaks off"));
}

#[test]
fn upload() {
    let p = Push::new();
    let root = rustix::process::getuid().is_root();
    if root {
        chown(p.at("data/music"), Some(1000), Some(1001)).unwrap();
        fs::set_permissions(p.at("data/music"), Permissions::from_mode(0o2775)).unwrap();
    }
    let data: Vec<u8> = (0..20_000_000u32).map(|n| (n / 7) as u8).collect();
    p.upload("data/music", &form(&[file("a.wav", &data)]))
        .want(200, r#"{"uploaded":["a.wav"],"count":1}"#);
    assert!(fs::read(p.at("data/music/a.wav")).unwrap() == data);
    p.upload(
        "data/music",
        &form(&[
            file("x.wav", b"new"),
            field("relativePath", "Set/sub/k.wav"),
        ]),
    )
    .want(200, r#"{"uploaded":["k.wav"],"count":1}"#);
    p.has("data/music/Set/sub/k.wav", "new");
    if root {
        for (name, mode) in [
            ("a.wav", 0o644),
            ("Set", 0o2755),
            ("Set/sub", 0o2755),
            ("Set/sub/k.wav", 0o644),
        ] {
            let m = fs::metadata(p.at("data/music").join(name)).unwrap();
            assert_eq!(
                (m.uid(), m.gid(), m.mode() & 0o7777),
                (1000, 1001, mode),
                "{name}"
            );
        }
    }
    // replaced: who reads the old one reads it to its end, and its other name stays
    p.write("other/old", "old");
    fs::hard_link(p.at("other/old"), p.at("other/twin")).unwrap();
    symlink("twin", p.at("other/link")).unwrap();
    let mut old = File::open(p.at("other/old")).unwrap();
    let both = form(&[
        file("old", b"1"),
        file("link", b"2"),
        file("more", b"3"),
        file("more", b"4"),
    ]);
    p.upload("other", &both).want(
        200,
        r#"{"uploaded":["old","link","more","more"],"count":4}"#,
    );
    let mut text = String::new();
    old.read_to_string(&mut text).unwrap();
    assert_eq!(text, "old");
    p.has("other/twin", "old");
    p.has("other/old", "1");
    p.has("other/link", "2");
    p.has("other/more", "4");
    assert!(!p.at("other/link").is_symlink());
    p.upload("none", &form(&[]))
        .want(200, r#"{"uploaded":null,"count":0}"#);
    assert_eq!(p.names("other"), "link more old twin");
}

#[test]
fn a_refused_upload_changes_nothing() {
    let p = Push::new();
    p.write("other/folder/x", "x");
    p.write("other/keep", "keep");
    fs::create_dir(p.at("out")).unwrap();
    symlink("../out", p.at("other/out")).unwrap();
    let one = |name: &str| form(&[file(name, b"data")]);
    let to = |path: &str| form(&[file("keep", b"data"), field("relativePath", path)]);
    let link_out = format!("destination not allowed: {}", place::LINK_OUT);
    p.upload("other/out", &one("x")).want(403, &link_out);
    p.upload("other", &to("out/x")).want(403, &link_out);
    p.upload("other", &to("../x"))
        .want(500, "invalid relative path: ../x");
    p.upload("other", &to("/x"))
        .want(500, "invalid relative path: /x");
    assert_eq!(p.upload("other", &one("folder")).status, 500);
    assert_eq!(p.upload("other", &one("..")).status, 500);
    p.upload("other", &one("/")).want(500, "invalid filename");
    assert_eq!(p.upload("out", &one("x")).status, 500);
    // the second is bad: the first does not come either, nor its folder
    let both = form(&[file("keep", b"data"), file("folder", b"data")]);
    assert_eq!(p.upload("other", &both).status, 500);
    assert_eq!(
        p.upload("other/new/deep", &form(&[file("x", b""), file("..", b"")]))
            .status,
        500
    );
    assert_eq!(p.upload("other", &one("keep")[..80]).status, 400);
    assert_eq!(
        p.ask("/api/upload?path=TOP/other", "text/plain", b"x")
            .status,
        400
    );
    assert_eq!(
        p.ask("/api/upload?path=TOP/other&x=%", BOUNDARY, &one("x"))
            .status,
        400
    );
    p.ask("/api/upload", BOUNDARY, &one("x"))
        .want(400, "path required");
    assert_eq!(p.names("other"), "folder keep out");
    assert_eq!(p.names("other/folder"), "x");
    assert_eq!(p.names("out"), "");
    p.has("other/keep", "keep");
}

#[test]
fn the_limit() {
    let p = Push::with(r#"{"max_upload_mb": 1}"#);
    let bare = form(&[file("x", b"")]).len();
    let body = form(&[file("x", &vec![1; (1 << 20) - bare])]);
    assert_eq!(body.len(), 1 << 20);
    p.upload("other", &body)
        .want(200, r#"{"uploaded":["x"],"count":1}"#);
    let too_big = "The upload is too big: 1 MB at most.";
    // promised: refused before the first byte
    answer(p.begin("/api/upload?path=TOP/other", BOUNDARY, (1 << 20) + 1)).want(413, too_big);
    // not promised
    let mut to = p.go.connect();
    let top = p.top.0.display();
    write!(to, "POST /api/upload?path={top}/other HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: {BOUNDARY}\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
    let body = form(&[file("y", &vec![1; 1 << 20])]);
    write!(to, "{:x}\r\n", body.len()).unwrap();
    let _ = to.write_all(&body);
    let _ = to.write_all(b"\r\n0\r\n\r\n");
    answer(to).want(413, too_big);
    assert_eq!(p.names("other"), "x");
}

#[test]
fn a_client_that_leaves_and_many_slow_ones() {
    let p = Push::new();
    let body = form(&[file("x", &vec![1; 3 << 20])]);
    let open = |n: usize| {
        let mut to = p.begin("/api/upload?path=TOP/other", BOUNDARY, body.len());
        to.write_all(&body[..n]).unwrap();
        to
    };
    let slow: Vec<_> = (0..40).map(|_| open(1 << 20)).collect();
    let tmp = p.at("config/files-tmp");
    until("all have begun", || {
        fs::read_dir(&tmp).unwrap().count() == 40
    });
    // no thread is held: others are not slower
    let start = Instant::now();
    p.upload("other", &form(&[file("fast", b"1")]))
        .want(200, r#"{"uploaded":["fast"],"count":1}"#);
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(slow);
    assert_eq!(p.names("other"), "fast");
}

#[test]
fn many_files_in_one_form() {
    let p = Push::new();
    let all = |data: &str| {
        let parts: Vec<_> = (0..1000)
            .map(|n| file(&format!("f{n}"), data.as_bytes()))
            .collect();
        form(&parts)
    };
    for data in ["first", "second"] {
        assert_eq!(p.upload("other/many", &all(data)).status, 200);
        for n in 0..1000 {
            p.has(&format!("other/many/f{n}"), data);
        }
    }
    let one_more = [&all("x")[..all("x").len() - 9], &form(&[file("g", b"")])].concat();
    assert_eq!(p.upload("other/many", &one_more).status, 400);
    assert_eq!(p.names("other/many").split(' ').count(), 1000);
}

#[test]
fn delete() {
    let p = Push::new();
    p.write("other/a/b", "b");
    p.write("other/keep", "keep");
    symlink("keep", p.at("other/link")).unwrap();
    let delete = |path: &str| p.get(&format!("/api/delete?path=TOP/{path}"));
    let top = p.top.0.display();
    delete("other/a").want(500, &format!("directory not empty: {top}/other/a"));
    delete("other/a&recursive=1").want(500, &format!("directory not empty: {top}/other/a"));
    delete("other/a&recursive=true").want(200, &format!(r#"{{"deleted":"{top}/other/a"}}"#));
    assert_eq!(delete("other/a&recursive=true").status, 200);
    delete("other/a").want(404, "not found");
    assert_eq!(delete("other/link").status, 200);
    delete("other/").want(500, "cannot delete an allowed root directory or a drive");
    delete("media&recursive=true").want(500, "cannot delete an allowed root directory or a drive");
    assert_eq!(delete("data/music/../../data&recursive=true").status, 500);
    assert_eq!(p.names("other"), "keep");
}

#[test]
fn rename() {
    let p = Push::new();
    p.write("other/a/b", "b");
    p.write("other/c", "c");
    let rename = |old: &str, new: &str| {
        p.json(
            "/api/rename",
            &format!(r#"{{"old":"TOP/{old}","new":"TOP/{new}"}}"#),
        )
    };
    rename("other/a", "other/c").want(500, "name already in use: c");
    rename("other/none", "other/d").want(404, "not found");
    rename("other/c", "other/none/d").want(404, "not found");
    rename("other", "data/music/d").want(500, "cannot rename an allowed root directory or a drive");
    assert_eq!(rename("other/a", "other/a/in").status, 500);
    let top = p.top.0.display();
    rename("other/a", "data/music/é").want(200, &format!(r#"{{"renamed":"{top}/data/music/é"}}"#));
    p.has("data/music/é/b", "b");
    for (body, text) in [
        ("", "invalid request body"),
        ("[]", "invalid request body"),
        (r#"{"old":1,"new":"x"}"#, "invalid request body"),
        (r#"{"old":"x","new":"y"} x"#, "invalid request body"),
        (r#"{"Old":"x","new":"y"}"#, "old and new required"),
        (r#"{"old":"x"}"#, "old and new required"),
    ] {
        p.json("/api/rename", body).want(400, text);
    }
    let long = format!(r#"{{"old":"{}","new":"y"}}"#, "x".repeat(64 << 10));
    p.json("/api/rename", &long)
        .want(400, "invalid request body");
    assert_eq!(p.names("other"), "c");
}

#[test]
fn copy() {
    let p = Push::new();
    p.write("other/set/sub/x", "x");
    p.write("other/set/y", vec![b'y'; 20 << 20]);
    p.write("other/set/z", "");
    fs::create_dir(p.at("other/set/empty")).unwrap();
    symlink("sub/x", p.at("other/set/link")).unwrap();
    fs::set_permissions(p.at("other/set/sub"), Permissions::from_mode(0o1750)).unwrap();
    let copy = |src: &str, dst: &str| {
        p.json(
            "/api/copy",
            &format!(r#"{{"src":"TOP/{src}","dst":"TOP/{dst}"}}"#),
        )
    };
    let top = p.top.0.display();
    copy("other/set", "data/music/new/set")
        .want(200, &format!(r#"{{"copied":"{top}/data/music/new/set"}}"#));
    let same = |a: &str, b: &str| {
        let diff = Command::new("diff")
            .arg("-r")
            .args([p.at(a), p.at(b)])
            .status();
        diff.unwrap().success()
    };
    assert!(same("other/set", "data/music/new/set"));
    assert!(!p.at("data/music/new/set/link").is_symlink());
    let mode = |f: &str| fs::metadata(p.at(f)).unwrap().mode() & 0o7777;
    assert_eq!(mode("data/music/new/set/sub"), 0o1750);
    copy("other/set/y", "other/y").want(200, &format!(r#"{{"copied":"{top}/other/y"}}"#));
    assert!(same("other/set/y", "other/y"));
    copy("other/set", "other/y").want(500, "destination already exists: y");
    copy("other/none", "other/n").want(404, "not found");
    // into itself: ends
    assert_eq!(copy("other/set", "other/set/again").status, 200);
    assert!(same("other/set/sub", "other/set/again/sub"));
    assert!(!p.at("other/set/again/again").exists());
    // refused before anything is there
    symlink("/etc/passwd", p.at("other/set/sub/out")).unwrap();
    copy("other/set", "other/deep/n").want(403, &format!("out: {}", place::LINK_OUT));
    fs::remove_file(p.at("other/set/sub/out")).unwrap();
    symlink("nothing", p.at("other/set/sub/out")).unwrap();
    copy("other/set", "other/deep/n").want(500, "out: No such file or directory");
    assert_eq!(p.names("other"), "set y");
}

/// It is whole or not there, also when nobody waits for it.
#[test]
fn a_copy_goes_on_without_the_client() {
    let p = Push::new();
    for n in 0..300 {
        p.write(&format!("other/set/{}/{n}", n % 50), "data");
    }
    let body = format!(
        r#"{{"src":"{0}/other/set","dst":"{0}/other/copy"}}"#,
        p.top.0.display()
    );
    let mut to = p.begin("/api/copy", "", body.len());
    to.write_all(body.as_bytes()).unwrap();
    until("it has begun", || {
        fs::read_dir(p.at("config/files-tmp")).unwrap().count() == 1
    });
    drop(to);
    until("it is there", || p.at("other/copy").exists());
    let n = Command::new("find")
        .arg(p.at("other/copy"))
        .args(["-type", "f"])
        .output()
        .unwrap();
    assert_eq!(n.stdout.iter().filter(|b| **b == b'\n').count(), 300);
    assert_eq!(p.names("other"), "copy set");
}

#[test]
fn read_only() {
    let p = Push::with(r#"{"read_only": true}"#);
    p.write("other/a", "a");
    for path in [
        "delete?path=TOP/other/a",
        "upload?path=TOP/other",
        "copy",
        "rename",
    ] {
        p.get(&format!("/api/{path}")).want(403, "read-only mode");
    }
    assert_eq!(p.get("/api/list?path=TOP/other").status, 200);
    p.has("other/a", "a");
}

#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_full_and_gone() {
    let p = Push::new();
    let refused = p.upload("media/stick", &form(&[file("x", b"x")]));
    refused.want(409, "This drive is not plugged in.");
    assert_eq!(p.names("media"), "");
    let stick = Mounted::new(p.at("media/stick"), "size=24m");
    // left by a power cut, a fresh one, and one of the user
    let old = p.at("media/stick").join(place::temporary());
    let fresh = p.at("media/stick").join(place::temporary());
    fs::write(&old, "").unwrap();
    fs::write(&fresh, "").unwrap();
    p.write("media/stick/.push-upload-notes", "mine");
    let day = std::time::SystemTime::now() - Duration::from_secs(25 * 3600);
    let age = |f: &PathBuf, time| {
        let file = File::options().write(true).open(f).unwrap();
        file.set_modified(time).unwrap();
    };
    for f in [&old, &p.at("media/stick/.push-upload-notes")] {
        age(f, day);
    }
    age(&fresh, day + Duration::from_secs(2 * 3600));
    p.upload("media/stick", &form(&[file("x", b"x")]))
        .want(200, r#"{"uploaded":["x"],"count":1}"#);
    assert!(!old.exists() && fresh.exists());
    // it gets old while we run: a later upload removes it
    age(&fresh, day);
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(
        p.upload("media/stick", &form(&[file("x", b"x")])).status,
        200
    );
    assert!(!fresh.exists());
    let names = "x .push-upload-notes"
        .split(' ')
        .rev()
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(p.names("media/stick"), names);
    // full: seen before, and in the middle
    let big = form(&[file("big", &vec![1; 30 << 20])]);
    assert_eq!(p.upload("media/stick", &big).status, 507);
    assert_eq!(p.names("media/stick"), names);
    // copy to the drive and back, whole or not at all
    p.write("other/set/a", vec![1; 5 << 20]);
    p.write("other/set/b", "b");
    let copy = |src: &str, dst: &str| {
        p.json(
            "/api/copy",
            &format!(r#"{{"src":"TOP/{src}","dst":"TOP/{dst}"}}"#),
        )
        .status
    };
    assert_eq!(copy("other/set", "media/stick/set"), 200);
    assert_eq!(copy("media/stick/set", "other/back"), 200);
    p.has("other/back/b", "b");
    p.write("other/set/a", vec![1; 30 << 20]);
    assert_eq!(copy("other/set", "media/stick/more"), 507);
    assert_eq!(
        p.names("media/stick"),
        format!("{names} set")
            .replace("set x", "x")
            .replace(" x set", " set x")
    );
    let a = p.json(
        "/api/rename",
        r#"{"old":"TOP/other/back","new":"TOP/media/stick/back"}"#,
    );
    assert_eq!(a.status, 500);
    // the end of Go in the middle of an upload leaves nothing on the drive
    let mut to = p.begin("/api/upload?path=TOP/media/stick", BOUNDARY, 9 << 20);
    to.write_all(&file("half", &vec![1; 1 << 20])).unwrap();
    let hidden = || {
        let all = fs::read_dir(p.at("media/stick")).unwrap();
        all.filter(|e| place::is_temporary(&e.as_ref().unwrap().file_name()))
            .count()
    };
    until("it has begun", || hidden() == 1);
    let Push { mut go, top } = p;
    go.link = None;
    go.want_end(Duration::from_secs(3));
    let left = fs::read_dir(top.0.join("media/stick")).unwrap();
    assert!(
        left.map(|e| e.unwrap().file_name())
            .all(|n| !place::is_temporary(&n))
    );
    drop(stick);
}

/// What the script has written.
fn seen(p: &Push) -> Vec<String> {
    let text = fs::read_to_string(p.at("seen")).unwrap_or_default();
    let _ = fs::remove_file(p.at("seen"));
    text.lines().map(Into::into).collect()
}

const LOOKS: &str = r#"[ $1 = after ] || echo "$2 $(cat other/a) $(cat other/b)" >>seen"#;

fn two(a: &str, b: &str) -> Vec<u8> {
    form(&[file("a", a.as_bytes()), file("b", b.as_bytes())])
}

/// The data is on the disk before a name leads to it, each file alone:
/// a sync of the whole disk would write what others left waiting.
#[test]
fn replaced_files_are_synced_first() {
    let p = Push::watched(LOOKS, false, "");
    assert_eq!(p.upload("other", &two("1", "1")).status, 200);
    assert_eq!(seen(&p), [""; 0]); // nothing to lose
    assert_eq!(p.upload("other", &two("2", "2")).status, 200);
    assert_eq!(seen(&p), ["File 1 1", "File 1 1"]);
    assert_eq!(p.upload("other", &form(&[file("a", b"3")])).status, 200);
    assert_eq!(seen(&p), ["File 2 2"]);
    p.has("other/a", "3");
}

/// On a drive, FAT most of all: after each rename a sync of that file, and all before the answer.
#[test]
fn a_drive_can_be_pulled_after_the_answer() {
    let p = Push::watched(LOOKS, true, "");
    assert_eq!(p.upload("other", &two("1", "1")).status, 200);
    assert_eq!(seen(&p), ["Disk 1 1", "File 1 1"]);
    assert_eq!(p.upload("other", &two("2", "2")).status, 200);
    let want = ["Disk 1 1", "File 2 1", "File 2 2", "Disk 2 2", "File 2 2"];
    assert_eq!(seen(&p), want);
}

/// A name that is there only when we rename: nothing is saved, and what came stays.
#[test]
fn a_target_that_comes_just_now() {
    let script = r#"[ $1 = after ] || { echo "$2 $(cat other/c)" >>seen; [ -e other/c ] || echo -n theirs >other/c; }"#;
    let p = Push::watched(script, false, "");
    p.write("other/a", "1");
    let all = ["a", "b", "new", "c"].map(|n| file(n, b"2"));
    let relative = form(&[file("x", b"2"), field("relativePath", "one/two/x")]);
    p.upload("other", &form(&all)).want(409, "c: something with this name has come just now, or it is the same name as another one of the upload on this disk. Nothing was saved.");
    assert_eq!(seen(&p), ["File "]); // only `a` can lose something
    p.has("other/a", "1");
    p.has("other/c", "theirs");
    assert_eq!(p.names("other"), "a c");
    assert_eq!(p.names("config/files-tmp"), "");
    assert_eq!(p.upload("other", &relative).status, 200);
    // a copy never replaces
    fs::remove_file(p.at("other/c")).unwrap();
    let copy = r#"{"src":"TOP/other/a","dst":"TOP/other/c"}"#;
    p.json("/api/copy", copy)
        .want(500, "destination already exists: c");
    assert_eq!(seen(&p), ["File "]);
    p.has("other/c", "theirs");
    assert_eq!(p.names("other"), "a c one");
}

/// Two hard links are two files for a rename, and the same name twice is wanted: the last one counts.
#[test]
fn names_that_are_not_one() {
    let p = Push::new();
    p.write("other/a", "old");
    fs::hard_link(p.at("other/a"), p.at("other/b")).unwrap();
    let all = [("a", "1"), ("b", "2"), ("a", "3"), ("n", "4"), ("n", "5")];
    let body = form(&all.map(|(name, data)| file(name, data.as_bytes())));
    p.upload("other", &body)
        .want(200, r#"{"uploaded":["a","b","a","n","n"],"count":5}"#);
    for (name, data) in [("a", "3"), ("b", "2"), ("n", "5")] {
        p.has(&format!("other/{name}"), data);
    }
    assert_eq!(p.names("config/files-tmp"), "");
}

type Act = (&'static str, fn(&Push) -> Answer);

const CHANGES: [Act; 5] = [
    ("form", |p| p.upload("other", &two("1", "1"))),
    ("copy", |p| {
        p.json(
            "/api/copy",
            r#"{"src":"TOP/other/tree","dst":"TOP/other/tree2"}"#,
        )
    }),
    ("rename", |p| {
        p.json(
            "/api/rename",
            r#"{"old":"TOP/other/o","new":"TOP/other/o2"}"#,
        )
    }),
    ("delete", |p| p.get("/api/delete?path=TOP/other/o")),
    ("delete tree", |p| {
        p.get("/api/delete?path=TOP/other/tree&recursive=true")
    }),
];

fn fresh(p: &Push) {
    fs::remove_dir_all(p.at("other")).unwrap();
    for name in ["o", "tree/1", "tree/in/2"] {
        p.write(&format!("other/{name}"), "x");
    }
}

/// `on-sync` counts. On the disk of /data only a copy waits for the disk, before it has its name: two
/// folders and two files, and nothing of others.
#[test]
fn how_many_syncs() {
    for (drives, kind, want) in [
        (false, "Disk", [0; 5]),
        (false, "File", [0, 4, 0, 0, 0]),
        (true, "Disk", [1, 2, 1, 1, 1]),
    ] {
        let script = format!("[ $1$2 != before{kind} ] || echo x >>seen");
        let p = Push::watched(&script, drives, "");
        for ((what, act), want) in CHANGES.iter().zip(want) {
            fresh(&p);
            assert_eq!(act(&p).status, 200, "{what}");
            assert_eq!(seen(&p).len(), want, "{what}, {kind}, drives: {drives}");
        }
    }
}

/// Each file and each new folder of a copy, a folder after all that is in it, however many.
#[test]
fn a_copy_syncs_each_thing_that_it_made() {
    let p = Push::watched(r#"[ $1 = after ] || echo "$2 $4" >>seen"#, false, "");
    for name in ["1", "in/2", "in/deep/3", "in/deep/4", "more/5"] {
        p.write(&format!("other/tree/{name}"), name);
    }
    fs::create_dir(p.at("other/tree/empty")).unwrap();
    assert_eq!(CHANGES[1].1(&p).status, 200);
    let all = seen(&p);
    let place = |path: &Path| {
        let line = format!("File {}", fs::metadata(path).unwrap().ino());
        let at = all.iter().position(|l| *l == line);
        at.unwrap_or_else(|| panic!("{path:?} was not synced: {all:?}"))
    };
    let mut things = vec![p.at("other/tree2")];
    let mut n = 0;
    while let Some(path) = things.pop() {
        n += 1;
        for e in fs::read_dir(&path).into_iter().flatten() {
            let inside = e.unwrap().path();
            assert!(place(&inside) < place(&path), "{inside:?}: {all:?}");
            things.push(inside);
        }
    }
    assert_eq!((n, all.len()), (10, 10));
    // with the folder these are one group, one more, and some
    fs::remove_dir_all(p.at("other/tree")).unwrap();
    for count in [63, 64, 200] {
        for i in 0..count {
            p.write(&format!("other/tree/{i}"), "x");
        }
        let _ = fs::remove_dir_all(p.at("other/tree2"));
        assert_eq!(CHANGES[1].1(&p).status, 200);
        let all = seen(&p);
        let top = fs::metadata(p.at("other/tree2")).unwrap().ino();
        assert_eq!(all.last(), Some(&format!("File {top}")));
        let all: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(all.len(), count + 1);
        assert!(all.iter().all(|l| l.starts_with("File")), "{all:?}");
    }
}

/// Many files that replace others, and new ones: only the first need a sync, before any has its name.
#[test]
fn many_replaced_files_are_synced_one_by_one() {
    let script = r#"[ $1 = after ] || echo "$2 $(cat other/0 other/149)" >>seen"#;
    let p = Push::watched(script, false, "");
    let some = |from: usize, to: usize, data: &str| {
        let all: Vec<_> = (from..to)
            .map(|i| file(&i.to_string(), data.as_bytes()))
            .collect();
        p.upload("other", &form(&all)).status
    };
    assert_eq!(some(0, 150, "1"), 200);
    assert_eq!(seen(&p), [""; 0]);
    assert_eq!(some(0, 250, "2"), 200);
    assert_eq!(seen(&p), vec!["File 11"; 150]);
    assert!((0..250).all(|i| fs::read(p.at(&format!("other/{i}"))).unwrap() == b"2"));
    // a folder has one of the names: nothing is saved
    fs::remove_file(p.at("other/200")).unwrap();
    fs::create_dir(p.at("other/200")).unwrap();
    assert_eq!(some(0, 250, "3"), 500);
    p.has("other/0", "2");
    p.names("other");
}

/// While many things are synced another upload has its turn in between.
#[test]
fn many_syncs_hold_nobody() {
    let p = Push::watched(
        "[ $1 = after ] || { echo x >>seen; [ ! -e slow ] || sleep 0.02; }",
        false,
        "",
    );
    for i in 0..320 {
        p.write(&format!("other/tree/{i}"), "x");
        p.write(&format!("other/old{i}"), "1");
    }
    let all: Vec<_> = (0..320).map(|i| file(&format!("old{i}"), b"2")).collect();
    let body = form(&all);
    let two: [&(dyn Fn() -> Answer + std::marker::Sync); 2] =
        [&|| CHANGES[1].1(&p), &|| p.upload("other", &body)];
    for act in two {
        fs::write(p.at("slow"), "").unwrap();
        std::thread::scope(|s| {
            let slow = s.spawn(act);
            until("it syncs", || p.at("seen").exists());
            assert_eq!(p.upload("other", &form(&[file("quick", b"x")])).status, 200);
            let syncs = fs::read_to_string(p.at("seen")).unwrap().lines().count();
            // its request can take two or three turns, each after a group
            assert!(syncs < 300 && !slow.is_finished(), "{syncs}");
            fs::remove_file(p.at("slow")).unwrap();
            assert_eq!(slow.join().unwrap().status, 200);
        });
        assert!(seen(&p).len() >= 320);
        fs::remove_file(p.at("other/quick")).unwrap();
    }
}

/// A copy on the disk of /data: synced only in the end, when each part has been waited for.
#[test]
fn a_copy_syncs_when_all_is_written() {
    let script = |what: &str| format!(r#"[ $1 = {what} ] || exit 0; echo "$2 $4 $5" >>seen"#);
    let p = Push::watched(&script("before").replace(" $4 $5", ""), false, "");
    fs::write(p.at("on-range"), script("after")).unwrap();
    p.write("other/tree/big", vec![1; 9 << 20]);
    p.write("other/tree/small", "x");
    assert_eq!(CHANGES[1].1(&p).status, 200);
    let mut all = seen(&p);
    // the folder and two files
    assert_eq!(all.split_off(all.len() - 3), ["File"; 3]);
    let (starts, waits): (Vec<_>, Vec<_>) = all.iter().partition(|l| l.starts_with("Start"));
    assert_eq!((starts.len(), waits.len()), (4, 4), "{all:?}");
    p.has("other/tree2/small", "x");
}

#[test]
fn a_drive_that_fails_is_told() {
    let p = Push::watched("[ $1 = before ] || [ $2 = Disk ] || exit 1", true, "");
    for (what, act) in CHANGES {
        fresh(&p);
        let a = act(&p);
        a.want(500, "The drive reported an error while saving. The change may be lost or not complete: Input/output error");
        assert!(!p.names("other").contains(".push"), "{what}");
    }
    // the disk says it, and the sync of the folder after that is fine
    fs::write(
        p.at("on-sync"),
        "[ $1 = before ] || [ $2 = File ] || exit 1",
    )
    .unwrap();
    for (what, act) in &CHANGES[2..] {
        fresh(&p);
        assert_eq!(act(&p).status, 500, "{what}");
    }
    // before the rename: nothing has changed
    fs::write(p.at("on-sync"), "exit 1").unwrap();
    fresh(&p);
    p.write("other/a", "old");
    p.upload("other", &two("1", "1"))
        .want(500, "disk: Input/output error");
    p.has("other/a", "old");
    assert_eq!(CHANGES[1].1(&p).status, 500);
    assert_eq!(p.names("other"), "a o tree");
}

/// An error in the middle of a form: what has changed until then is on the drive before the answer.
#[test]
fn an_error_in_the_middle_lands_too() {
    let script = r#"[ $1 = after ] || echo $2 >>seen; [ $1$2 != beforeFile ] || [ -e was ] || { : >was; exit 1; }"#;
    let p = Push::watched(script, true, "");
    for name in ["a", "b"] {
        p.write(&format!("other/{name}"), "1");
    }
    p.upload("other", &two("2", "2")).want(500, "The drive reported an error while saving. The change may be lost or not complete: Input/output error");
    assert_eq!(seen(&p), ["Disk", "File", "Disk", "File"]); // all, a, and the end
    p.has("other/a", "2");
    p.has("other/b", "1");
}

/// /small is another disk (scripts/rust-program.sh), here a folder of it as `media`.
fn on_two_disks(script: &str) -> Option<(Push, Temp, steps::tests::Small)> {
    let one = steps::tests::small()?;
    let small = Temp(one.path().join(place::temporary()));
    fs::create_dir(&small.0).unwrap();
    let top = Temp::new();
    let roots = serde_json::json!({ "roots": [top.0.join("other"), &small.0] });
    let disk = fs::metadata(&small.0).unwrap().dev();
    fs::write(top.0.join("on-sync"), format!("small={disk}\n{script}")).unwrap();
    let p = Push::on(top, &roots.to_string());
    symlink(&small.0, p.at("other/small")).unwrap();
    Some((p, small, one))
}

/// A drive that hangs: many wait for it, and all else works.
#[test]
fn a_disk_that_hangs_stops_only_itself() {
    let script = "[ $3 != $small ] || while [ -e hangs ]; do echo x >>seen; sleep 0.1; done";
    let Some((p, small, _one)) = on_two_disks(script) else {
        return;
    };
    let put = |folder: &str, data: &str| p.upload(folder, &two(data, data));
    assert_eq!(put("other/small", "old").status, 200);
    p.write("other/small/set/x", "x");
    fs::write(p.at("hangs"), "").unwrap();
    std::thread::scope(|s| {
        // more than there are threads
        let slow: Vec<_> = (0..30)
            .map(|_| s.spawn(|| put("other/small", "new")))
            .collect();
        until("one hangs", || p.at("seen").exists());
        std::thread::sleep(Duration::from_millis(500));
        let start = Instant::now();
        for data in ["1", "2"] {
            assert_eq!(put("other", data).status, 200);
        }
        let copy = r#"{"src":"TOP/other/small/set","dst":"TOP/other/set"}"#;
        assert_eq!(p.json("/api/copy", copy).status, 200);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(slow.iter().all(|s| !s.is_finished()));
        fs::remove_file(p.at("hangs")).unwrap();
        for s in slow {
            assert_eq!(s.join().unwrap().status, 200);
        }
    });
    assert_eq!(fs::read_to_string(small.0.join("a")).unwrap(), "new");
}

/// It lies on a drive first, and a link leads away from it. A drive tells only in a sync what it did not
/// take: before we read it back.
#[test]
fn what_a_drive_did_not_take_goes_nowhere() {
    let script = "[ $1 = before ] || exit 0; [ $3 != $small ] || ! [ -e broken ]";
    let Some((p, small, _one)) = on_two_disks(script) else {
        return;
    };
    symlink(p.at("other"), small.0.join("away")).unwrap();
    p.write("other/x", "old");
    let body = form(&[file("x", b"new"), field("relativePath", "away/x")]);
    fs::write(p.at("broken"), "").unwrap();
    assert_eq!(p.upload("other/small", &body).status, 500);
    p.has("other/x", "old");
    fs::remove_file(p.at("broken")).unwrap();
    assert_eq!(p.upload("other/small", &body).status, 200);
    p.has("other/x", "new");
}

/// Each sync of the disk NAME, small or data, is a line in seen-NAME. The line N waits while there is
/// hangs-NAME and no go-NAME-N. Not for ever: a test that fails must end.
const HANGS: &str = "[ $1 = before ] || exit 0
d=data; [ $3 != $small ] || d=small
echo x >>seen-$d
n=$(wc -l <seen-$d)
for i in $(seq 100); do
    [ -e hangs-$d ] && [ ! -e go-$d-$n ] || exit 0
    sleep 0.1
done";

/// Temporary files and folders in it.
fn hidden(folder: &Path) -> usize {
    let all = fs::read_dir(folder).unwrap();
    all.filter(|e| place::is_temporary(&e.as_ref().unwrap().file_name()))
        .count()
}

/// Longer than what must not wait takes.
const A_WHILE: Duration = Duration::from_millis(700);

/// While another request writes to a disk: what changes it waits, what only reads for it does not.
#[test]
fn each_change_waits_for_its_turn() {
    let Some((p, small, _one)) = on_two_disks(HANGS) else {
        return;
    };
    p.write("other/source/x", "x");
    for name in ["gone", "old", "tree/x"] {
        p.write(&format!("other/small/{name}"), "x");
    }
    fs::write(p.at("hangs-small"), "").unwrap();
    let json = |route: &str, body: &str| p.json(route, body).status;
    std::thread::scope(|s| {
        let slow = s.spawn(|| p.upload("other/small", &two("1", "1")).status);
        until("it hangs", || p.at("seen-small").exists());
        let waits = [
            s.spawn(|| p.get("/api/delete?path=TOP/other/small/gone").status),
            s.spawn(|| {
                p.get("/api/delete?path=TOP/other/small/tree&recursive=true")
                    .status
            }),
            s.spawn(|| {
                json(
                    "/api/rename",
                    r#"{"old":"TOP/other/small/old","new":"TOP/other/small/new"}"#,
                )
            }),
            s.spawn(|| {
                json(
                    "/api/copy",
                    r#"{"src":"TOP/other/source","dst":"TOP/other/small/copy"}"#,
                )
            }),
        ];
        std::thread::sleep(A_WHILE);
        // from one disk to another: refused, and waits for none
        let start = Instant::now();
        for (old, new) in [("small/old", "away"), ("source/x", "small/away")] {
            let body = format!(r#"{{"old":"TOP/other/{old}","new":"TOP/other/{new}"}}"#);
            let name = old.rsplit('/').next().unwrap();
            p.json("/api/rename", &body)
                .want(500, &format!("{name}: Invalid cross-device link"));
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        for name in ["gone", "tree/x", "old"] {
            assert!(small.0.join(name).exists(), "{name}");
        }
        // the copy has read it already
        fs::remove_dir_all(p.at("other/source")).unwrap();
        fs::remove_file(p.at("hangs-small")).unwrap();
        assert_eq!(slow.join().unwrap(), 200);
        assert_eq!(waits.map(|w| w.join().unwrap()), [200; 4]);
    });
    assert_eq!(p.names("other/small"), "a b copy new");
    p.has("other/small/copy/x", "x");
}

/// It gives its turn back when what it changed is on the disk, not before.
#[test]
fn each_change_syncs_in_its_turn() {
    let acts: [Act; 5] = [
        ("form", |p| p.upload("other/small", &two("1", "1"))),
        ("copy", |p| {
            p.json(
                "/api/copy",
                r#"{"src":"TOP/other/small/tree","dst":"TOP/other/small/tree2"}"#,
            )
        }),
        ("rename", |p| {
            p.json(
                "/api/rename",
                r#"{"old":"TOP/other/small/o","new":"TOP/other/small/o2"}"#,
            )
        }),
        ("delete", |p| p.get("/api/delete?path=TOP/other/small/o")),
        ("delete tree", |p| {
            p.get("/api/delete?path=TOP/other/small/tree&recursive=true")
        }),
    ];
    for (what, act) in acts {
        let Some((p, small, _one)) = on_two_disks(HANGS) else {
            return;
        };
        for name in ["next", "o", "tree/x"] {
            p.write(&format!("other/small/{name}"), "x");
        }
        fs::write(p.at("hangs-small"), "").unwrap();
        std::thread::scope(|s| {
            let first = s.spawn(|| act(&p).status);
            until("it hangs", || p.at("seen-small").exists());
            let next = s.spawn(|| p.get("/api/delete?path=TOP/other/small/next").status);
            std::thread::sleep(A_WHILE);
            assert!(small.0.join("next").exists(), "{what}");
            fs::remove_file(p.at("hangs-small")).unwrap();
            assert_eq!(
                (first.join().unwrap(), next.join().unwrap()),
                (200, 200),
                "{what}"
            );
        });
        assert!(!small.0.join("next").exists());
    }
}

/// A copy whose source gets shorter removes what it has made: that waits too.
#[test]
fn a_failed_copy_clears_up_in_its_turn() {
    let Some((p, small, _one)) = on_two_disks(HANGS) else {
        return;
    };
    p.write("other/source", vec![1; 30 << 20]);
    fs::write(p.at("hangs-small"), "").unwrap();
    std::thread::scope(|s| {
        let copy = r#"{"src":"TOP/other/source","dst":"TOP/other/small/copy"}"#;
        let copy = s.spawn(|| p.json("/api/copy", copy));
        until("the copy hangs", || p.at("seen-small").exists());
        fs::write(p.at("other/source"), "").unwrap();
        let next = s.spawn(|| p.upload("other/small", &two("1", "1")).status);
        std::thread::sleep(A_WHILE); // it stands in the line now
        fs::write(p.at("go-small-1"), "").unwrap();
        until("the upload hangs", || {
            fs::read(p.at("seen-small")).unwrap().len() == 4
        });
        std::thread::sleep(A_WHILE);
        assert_eq!(hidden(&small.0), 1);
        assert!(!copy.is_finished() && !next.is_finished());
        fs::remove_file(p.at("hangs-small")).unwrap();
        copy.join()
            .unwrap()
            .want(409, "source: This file got shorter meanwhile. Try again.");
        assert_eq!(next.join().unwrap(), 200);
    });
    assert_eq!(
        (p.names("other/small"), hidden(&small.0)),
        ("a b".into(), 0)
    );
}

/// All is on the other disk: what lay on the disk of /data goes in the turn of that one.
#[test]
fn a_moved_upload_clears_up_in_its_turn() {
    let Some((p, small, _one)) = on_two_disks(HANGS) else {
        return;
    };
    let tmp = p.at("config/files-tmp");
    assert_eq!(p.upload("other", &two("1", "1")).status, 200);
    fs::write(p.at("hangs-small"), "").unwrap();
    std::thread::scope(|s| {
        let body = form(&[
            file("x", &vec![1; 20 << 20]),
            field("relativePath", "small/new/x"),
        ]);
        let moves = s.spawn(|| {
            let body = body; // of this thread
            p.upload("other", &body).status
        });
        until("it hangs on the other disk", || p.at("seen-small").exists());
        let _ = fs::remove_file(p.at("seen-data"));
        fs::write(p.at("hangs-data"), "").unwrap();
        let next = s.spawn(|| p.upload("other", &two("2", "2")).status);
        until("the next hangs", || p.at("seen-data").exists());
        fs::remove_file(p.at("hangs-small")).unwrap();
        std::thread::sleep(A_WHILE);
        assert_eq!(hidden(&tmp), 3); // two of the next
        assert!(!moves.is_finished() && !next.is_finished());
        fs::remove_file(p.at("hangs-data")).unwrap();
        assert_eq!((moves.join().unwrap(), next.join().unwrap()), (200, 200));
    });
    assert_eq!((hidden(&tmp), hidden(&small.0)), (0, 0));
    assert_eq!(fs::metadata(small.0.join("new/x")).unwrap().len(), 20 << 20);
}

/// The relative path comes after the files, and can lead to another disk.
#[test]
fn an_upload_that_moves_to_another_disk() {
    let Some((p, small, _one)) =
        on_two_disks("[ ! -e cut ] || for f in config/files-tmp/.push*; do : >$f; done")
    else {
        return;
    };
    let to = |path: &str, data: &[u8]| {
        p.upload(
            "other",
            &form(&[file("x", data), field("relativePath", path)]),
        )
    };
    let data: Vec<u8> = (0..20_000_000u32).map(|n| (n / 7) as u8).collect();
    to("small/new/x", &data).want(200, r#"{"uploaded":["x"],"count":1}"#);
    assert!(fs::read(small.0.join("new/x")).unwrap() == data);
    assert_eq!(to("small/new/x", b"").status, 200);
    assert_eq!(fs::metadata(small.0.join("new/x")).unwrap().len(), 0);
    // it gets shorter on the way: not taken
    fs::write(p.at("cut"), "").unwrap();
    assert_eq!(to("small/new/x", &vec![1; 25 << 20]).status, 500);
    assert_eq!(fs::metadata(small.0.join("new/x")).unwrap().len(), 0);
    assert_eq!((p.names("other"), hidden(&small.0)), ("small".into(), 0));
}

/// Its name is "." for us: links in it are still found where they are.
#[test]
fn copy_a_whole_root() {
    let p = Push::with("");
    p.write("other/set/sub/k", "right");
    p.write("other/k", "top");
    symlink("sub/k", p.at("other/set/link")).unwrap();
    symlink("k", p.at("other/link")).unwrap();
    for wrong in ["set/sub/k", "k"] {
        p.write(wrong, "wrong");
    }
    let copy = r#"{"src":"TOP/other","dst":"TOP/data/music/all"}"#;
    assert_eq!(p.json("/api/copy", copy).status, 200);
    p.has("data/music/all/set/link", "right");
    p.has("data/music/all/link", "top");
}

/// 200 levels work, with 64 open files. One more: refused, and nothing has changed.
#[test]
fn very_deep_folders() {
    let top = Temp::new();
    fs::write(top.0.join("few"), "").unwrap();
    let p = Push::on(top, "");
    let deep = |n: usize| ["d"; 200][..n].join("/");
    let ask = |what: &str, folder: &str| match what {
        "copy" => p.json(
            "/api/copy",
            &format!(r#"{{"src":"TOP/other/{folder}","dst":"TOP/data/music/{folder}"}}"#),
        ),
        "zip" => p.get(&format!("/api/download?path=TOP/other/{folder}")),
        _ => p.get(&format!(
            "/api/delete?path=TOP/other/{folder}&recursive=true"
        )),
    };
    p.write(&format!("other/good/{}/x", deep(199)), "x");
    p.write(&format!("other/bad/{}/x", deep(200)), "x");
    for what in ["copy", "zip", "delete"] {
        let text = "There are more than 200 folders inside each other here. Nothing was changed.";
        ask(what, "bad").want(409, text);
        let good = ask(what, "good");
        assert!(good.status == 200 && !good.broken, "{what}");
        if what == "copy" {
            p.has(&format!("data/music/good/{}/x", deep(199)), "x");
        }
    }
    p.has(&format!("other/bad/{}/x", deep(200)), "x");
    assert_eq!(p.names("other"), "bad");
    assert_eq!(p.names("data/music"), "good");
    // a new folder that is deep
    p.upload(
        "other",
        &form(&[
            file("x", b"x"),
            field("relativePath", &format!("new/{}/x", deep(150))),
        ]),
    )
    .want(200, r#"{"uploaded":["x"],"count":1}"#);
}

/// Half a file of an upload that runs is nothing for the user.
#[test]
fn temporary_files_are_not_copied() {
    let p = Push::new();
    p.write("other/set/x", "x");
    for name in [place::temporary(), place::temporary()] {
        let name = name.into_string().unwrap();
        p.write(&format!("other/set/{name}"), "half");
        p.write(&format!("other/set/in/{name}/x"), "half");
    }
    let copy = r#"{"src":"TOP/other/set","dst":"TOP/other/copy"}"#;
    assert_eq!(p.json("/api/copy", copy).status, 200);
    assert_eq!(p.names("other/copy"), "in x");
    assert_eq!(p.names("other/copy/in"), "");
    let zip = p.get("/api/download?path=TOP/other/set").body;
    assert!(!zip.windows(12).any(|w| w == b".push-upload"));
}

#[test]
fn a_file_that_changes_while_it_is_copied() {
    let copy = r#"{"src":"TOP/other/x","dst":"TOP/other/y"}"#;
    let p = Push::watched("", false, "");
    fs::write(
        p.at("on-range"),
        "[ $1$2 != beforeStart ] || echo new >>other/x",
    )
    .unwrap();
    p.write("other/x", vec![1; 40 << 20]);
    assert_eq!(p.json("/api/copy", copy).status, 200); // a recording: as long as it was
    assert!(fs::read(p.at("other/y")).unwrap() == vec![1; 40 << 20]);
    fs::remove_file(p.at("other/y")).unwrap();
    fs::write(p.at("on-range"), "[ $1$2 != beforeStart ] || : >other/x").unwrap();
    p.json("/api/copy", copy)
        .want(409, "x: This file got shorter meanwhile. Try again.");
    assert_eq!(p.names("other"), "x");
}

mod drives;

/// Answers come in time, and none says that we are busy.
#[track_caller]
fn others_answer(p: &Push) {
    for path in [
        "/api/list?path=TOP/data/music",
        "/api/download?path=TOP/data/music/tone",
        "/api/stats",
        "/api/display/screenshot",
        "/api/display/mirror/frame",
    ] {
        let begin = Instant::now();
        let got = p.get(path);
        let text = String::from_utf8_lossy(&got.body);
        assert!(!text.contains("busy"), "{path}: {text}");
        assert!(begin.elapsed() < Duration::from_secs(2), "{path}: late");
    }
}

/// So many of them at once. Those that wait hear 503, three stay in the drive.
fn crowd(p: &Push, n: usize, paths: &[&str]) -> Vec<UnixStream> {
    let all = (0..n).map(|i| p.begin(paths[i % paths.len()], "", 0));
    let all = all.collect();
    std::thread::sleep(Duration::from_millis(500));
    all
}

fn statuses(all: Vec<UnixStream>) -> [usize; 2] {
    let codes = all.into_iter().map(|c| answer(c).status);
    codes.fold([0, 0], |[good, busy], code| match code {
        200 => [good + 1, busy],
        503 => [good, busy + 1],
        code => panic!("{code}"),
    })
}

#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_that_freeze_stop_nothing_else() {
    let top = Temp::new();
    fs::write(top.0.join("all-routes"), "").unwrap();
    let p = Push::on(top, "");
    let (a, b) = (
        fuse::Drive::new(p.at("media/a")),
        fuse::Drive::new(p.at("media/b")),
    );
    p.write("data/music/tone", "tone");
    p.write("data/music/set/tone", "tone");
    symlink(p.at("media/a"), p.at("data/music/to-a")).unwrap();
    symlink("../to-a/one", p.at("data/music/set/one")).unwrap();
    let list = "/api/list?path=TOP/media/a";
    let ways = [
        list,
        "/api/list?path=TOP/data/music/to-a",
        "/api/download?path=TOP/data/music/to-a/one",
    ];
    let copy = |src: &str, dst: &str| {
        p.json(
            "/api/copy",
            &format!(r#"{{"src": "TOP/{src}", "dst": "TOP/{dst}"}}"#),
        )
    };
    for way in ways {
        assert_eq!(p.get(way).status, 200, "{way}");
    }

    // one, by its path and through links
    a.freeze(true);
    for n in [26, 200] {
        let all = crowd(&p, n, &ways);
        others_answer(&p);
        assert_eq!(p.get("/api/list?path=TOP/media/b").status, 200);
        a.freeze(false);
        let [good, busy] = statuses(all);
        assert_eq!(good + busy, n);
        assert_eq!(p.get(list).status, 200);
        a.freeze(true);
    }

    // clients that go take their wait with them: only the three are left
    drop(crowd(&p, 100, &ways));
    others_answer(&p);

    // nor does a ZIP that nobody reads, with a file open: to close it can hang too
    a.freeze(false);
    until("a is good", || p.get(list).status == 200);
    let zips = crowd(&p, 3, &["/api/download?path=TOP/media/a"]);
    a.freeze(true);
    drop(zips);
    std::thread::sleep(Duration::from_millis(300));
    others_answer(&p);

    // both, and all that looks at each drive
    b.freeze(true);
    let all = crowd(
        &p,
        80,
        &[
            list,
            "/api/list?path=TOP/media/b",
            "/api/list?path=TOP/media",
            "/api/roots",
        ],
    );
    others_answer(&p);
    b.freeze(false);
    drop(all);
    until("b is good", || {
        p.get("/api/list?path=TOP/media/b").status == 200
    });

    // copies from and to it hold nobody up: not /data, not the good drive
    std::thread::scope(|s| {
        let jobs: Vec<_> = [
            ("media/a/big", "data/music/copy"),
            ("data/music/tone", "media/a/x"),
            ("media/b/one", "media/a/y"),
            ("data/music/set", "data/music/set2"),
        ]
        .iter()
        .cycle()
        .take(24)
        .map(|(src, dst)| s.spawn(|| copy(src, dst).status))
        .collect();
        std::thread::sleep(Duration::from_millis(500));
        others_answer(&p);
        assert_eq!(p.get("/api/list?path=TOP/media/b").status, 200);
        assert_eq!(
            p.upload("data/music/new", &form(&[file("f", b"1")])).status,
            200
        );
        assert_eq!(copy("media/b/big", "data/music/from-b").status, 200);
        // a ZIP with a link to it cannot be whole
        let zip = p.get("/api/download?path=TOP/data/music/set");
        assert!(zip.broken, "{}", zip.status);
        let end = Instant::now() + Duration::from_secs(5);
        std::thread::sleep(end - Instant::now()); // the rest of them has heard 503
        a.freeze(false);
        for job in jobs {
            assert!([200, 500, 503].contains(&job.join().unwrap())); // 500: the name is taken, or read-only
        }
    });

    // it thaws: all is good again
    for name in ["copy", "set2"] {
        let _ = p.get(&format!(
            "/api/delete?recursive=true&path=TOP/data/music/{name}"
        ));
    }
    others_answer(&p);
    assert_eq!(copy("media/a/big", "data/music/copy").status, 200);
    assert_eq!(
        fs::metadata(p.at("data/music/copy")).unwrap().len(),
        fuse::BIG as u64
    );
    assert_eq!(copy("data/music/set", "data/music/set2").status, 200);
    p.has("data/music/set2/one", "xxxxx");
    let zip = p.get("/api/download?path=TOP/data/music/set");
    assert!(zip.status == 200 && !zip.broken);
    assert!(zip.body.windows(3).any(|w| w == b"one"));

    // ZIPs of a drive hold its places only while they pack: nobody reads these
    let zips = crowd(&p, 3, &["/api/download?path=TOP/media/a"]);
    let begin = Instant::now();
    assert_eq!(p.get(list).status, 200);
    assert!(begin.elapsed() < Duration::from_secs(1));
    drop(zips);
}
