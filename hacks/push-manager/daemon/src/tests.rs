//! The frame, seen from outside: this test program starts itself again as the worker, with routes made
//! for the tests.

pub mod go;
mod old_link;
pub mod part;
pub mod worker;

use crate::link::Turn;
use crate::owner::Owner;
use crate::run::Stop;
use crate::web::{self, App, Refused};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as Part, Request};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::any;
use go::{Folder, answer, get_on, hello, until};
use hyper::body::{Body as _, Frame};
use rustix::process::{Pid, Resource, Signal, kill_process};
use std::fs::{self, DirBuilder, File};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, chown, symlink};
use std::os::unix::process::CommandExt;
use std::pin::{Pin, pin};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::task::{Context, Poll};
use std::thread::sleep;
use std::time::{Duration, Instant};
use worker::Worker;

const SOON: Duration = Duration::from_secs(1);

/// Not a test: the worker, started by `part()`.
#[test]
#[ignore = "the others start it"]
fn started_part() {
    worker::begin(routes)
}

fn part() -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg0("pm-parts")
        .args(["--exact", "tests::started_part", "--ignored", "--nocapture"]);
    command
}

fn start(t: &Folder) -> Worker {
    Worker::start(part(), &t.0, &hello(&t.0, false))
}

/// It may also end, or wait.
fn try_start(command: Command, t: &Folder) -> Worker {
    Worker::spawn(command, &t.0, &hello(&t.0, false))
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

/// Work runs until the test makes this file.
fn wait_for(app: &App, name: &str) {
    let file = app.hello.config_dir.join(name);
    until(name, || file.exists());
}

fn more_routes(app: Arc<App>) -> Router {
    let dir = app.hello.config_dir.clone();
    let mark = move |name: &str| {
        let file = dir.join(name);
        move || fs::write(file, "").unwrap()
    };
    let (held, begun, all) = (app.clone(), app.clone(), app.clone());
    let late = app;
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    Router::new()
        .route(
            "/held", // a thread, until the file "go" is there
            any(async move || {
                let done = web::work(move || {
                    PEAK.fetch_max(RUNS.fetch_add(1, SeqCst) + 1, SeqCst);
                    wait_for(&held, "go");
                    RUNS.fetch_sub(1, SeqCst);
                    Ok(PEAK.load(SeqCst).to_string())
                });
                done.await
            }),
        )
        .route(
            "/begun", // a line for each that begins, then 300 ms
            any(async move || {
                let done = web::work(move || {
                    let file = begun.hello.config_dir.join("begun");
                    let mut file = File::options()
                        .append(true)
                        .create(true)
                        .open(file)
                        .unwrap();
                    file.write_all(b"x\n").unwrap();
                    sleep(Duration::from_millis(300));
                    Ok("")
                });
                // on its own: connections are dropped at the end, this is not
                tokio::spawn(done).await.unwrap()
            }),
        )
        .route(
            "/at-end", // what can go wrong there. mark() is what must run
            any(async move || {
                drop(all.at_end(mark("taken-back")));
                for f in [
                    all.at_end(mark("end-1")),
                    all.at_end(|| panic!("asked for")),
                    all.at_end(|| sleep(Duration::from_secs(60))),
                    all.at_end(mark("end-2")),
                ] {
                    std::mem::forget(f);
                }
                let _ = web::work(move || {
                    wait_for(&late, "end-2");
                    let late_mark = late.hello.config_dir.join("late");
                    let _late = late.at_end(move || fs::write(late_mark, "").unwrap());
                    Ok(())
                })
                .await;
            }),
        )
        .route(
            "/children", // descriptors of a program that we start
            any(async || {
                let done = web::work(|| {
                    let ls = Command::new("ls").args(["-l", "/proc/self/fd"]).output();
                    Ok(String::from_utf8(ls.unwrap().stdout).unwrap())
                });
                done.await
            }),
        )
        .route(
            "/down/{mb}",
            any(async |Part(mb): Part<usize>| Body::new(Zeros(mb * 16))),
        )
}

/// So many pieces of 64 KiB, as a ZIP sends them.
struct Zeros(usize);

impl hyper::body::Body for Zeros {
    type Data = Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.0 == 0 {
            return Poll::Ready(None);
        }
        self.0 -= 1;
        Poll::Ready(Some(Ok(Frame::data(vec![0; 64 << 10].into()))))
    }
}

fn routes(app: Arc<App>) -> Router {
    let at = app.hello.config_dir.clone();
    std::mem::forget(app.at_end(move || _ = fs::write(at.join("at-end"), "")));
    let more = more_routes(app.clone()).merge(plugin_routes(app.clone()));
    if app.hello.config_dir.join("wants-new").exists() {
        let tmp = app.tmp().as_raw_fd(); // first moment that a slice can make a file there
        fs::write(format!("/proc/self/fd/{tmp}/new"), "").unwrap();
    }
    let (hand, file, slow, upload, show) =
        (app.clone(), app.clone(), app.clone(), app.clone(), app);
    more.route(
        "/panic",
        any(async || -> StatusCode { panic!("asked for\nin two lines") }),
    )
    .route(
        "/panic-in-work",
        any(async || web::work(|| -> Result<(), _> { panic!("asked for") }).await),
    )
    .route(
        "/refused",
        any(async || web::work(|| Err::<(), _>(Refused::new(StatusCode::CONFLICT, "No."))).await),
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
                Ok(file.link.hand_over(&song).unwrap().unwrap())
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
            while let Some(piece) = std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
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
            format!(
                "{:?} {:?} {} {} {} {:?} {:?} quiet={}",
                h.config_dir,
                h.roots,
                h.show_hidden,
                h.read_only,
                h.max_upload_mb,
                h.files,
                h.media,
                show.quiet(),
            )
            .into_response()
        }),
    )
}

/// Turns and downloads. The answer says how it went.
fn plugin_routes(app: Arc<App>) -> Router {
    let owner = Owner::new(&app);
    if let Some(owner) = &owner {
        owner.started(Ok(()));
    }
    let (turn, fetch, newest) = (app.clone(), app.clone(), app.clone());
    Router::new()
        .route(
            "/turn/{how}",
            any(async move |Part(how): Part<String>| {
                let done = web::work(move || {
                    let held = turn.link.turn(Turn::Job)?;
                    if how == "panic" {
                        panic!("asked for");
                    }
                    if how == "long" {
                        wait_for(&turn, "go");
                    }
                    drop(held);
                    Ok(format!("open={}", turn.link.open()))
                });
                tokio::spawn(done).await.unwrap()
            }),
        )
        .route(
            "/own",
            any(async move || {
                let owner = owner.clone().unwrap();
                web::work(move || {
                    let refuse = |now: &_| Refused::new(StatusCode::CONFLICT, format!("{now:?}"));
                    owner.begin(Turn::Change, refuse).map(|_| "changed")
                })
                .await
            }),
        )
        .route(
            "/fetch/{how}",
            any(async move |Part(how): Part<String>| {
                web::work(move || {
                    let (stop, start) = (Stop::default(), Instant::now());
                    let link = &fetch.link;
                    let mut from = link.fetch("https://a.b/c", 5, &stop).unwrap();
                    let mut got = Vec::new();
                    if how == "stop" {
                        std::thread::spawn(move || {
                            sleep(Duration::from_millis(100));
                            stop.stop();
                        });
                    }
                    let read = if how == "drop" {
                        from.read_exact(&mut [0]).map(|()| 1)
                    } else {
                        from.read_to_end(&mut got)
                    };
                    if how == "drop" {
                        return Ok("dropped".into());
                    }
                    let read = read.map_err(|e| e.to_string());
                    let quick = start.elapsed() < Duration::from_millis(300);
                    Ok(format!("{read:?} quick={quick}"))
                })
                .await
            }),
        )
        .route(
            "/newest",
            any(async move || newest.link.newest(&["Vital".into()])),
        )
        .route(
            "/plugins",
            any(async move || {
                let h = &app.hello;
                let folder = h.plugins.as_ref().map(|p| p.push_display.clone());
                let owns = (h.owns("plugins"), h.owns("files"));
                format!("{owns:?} {folder:?} {:?} {:?}", h.recipes, h.environment)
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

fn open_files(worker: &Worker) -> usize {
    fs::read_dir(format!("/proc/{}/fd", worker.child.id()))
        .unwrap()
        .count()
}

#[test]
fn hello_ready_and_a_request() {
    let t = Folder::new();
    let worker = start(&t);
    assert_eq!(worker.get("/api/status").0, 200);
    assert_eq!(worker.get("/ping").0, 404); // only for us
    assert_eq!(worker.get("/nothing"), (404, "404 page not found\n".into()));
    let dir = t.0.to_str().unwrap();
    let want = format!(
        r#""{dir}" ["{dir}/a", "{dir}/b"] true false 512 "/data" "/run/media" quiet=false"#
    );
    assert_eq!(worker.get("/show"), (200, want));
    let mut one = worker.connect(); // one connection, many requests
    for _ in 0..3 {
        assert_eq!(get_on(&mut one, "/api/status").0, 200);
    }
    assert_eq!(worker.get("/refused"), (409, "No.\n".into()));
    write!(
        one,
        "GET /refused HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut all = String::new();
    one.read_to_string(&mut all).unwrap();
    for header in [
        "x-content-type-options: nosniff",
        "content-type: text/plain; charset=utf-8",
    ] {
        assert!(all.contains(header), "{all}");
    }
}

#[test]
fn quiet_until_told() {
    let t = Folder::new();
    let worker = Worker::start(part(), &t.0, &hello(&t.0, true));
    assert!(worker.get("/show").1.contains("quiet=true"));
    worker.loud();
    until("told", || worker.get("/show").1.contains("quiet=false"));
}

#[test]
fn ends_when_the_watcher_asks() {
    for stuck in ["", "/stuck/work"] {
        let t = Folder::new();
        let mut worker = start(&t);
        let mut held = worker.connect();
        if !stuck.is_empty() {
            write!(held, "GET {stuck} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            sleep(Duration::from_millis(300));
        }
        worker.end();
        let start = Instant::now();
        assert_eq!(worker.want_end(SOON).code(), Some(0), "{stuck}");
        println!("{stuck:12} ended after {:?}", start.elapsed());
        assert!(t.0.join("at-end").exists(), "{stuck}");
    }
}

#[test]
fn go_gone_in_the_middle() {
    let t = Folder::new();
    let mut worker = start(&t);
    let mut upload = worker.connect();
    write!(
        upload,
        "POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nhalf"
    )
    .unwrap();
    let mut slow = worker.connect();
    write!(slow, "GET /slow HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let there = |name: &str| t.0.join(name).exists();
    until("both run", || there("half") && there("slow-begun"));
    worker.end(); // connections are still open: only the link counts
    worker.want_end(SOON);
    assert!(!there("half"), "leftover");
    assert!(there("slow-done"), "short work ends well");
}

#[test]
fn a_gone_client_ends_its_upload_but_no_work() {
    let t = Folder::new();
    let worker = start(&t);
    let there = |name: &str| t.0.join(name).exists();
    let mut upload = worker.connect();
    write!(
        upload,
        "POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nhalf"
    )
    .unwrap();
    until("begun", || there("half"));
    drop(upload);
    until("removed", || !there("half"));
    let mut slow = worker.connect();
    write!(slow, "GET /slow HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    until("begun", || there("slow-begun"));
    drop(slow);
    until("done", || there("slow-done"));
}

#[test]
fn a_panic_is_an_error_of_one_request() {
    let t = Folder::new();
    let worker = start(&t);
    let bug = "Push Manager has a bug here, see its log\n";
    for path in ["/panic", "/panic-in-work"] {
        let panics = || {
            worker
                .log()
                .lines()
                .filter(|l| l.contains("panic: "))
                .count()
        };
        let before = panics();
        let mut stream = worker.connect();
        assert_eq!(get_on(&mut stream, path), (500, bug.into()));
        assert_eq!(get_on(&mut stream, "/api/status").0, 200); // same connection
        assert_eq!(panics(), before + 1);
        let log = worker.log();
        let last = log.lines().rfind(|l| l.contains("panic: ")).unwrap();
        assert!(
            last.contains("Z parts: panic") && last.contains("asked for"),
            "{last}"
        );
    }
}

#[test]
fn many_connections_at_once() {
    let t = Folder::new();
    let worker = start(&t);
    let before = open_files(&worker);
    let mut all: Vec<_> = (0..200).map(|_| worker.connect()).collect();
    for stream in &mut all {
        write!(stream, "GET /slow HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    }
    let start = Instant::now();
    assert_eq!(worker.get("/api/status").0, 200);
    assert!(start.elapsed() < SOON, "ping waits"); // all need 2.7 s
    for stream in &mut all {
        assert_eq!(answer(stream), (200, "slow".into()));
    }
    drop(all);
    until("all closed", || open_files(&worker) <= before);
}

#[test]
fn no_more_files_is_not_the_end() {
    let t = Folder::new();
    let worker = start(&t);
    let pid = Pid::from_raw(worker.child.id() as i32);
    let mut limit = rustix::process::getrlimit(Resource::Nofile);
    limit.current = Some(30);
    rustix::process::prlimit(pid, Resource::Nofile, limit).unwrap();
    let all: Vec<_> = (0..60).map(|_| worker.connect()).collect();
    until("a line in the log", || worker.log().contains("accept: "));
    drop(all);
    until("answers again", || {
        let mut stream = worker.connect();
        write!(stream, "GET /api/status HTTP/1.1\r\nHost: x\r\n\r\n").is_ok()
            && stream.read(&mut [0; 9]).is_ok_and(|n| n > 0)
    });
}

#[test]
fn bodies_go_through_as_they_come() {
    let t = Folder::new();
    let worker = start(&t);
    let mut stream = worker.connect();
    write!(stream, "GET /events HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let (mut seen, start) = (String::new(), Instant::now());
    for n in 1..=3 {
        while !seen.contains(&format!("data: {n}")) {
            let mut one = [0];
            stream.read_exact(&mut one).unwrap();
            seen.push(one[0].into());
        }
        let took = start.elapsed().as_millis() as u64;
        assert!((n * 200..n * 200 + 350).contains(&took), "{n}: {took} ms");
    }
    let peak = || {
        let status = fs::read_to_string(format!("/proc/{}/status", worker.child.id())).unwrap();
        let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
        let peak = peak.unwrap().trim().trim_end_matches(" kB");
        peak.parse::<u32>().unwrap()
    };
    let before = peak(); // most of it is the program with all tests in it
    let mut up = worker.connect();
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
    let more = peak() - before;
    assert!(more < 3_000, "{more} kB on top of {before} kB, for 200 MB");
}

#[test]
fn the_next_one_waits_for_the_folder() {
    let t = Folder::new();
    let mut first = start(&t);
    let mut second = try_start(part(), &t);
    sleep(Duration::from_millis(500));
    assert!(second.child.try_wait().unwrap().is_none());
    kill_process(Pid::from_child(&first.child), Signal::KILL).unwrap();
    first.child.wait().unwrap();
    second.want_ready();

    let mut third = try_start(part(), &t);
    let start = Instant::now();
    assert_eq!(third.want_end(SOON * 5).code(), Some(3)); // the watcher does not count it
    assert!((1500..3200).contains(&start.elapsed().as_millis()));
    assert!(!third.log().contains("ends:"), "{}", third.log()); // the watcher says it, not each time

    let mut fourth = try_start(part(), &t); // asked to end while it waits
    sleep(Duration::from_millis(300));
    fourth.end();
    fourth.want_end(SOON * 3);
    assert_eq!(second.get("/api/status").0, 200);
}

#[test]
fn leftovers_go_and_nothing_else() {
    let t = Folder::new();
    let (tmp, keep) = (t.0.join("files-tmp"), t.0.join("keep"));
    DirBuilder::new().mode(0o755).create(&tmp).unwrap(); // not ours: another umask
    fs::create_dir_all(tmp.join("copy/deep")).unwrap();
    fs::create_dir(&keep).unwrap();
    for file in [tmp.join("half"), tmp.join("copy/deep/x"), keep.join("song")] {
        fs::write(file, "x").unwrap();
    }
    symlink(&keep, tmp.join("link")).unwrap();
    symlink(&keep, tmp.join("copy/link")).unwrap();
    let worker = start(&t);
    until("empty", || fs::read_dir(&tmp).unwrap().count() == 0);
    assert!(keep.join("song").exists());
    let mode = fs::metadata(&tmp).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o700);
    drop(worker);

    // a link instead of the folder: nothing of ours goes there
    fs::remove_dir(&tmp).unwrap();
    symlink(&keep, &tmp).unwrap();
    assert_eq!(try_start(part(), &t).want_end(SOON).code(), Some(1));
    assert!(keep.join("song").exists());
}

#[test]
fn sleeps_while_nobody_asks() {
    let t = Folder::new();
    let worker = start(&t);
    let _idle = worker.connect();
    worker.get("/slow");
    sleep(Duration::from_secs(12)); // the thread for blocking code ends after 10 s
    let switches = || -> Vec<String> {
        let tasks = fs::read_dir(format!("/proc/{}/task", worker.child.id())).unwrap();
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

fn begin(worker: &Worker, path: &str) -> TcpStream {
    let mut stream = worker.connect();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    stream
}

/// A line of /proc/<pid>/status, in kB.
fn memory(worker: &Worker, line: &str) -> usize {
    let status = fs::read_to_string(format!("/proc/{}/status", worker.child.id())).unwrap();
    let found = status.lines().find_map(|l| l.strip_prefix(line)).unwrap();
    let found = found.trim_start_matches(':').trim();
    found.trim_end_matches(" kB").parse().unwrap()
}

#[test]
fn no_work_begins_after_the_end() {
    let t = Folder::new();
    let mut worker = start(&t);
    let _all: Vec<_> = (0..60).map(|_| begin(&worker, "/begun")).collect();
    let begun = || fs::read(t.0.join("begun")).map_or(0, |all| all.len() / 2);
    until("24 begun", || begun() == 24);
    worker.end();
    worker.want_end(SOON);
    assert_eq!(begun(), 24);
}

#[test]
fn threads_have_a_limit_and_who_waits_too_long_never_begins() {
    let t = Folder::new();
    let worker = start(&t);
    let mut held: Vec<_> = (0..24).map(|_| begin(&worker, "/held")).collect();
    sleep(Duration::from_millis(300));
    let start = Instant::now();
    let mut late = begin(&worker, "/slow");
    assert_eq!(worker.get("/api/status").0, 200);
    let busy = "Push Manager is busy. Try again in a moment.\n";
    assert_eq!(answer(&mut late), (503, busy.into()));
    let took = start.elapsed().as_millis();
    assert!((3900..6000).contains(&took), "{took} ms"); // 4 s in tests
    let mut soon = begin(&worker, "/held"); // waits, but not too long
    fs::write(t.0.join("go"), "").unwrap();
    held.iter_mut().for_each(|one| _ = answer(one));
    assert_eq!(answer(&mut soon), (200, "24".into())); // most at once
    assert_eq!(worker.get("/held"), (200, "24".into()));
    sleep(Duration::from_millis(200));
    assert!(!t.0.join("slow-begun").exists());
}

#[test]
fn at_the_end_each_function_runs() {
    let t = Folder::new();
    let mut worker = start(&t);
    let _open = begin(&worker, "/at-end");
    sleep(Duration::from_millis(300));
    worker.end();
    assert_eq!(worker.want_end(SOON).code(), Some(0));
    for name in ["at-end", "end-1", "end-2", "late"] {
        assert!(t.0.join(name).exists(), "{name}: {}", worker.log());
    }
    assert!(!t.0.join("taken-back").exists());
}

#[test]
fn the_end_leaves_no_half_upload() {
    let t = Folder::new();
    let mut worker = start(&t);
    let mut upload = worker.connect();
    write!(
        upload,
        "POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nhalf"
    )
    .unwrap();
    let there = |name: &str| t.0.join(name).exists();
    until("begun", || there("half"));
    kill_process(Pid::from_child(&worker.child), Signal::TERM).unwrap();
    assert_eq!(worker.want_end(SOON).code(), Some(0));
    assert!(there("at-end") && !there("half"));
}

#[test]
fn started_programs_get_nothing_of_ours() {
    let t = Folder::new();
    let worker = start(&t);
    let _others: Vec<_> = (0..5).map(|_| worker.connect()).collect();
    let (status, list) = worker.get("/children");
    assert!(status == 200 && list.contains(" 0 -> /dev/null"), "{list}");
    assert!(!list.contains("socket:"), "{list}");
    assert!(!list.contains("files-tmp"), "{list}");
}

#[test]
fn new_files_are_no_leftovers() {
    let t = Folder::new();
    let tmp = t.0.join("files-tmp");
    DirBuilder::new().mode(0o755).create(&tmp).unwrap();
    fs::write(tmp.join("old"), "").unwrap();
    fs::write(t.0.join("wants-new"), "").unwrap();
    let _go = start(&t);
    until("old one gone", || !tmp.join("old").exists());
    sleep(Duration::from_millis(100));
    assert!(tmp.join("new").exists());
}

#[test]
fn a_folder_with_wrong_rights_is_repaired() {
    let t = Folder::new();
    let tmp = t.0.join("files-tmp");
    fs::create_dir(&tmp).unwrap();
    for (owner, mode) in [(0, 0o777), (1000, 0o700), (1000, 0o2775), (1000, 0)] {
        fs::write(tmp.join("old"), "").unwrap();
        chown(&tmp, Some(owner), Some(owner)).expect("needs root");
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).unwrap();
        let worker = start(&t);
        let now = fs::metadata(&tmp).unwrap();
        assert_eq!(
            (now.uid(), now.gid(), now.mode() & 0o7777),
            (0, 0, 0o700),
            "{owner} {mode:o}"
        );
        until("empty", || !tmp.join("old").exists());
        assert_eq!(worker.get("/api/status").0, 200);
    }
}

#[test]
fn what_is_no_folder_of_ours_is_refused() {
    let t = Folder::new();
    let (tmp, other) = (t.0.join("files-tmp"), t.0.join("other"));
    let refused = |command: Command, why: &str| {
        let mut worker = try_start(command, &t);
        assert_eq!(worker.want_end(SOON * 10).code(), Some(1), "{why}");
        let log = worker.log();
        assert!(log.contains("files-tmp") && log.contains(why), "{log}");
    };
    fs::write(&tmp, "").unwrap();
    refused(part(), "Not a directory");
    fs::remove_file(&tmp).unwrap();

    fs::create_dir(&other).unwrap();
    fs::write(other.join("keep"), "").unwrap();
    chown(&other, Some(1000), None).unwrap();
    symlink(&other, &tmp).unwrap();
    refused(part(), "Not a directory");
    assert!(other.join("keep").exists());
    assert_eq!(fs::metadata(&other).unwrap().uid(), 1000);
    fs::remove_file(&tmp).unwrap();

    // cannot be put right: not root, folder of root
    DirBuilder::new().mode(0o755).create(&tmp).unwrap();
    let mut command = part();
    command.uid(1000);
    refused(command, "not permitted");
}

#[test]
fn many_connections_need_little_memory() {
    let t = Folder::new();
    let worker = start(&t);
    let mut some: Vec<_> = (0..200).map(|_| worker.connect()).collect();
    let piece = vec![7; 1 << 20];
    for one in &mut some {
        write!(
            one,
            "POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 1048576\r\n\r\n"
        )
        .unwrap();
    }
    for one in &mut some {
        one.write_all(&piece).unwrap();
    }
    for one in &mut some {
        assert_eq!(answer(one).0, 200);
    }
    let uploads = memory(&worker, "VmHWM");
    let lazy: Vec<_> = (0..200).map(|_| begin(&worker, "/down/4")).collect(); // reads nothing
    sleep(SOON);
    let all = memory(&worker, "VmHWM");
    println!("most memory: {uploads} kB, then {all} kB");
    assert!(uploads < 60_000 && all < 65_000, "{uploads} {all}");
    drop((some, lazy));
}

#[test]
fn ended_connections_leave_nothing() {
    let t = Folder::new();
    let worker = start(&t);
    let many = |n| (0..n).for_each(|_| assert_eq!(worker.get("/api/status").0, 200));
    many(1000);
    let before = memory(&worker, "RssAnon");
    many(4000);
    let more = memory(&worker, "RssAnon").saturating_sub(before);
    println!("4000 more: {more} kB");
    assert!(more < 1000);
}

#[test]
fn many_headers_are_fine() {
    let t = Folder::new();
    let worker = start(&t);
    let ask = |headers: usize, size: usize| {
        let mut one = worker.connect();
        let more: String = (0..headers)
            .map(|n| format!("X-{n}: {:size$}\r\n", 1))
            .collect();
        write!(one, "GET /api/status HTTP/1.1\r\nHost: x\r\n{more}\r\n").unwrap();
        answer(&mut one).0
    };
    assert_eq!(ask(500, 1), 200);
    assert_eq!(ask(500, 100), 200); // 55 KB
    assert_eq!(ask(520, 1), 431);
    assert_eq!(worker.get("/api/status").0, 200);
}

/// Head and body from one thread, answer read by another. False: writing broke before
/// the answer was there.
fn post(worker: &Worker, head: &str, size: usize) -> (String, bool, TcpStream) {
    let mut one = worker.connect();
    let mut from = one.try_clone().unwrap();
    let broke = Arc::new(AtomicUsize::new(0));
    let (head, broken) = (head.to_string(), broke.clone());
    let writer = std::thread::spawn(move || {
        let piece = [b'x'; 32 << 10];
        let mut done = from.write_all(head.as_bytes());
        for n in (0..size).step_by(piece.len()) {
            done = done.and_then(|()| from.write_all(&piece[..piece.len().min(size - n)]));
        }
        if done.is_err() {
            broken.store(1, SeqCst);
        }
    });
    let mut said = Vec::new();
    while !said.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        match one.read(&mut byte) {
            Ok(1) => said.push(byte[0]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            _ => break,
        }
    }
    let good = broke.load(SeqCst) == 0;
    let said = String::from_utf8(said).unwrap().to_lowercase();
    if said.contains("connection: close") || good && said.is_empty() {
        let _ = one.shutdown(std::net::Shutdown::Both); // ends the writing
    }
    writer.join().unwrap();
    (said, good, one)
}

#[test]
fn an_early_answer_arrives() {
    let t = Folder::new();
    let worker = start(&t);
    for size in [
        3,
        64 << 10,
        150_000,
        256 << 10,
        300 << 10,
        1 << 20,
        50 << 20,
    ] {
        for chunked in [false, true] {
            let head = if chunked {
                // one chunk that does not end
                format!("Transfer-Encoding: chunked\r\n\r\n{:x}\r\n", size + 1)
            } else {
                format!("Content-Length: {size}\r\n\r\n")
            };
            let head = format!("POST /refused HTTP/1.1\r\nHost: x\r\n{head}");
            let mut again = 0;
            for n in 0..if chunked && size < MOST { 5 } else { 200 } {
                let (said, good, mut one) = post(&worker, &head, size);
                assert!(
                    good && said.starts_with("http/1.1 409"),
                    "{size} {n}: {good} {said}"
                );
                if !said.contains("connection: close") {
                    one.read_exact(&mut [0; 4]).unwrap(); // "No.\n"
                    assert_eq!(get_on(&mut one, "/api/status").0, 200, "{size} {n}");
                    again += 1;
                }
            }
            println!("{size} chunked={chunked}: used again {again} times");
            match size {
                3 | 65_536 if !chunked => assert!(again > 190, "{again}"),
                s if s > MOST * 2 => assert_eq!(again, 0),
                _ => {}
            }
        }
    }
    until("all closed", || open_files(&worker) < 20);
}

/// As in rest.rs.
const MOST: usize = 256 << 10;

#[test]
fn an_early_answer_does_not_wait_for_a_slow_body() {
    let t = Folder::new();
    let worker = start(&t);
    let begin = |more: &str| {
        let mut one = worker.connect();
        write!(
            one,
            "POST /refused HTTP/1.1\r\nHost: x\r\nContent-Length: 200\r\n{more}\r\n"
        )
        .unwrap();
        (one, Instant::now())
    };
    let (mut one, start) = begin("");
    one.write_all(&[7; 100]).unwrap();
    assert_eq!(answer(&mut one), (409, "No.\n".into()));
    assert!(start.elapsed() < Duration::from_millis(500));
    sleep(Duration::from_millis(300));
    one.write_all(&[7; 100]).expect("still open");
    let mut none = [0];
    assert_eq!(one.read(&mut none).unwrap(), 0); // write side is closed
    until("closed, though we do not", || {
        (&one).write_all(&[7]).is_err()
    });
    assert!(start.elapsed() > Duration::from_millis(900));

    // Expect: not asked for the body
    let (mut one, _) = begin("Expect: 100-continue\r\n");
    let mut all = String::new();
    one.read_to_string(&mut all).unwrap();
    assert!(all.starts_with("HTTP/1.1 409"), "{all}");
}

#[test]
fn a_panic_before_the_end_of_the_body_closes() {
    let t = Folder::new();
    let worker = start(&t);
    for (size, again) in [(3, true), (1 << 20, false)] {
        let head = format!("POST /panic HTTP/1.1\r\nHost: x\r\nContent-Length: {size}\r\n\r\n");
        for _ in 0..50 {
            let (said, good, _one) = post(&worker, &head, size);
            assert!(
                good && said.starts_with("http/1.1 500"),
                "{size}: {good} {said}"
            );
            assert_eq!(!said.contains("connection: close"), again, "{size}: {said}");
        }
    }
}

#[test]
fn a_head_that_is_too_long_hears_why() {
    let t = Folder::new();
    let worker = start(&t);
    for _ in 0..50 {
        let head = format!(
            "GET /api/status HTTP/1.1\r\nHost: x\r\nX-Long: {}",
            "x".repeat(1 << 20)
        );
        let (said, good, _) = post(&worker, &head, 0);
        assert!(good && said.starts_with("http/1.1 431"), "{good} {said}");
    }
}
