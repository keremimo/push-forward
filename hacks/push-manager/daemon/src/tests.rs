//! The frame, seen from Go: this test program starts itself again as the Rust part, with routes
//! made for the tests.

pub mod go;

use crate::web::{self, App, Refused};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as Part, Request};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::any;
use go::{Folder, Go, answer, get_on, hello, until};
use hyper::body::{Body as _, Frame};
use rustix::process::{Pid, Resource, Signal, kill_process};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::pin::{Pin, pin};
use std::process::Command;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::thread::sleep;
use std::time::{Duration, Instant};

const READY: &str = r#"{"ready":["files","picture"]}"#;
const SOON: Duration = Duration::from_secs(1);

/// Not a test: the Rust part, started by `part()`.
#[test]
#[ignore = "the others start it"]
fn started_part() {
    let e = web::run(&["files", "picture"], routes);
    crate::log::line(&format!("ends: {e}"));
    std::process::exit(1);
}

fn part() -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg0("pm-parts")
        .args(["--exact", "tests::started_part", "--ignored", "--nocapture"]);
    command
}

fn ready(t: &Folder) -> Go {
    let go = Go::start(part(), &t.0);
    go.want_ready(READY);
    go
}

/// Removes its file when dropped, as an upload does.
struct Leftover(std::path::PathBuf);

impl Leftover {
    fn new(app: &App, name: &str) -> Leftover {
        let path = app.hello.config_dir.join(name);
        fs::write(&path, "").unwrap();
        Leftover(path)
    }
}

impl Drop for Leftover {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn routes(app: Arc<App>) -> Router {
    let at = app.hello.config_dir.clone();
    app.at_end(move || _ = fs::write(at.join("at-end"), ""));
    let (hand, file, slow, upload, show) =
        (app.clone(), app.clone(), app.clone(), app.clone(), app);
    Router::new()
        .route(
            "/panic",
            any(async || -> StatusCode { panic!("asked for\nin two lines") }),
        )
        .route(
            "/panic-in-work",
            any(async || web::work(|| -> Result<(), _> { panic!("asked for") }).await),
        )
        .route(
            "/refused",
            any(async || {
                web::work(|| Err::<(), _>(Refused::new(StatusCode::CONFLICT, "No."))).await
            }),
        )
        .route(
            "/stuck/{how}",
            any(async |Part(how): Part<String>| {
                let sleep = || sleep(Duration::from_secs(60));
                if how == "all" {
                    sleep(); // the one thread
                }
                let _ = web::work(move || {
                    sleep();
                    Ok(())
                })
                .await;
            }),
        )
        .route(
            "/slow",
            any(async move || {
                let done = web::work(move || {
                    fs::write(slow.hello.config_dir.join("slow-begun"), "").unwrap();
                    sleep(Duration::from_millis(300));
                    fs::write(slow.hello.config_dir.join("slow-done"), "").unwrap();
                    Ok("slow")
                });
                done.await
            }),
        )
        .route(
            "/file",
            any(async move || {
                let n = web::work(move || {
                    let path = file.hello.config_dir.join("song");
                    let song = File::open(path).unwrap();
                    Ok(file.link.hand_over(&song).unwrap())
                });
                n.await.map(|n| n.to_string())
            }),
        )
        .route(
            "/flood", // files until the link is full
            any(async move || {
                let text = web::work(move || {
                    let null = File::open("/dev/null").unwrap();
                    loop {
                        let start = Instant::now();
                        if let Err(e) = hand.link.hand_over(&null) {
                            return Ok(format!("{:?} {}", e.kind(), start.elapsed().as_millis()));
                        }
                    }
                });
                text.await
            }),
        )
        .route(
            "/upload",
            any(async move |request: Request| {
                let _file = Leftover::new(&upload, "half");
                let mut body = pin!(request.into_body());
                let mut n = 0;
                while let Some(piece) =
                    std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await
                {
                    let Ok(piece) = piece else {
                        return "cut".into();
                    };
                    n += piece.data_ref().map_or(0, Bytes::len);
                }
                n.to_string()
            }),
        )
        .route("/events", any(async || Body::new(Events::default())))
        .route(
            "/show",
            any(async move || {
                let h = &show.hello;
                let input = fs::read_link("/proc/self/fd/0").unwrap();
                format!(
                    "{:?} {:?} {} {} {} {:?} {:?} quiet={} input={}",
                    h.config_dir,
                    h.roots,
                    h.show_hidden,
                    h.read_only,
                    h.max_upload_mb,
                    h.files,
                    h.media,
                    show.quiet(),
                    input.display()
                )
                .into_response()
            }),
        )
}

/// One event each 200 ms, 3 of them.
#[derive(Default)]
struct Events(u32, Option<Pin<Box<tokio::time::Sleep>>>);

impl hyper::body::Body for Events {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.0 == 3 {
            return Poll::Ready(None);
        }
        let pause = || Box::pin(tokio::time::sleep(Duration::from_millis(200)));
        if self
            .1
            .get_or_insert_with(pause)
            .as_mut()
            .poll(cx)
            .is_pending()
        {
            return Poll::Pending;
        }
        self.1 = None;
        self.0 += 1;
        Poll::Ready(Some(Ok(Frame::data(
            format!("data: {}\n\n", self.0).into(),
        ))))
    }
}

fn open_files(go: &Go) -> usize {
    fs::read_dir(format!("/proc/{}/fd", go.child.id()))
        .unwrap()
        .count()
}

#[test]
fn hello_ready_and_a_request() {
    let t = Folder::new();
    let go = ready(&t);
    assert_eq!(go.get("/ping"), (200, "ok\n".into()));
    assert_eq!(go.get("/nothing"), (404, "404 page not found\n".into()));
    let dir = t.0.to_str().unwrap();
    let want = format!(
        r#""{dir}" ["{dir}/a", "{dir}/b"] true false 512 "/data" "/run/media" quiet=false input=/dev/null"#
    );
    assert_eq!(go.get("/show"), (200, want));
    let mut one = go.connect(); // one connection, many requests
    for _ in 0..3 {
        assert_eq!(get_on(&mut one, "/ping").0, 200);
    }
    assert_eq!(go.get("/refused"), (409, "No.\n".into()));
}

#[test]
fn quiet_until_told() {
    let t = Folder::new();
    let go = Go::new(part(), &t.0);
    go.send(&hello(&t.0, true), &[]);
    go.want_ready(READY);
    assert!(go.get("/show").1.contains("quiet=true"));
    go.send(r#"{"quiet":false}"#, &[]);
    assert!(go.get("/show").1.contains("quiet=false"));
}

#[test]
fn bad_messages_are_logged_and_ignored() {
    let t = Folder::new();
    let go = ready(&t);
    go.get("/ping");
    let before = open_files(&go);
    let null = File::open("/dev/null").unwrap();
    let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let conn = r#"{"conn":true}"#;
    let long = format!(r#"{{"quiet":true,"x":"{}"}}"#, "x".repeat(70_000));
    for (text, with) in [
        (r#"{"conn":tr"#, vec![]),
        ("[]", vec![]),
        ("{}", vec![]),
        (r#"{"new":1}"#, vec![]),
        (r#"{"quiet":1}"#, vec![]),
        (r#"{"quiet":true,"conn":true}"#, vec![]),
        (long.as_str(), vec![]),
        (conn, vec![]),
        (r#"{"conn":false}"#, vec![a.as_fd()]),
        (r#"{"quiet":true}"#, vec![a.as_fd()]),
        (conn, vec![a.as_fd(); 2]),
        (conn, vec![a.as_fd(); 200]),
        (conn, vec![null.as_fd()]),
        (conn, vec![tcp.as_fd()]),
        (conn, vec![go.link.as_ref().unwrap().as_fd()]),
    ]
    .iter()
    .map(|(text, with)| (*text, with))
    {
        let lines = go.log().lines().count();
        go.send(text, with);
        until("a line in the log", || go.log().lines().count() > lines);
        assert_eq!(go.get("/ping").0, 200, "after {:.40}", text);
        assert_eq!(go.log().lines().count(), lines + 1, "{}", go.log());
    }
    go.send_bytes(b"\xff\xfe", &[]);
    assert!(go.get("/show").1.contains("quiet=false"));
    until("all closed", || open_files(&go) <= before);
}

#[test]
fn a_wrong_hello_ends_it() {
    let t = Folder::new();
    let good = hello(&t.0, false);
    for bad in [
        good.replace("\"media\"", "\"other\""),
        good.replace("512", "\"512\""),
        good.replace("\"config_dir\":\"", "\"config_dir\":\"x"),
    ] {
        let mut go = Go::new(part(), &t.0);
        go.send(r#"{"new":1}"#, &[]); // before hello too
        go.send(&bad, &[]);
        assert_eq!(go.want_end(SOON * 2).code(), Some(1), "{bad}");
        assert!(go.log().contains("hello"), "{}", go.log());
    }
    let mut go = Go::new(part(), &t.0);
    go.link = None;
    go.want_end(SOON * 2);
    // roots of an empty hack.json, and a field of a later version
    let go = Go::new(part(), &t.0);
    let (from, to) = (good.find("[").unwrap(), good.find("]").unwrap());
    go.send(
        &format!("{}null,\"new\":1{}", &good[..from], &good[to + 1..]),
        &[],
    );
    go.want_ready(READY);
}

#[test]
fn hands_over_files() {
    let t = Folder::new();
    fs::write(t.0.join("song"), "la la").unwrap();
    let go = ready(&t);
    let mut numbers = Vec::new();
    for _ in 0..3 {
        let (status, n) = go.get("/file");
        assert_eq!(status, 200);
        let (text, mut with) = go.receive().unwrap();
        assert_eq!(text, format!(r#"{{"file":{n}}}"#));
        assert_eq!(with.len(), 1);
        let mut song = String::new();
        File::from(with.remove(0))
            .read_to_string(&mut song)
            .unwrap();
        assert_eq!(song, "la la");
        assert!(!numbers.contains(&n));
        numbers.push(n);
    }
}

#[test]
fn a_full_link_blocks_nobody() {
    let t = Folder::new();
    let go = ready(&t);
    let mut flood = go.connect();
    write!(flood, "GET /flood HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    sleep(Duration::from_millis(500));
    let start = Instant::now();
    assert_eq!(go.get("/ping").0, 200);
    assert!(start.elapsed() < Duration::from_millis(400));
    let (_, said) = answer(&mut flood);
    let (kind, took) = said.split_once(' ').unwrap();
    assert_eq!(kind, "TimedOut");
    assert!((900..2000).contains(&took.parse().unwrap()), "{took} ms");
}

#[test]
fn ends_with_the_link() {
    for stuck in ["", "/stuck/work", "/stuck/all"] {
        let t = Folder::new();
        let mut go = ready(&t);
        let mut held = go.connect();
        if !stuck.is_empty() {
            write!(held, "GET {stuck} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            sleep(Duration::from_millis(300));
        }
        go.link = None;
        let start = Instant::now();
        assert_eq!(go.want_end(SOON).code(), Some(0), "{stuck}");
        println!("{stuck:12} ended after {:?}", start.elapsed());
        assert!(t.0.join("at-end").exists(), "{stuck}");
    }
}

#[test]
fn go_gone_in_the_middle() {
    let t = Folder::new();
    let mut go = ready(&t);
    let mut upload = go.connect();
    write!(
        upload,
        "POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nhalf"
    )
    .unwrap();
    let mut slow = go.connect();
    write!(slow, "GET /slow HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let there = |name: &str| t.0.join(name).exists();
    until("both run", || there("half") && there("slow-begun"));
    go.link = None; // connections are still open: only the link counts
    go.want_end(SOON);
    assert!(!there("half"), "leftover");
    assert!(there("slow-done"), "short work ends well");
}

#[test]
fn a_gone_client_ends_its_upload_but_no_work() {
    let t = Folder::new();
    let go = ready(&t);
    let there = |name: &str| t.0.join(name).exists();
    let mut upload = go.connect();
    write!(
        upload,
        "POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nhalf"
    )
    .unwrap();
    until("begun", || there("half"));
    drop(upload);
    until("removed", || !there("half"));
    let mut slow = go.connect();
    write!(slow, "GET /slow HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    until("begun", || there("slow-begun"));
    drop(slow);
    until("done", || there("slow-done"));
}

#[test]
fn a_panic_is_an_error_of_one_request() {
    let t = Folder::new();
    let go = ready(&t);
    let bug = "Push Manager has a bug here, see its log\n";
    for path in ["/panic", "/panic-in-work"] {
        let lines = go.log().lines().count();
        let mut stream = go.connect();
        assert_eq!(get_on(&mut stream, path), (500, bug.into()));
        assert_eq!(get_on(&mut stream, "/ping").0, 200); // same connection
        let log = go.log();
        assert_eq!(log.lines().count(), lines + 1, "{log}");
        let last = log.lines().last().unwrap();
        assert!(
            last.contains("Z parts: panic") && last.contains("asked for"),
            "{last}"
        );
    }
}

#[test]
fn many_connections_at_once() {
    let t = Folder::new();
    let go = ready(&t);
    let before = open_files(&go);
    let mut all: Vec<_> = (0..200).map(|_| go.connect()).collect();
    for stream in &mut all {
        write!(stream, "GET /slow HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    }
    let start = Instant::now();
    assert_eq!(go.get("/ping").0, 200);
    assert!(start.elapsed() < Duration::from_millis(400), "ping waits");
    for stream in &mut all {
        assert_eq!(answer(stream), (200, "slow".into()));
    }
    drop(all);
    until("all closed", || open_files(&go) <= before);
}

#[test]
fn no_more_files_is_not_the_end() {
    let t = Folder::new();
    let go = ready(&t);
    let pid = Pid::from_raw(go.child.id() as i32);
    let mut limit = rustix::process::getrlimit(Resource::Nofile);
    limit.current = Some(30);
    rustix::process::prlimit(pid, Resource::Nofile, limit).unwrap();
    let all: Vec<_> = (0..60).map(|_| go.connect()).collect();
    until("a line in the log", || go.log().contains("conn"));
    drop(all);
    until("answers again", || {
        let mut stream = go.connect();
        write!(stream, "GET /ping HTTP/1.1\r\nHost: x\r\n\r\n").is_ok()
            && stream.read(&mut [0; 9]).is_ok_and(|n| n > 0)
    });
}

#[test]
fn bodies_go_through_as_they_come() {
    let t = Folder::new();
    let go = ready(&t);
    let mut stream = go.connect();
    write!(stream, "GET /events HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let (mut seen, start) = (String::new(), Instant::now());
    for n in 1..=3 {
        while !seen.contains(&format!("data: {n}")) {
            let mut one = [0];
            stream.read_exact(&mut one).unwrap();
            seen.push(one[0].into());
        }
        let took = start.elapsed().as_millis() as u64;
        assert!((n * 200..n * 200 + 150).contains(&took), "{n}: {took} ms");
    }
    let mut up = go.connect();
    let (piece, times) = (vec![7; 1 << 20], 200);
    write!(
        up,
        "POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
        times << 20
    )
    .unwrap();
    for _ in 0..times {
        up.write_all(&piece).unwrap();
    }
    assert_eq!(answer(&mut up), (200, (times << 20).to_string()));
    let status = fs::read_to_string(format!("/proc/{}/status", go.child.id())).unwrap();
    let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
    println!("peak after 200 MB up: {}", peak.unwrap().trim());
}

#[test]
fn the_next_one_waits_for_the_folder() {
    let t = Folder::new();
    let mut first = ready(&t);
    let mut second = Go::start(part(), &t.0);
    sleep(Duration::from_millis(500));
    assert!(second.child.try_wait().unwrap().is_none());
    kill_process(Pid::from_child(&first.child), Signal::KILL).unwrap();
    first.child.wait().unwrap();
    second.want_ready(READY);

    let mut third = Go::start(part(), &t.0);
    let start = Instant::now();
    assert_eq!(third.want_end(SOON * 5).code(), Some(1));
    assert!(start.elapsed() > SOON * 2);
    assert!(third.log().contains("files-tmp"), "{}", third.log());

    let mut fourth = Go::start(part(), &t.0); // Go ends while it waits
    sleep(Duration::from_millis(300));
    fourth.link = None;
    fourth.want_end(SOON);
    assert_eq!(second.get("/ping").0, 200);
}

#[test]
fn leftovers_go_and_nothing_else() {
    let t = Folder::new();
    let (tmp, keep) = (t.0.join("files-tmp"), t.0.join("keep"));
    fs::create_dir_all(tmp.join("copy/deep")).unwrap();
    fs::create_dir(&keep).unwrap();
    for file in [tmp.join("half"), tmp.join("copy/deep/x"), keep.join("song")] {
        fs::write(file, "x").unwrap();
    }
    symlink(&keep, tmp.join("link")).unwrap();
    symlink(&keep, tmp.join("copy/link")).unwrap();
    let go = ready(&t);
    until("empty", || fs::read_dir(&tmp).unwrap().count() == 0);
    assert!(keep.join("song").exists());
    let mode = fs::metadata(&tmp).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o700);
    drop(go);

    // a link instead of the folder: nothing of ours goes there
    fs::remove_dir(&tmp).unwrap();
    symlink(&keep, &tmp).unwrap();
    assert_eq!(Go::start(part(), &t.0).want_end(SOON).code(), Some(1));
    assert!(keep.join("song").exists());
}

#[test]
fn sleeps_while_nobody_asks() {
    let t = Folder::new();
    let go = ready(&t);
    let _idle = go.connect();
    go.get("/slow");
    sleep(Duration::from_secs(12)); // the thread for blocking code ends after 10 s
    let switches = || -> Vec<String> {
        let tasks = fs::read_dir(format!("/proc/{}/task", go.child.id())).unwrap();
        tasks
            .map(|task| {
                let status = task.unwrap().path().join("status");
                let status = fs::read_to_string(status).unwrap();
                status.lines().filter(|l| l.contains("_switches")).collect()
            })
            .collect()
    };
    let before = switches();
    sleep(Duration::from_secs(5));
    assert_eq!(switches(), before);
}
