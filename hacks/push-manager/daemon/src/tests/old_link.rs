//! The old way: Go is in front and starts this program as its part. Goes together with link/go.rs.

#[path = "old_go.rs"]
mod old_go;

use super::go;
use super::*;
use crate::web;
use old_go::{Go, receive_on, send_on};
use std::os::fd::AsFd;

const READY: &str = r#"{"ready":["files","picture"]}"#;

/// Not a test: the Rust part, started by `part()`.
#[test]
#[ignore = "the others start it"]
fn started_part() {
    web::exit(web::run(&["files", "picture"], routes))
}

fn part() -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    let me = "tests::old_link::started_part";
    command.args(["--exact", me, "--ignored", "--nocapture"]);
    command
}

fn ready(t: &Folder) -> Go {
    let go = Go::start(part(), &t.0);
    go.want_ready(READY);
    go
}

fn open_files(go: &Go) -> usize {
    fs::read_dir(format!("/proc/{}/fd", go.child.id()))
        .unwrap()
        .count()
}

fn begin(go: &Go, path: &str) -> std::os::unix::net::UnixStream {
    let mut stream = go.connect();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    stream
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
        good.replace("mb\":512", "mb\":\"512\""), // the number alone can be in the folder too
        good.replace("\"roots\":[\"", "\"roots\":[\"x"),
        good.replace("\"config_dir\":\"", "\"config_dir\":\"x"),
    ] {
        let mut go = Go::new(part(), &t.0);
        go.send(r#"{"new":1}"#, &[]); // before hello too
        go.send(&bad, &[]);
        assert_eq!(go.want_end(SOON * 10).code(), Some(1), "{bad}");
        assert!(go.log().contains("hello"), "{}", go.log());
    }
    let mut go = Go::new(part(), &t.0);
    go.link = None;
    go.want_end(SOON * 10);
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
        numbers.push(n);
    }
    assert_eq!(numbers, ["1", "2", "3"]);
}

#[test]
fn a_full_link_blocks_nobody() {
    let t = Folder::new();
    let go = ready(&t);
    let mut flood = go.connect();
    write!(flood, "GET /flood HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    sleep(Duration::from_millis(200));
    let start = Instant::now();
    assert_eq!(go.get("/ping").0, 200);
    assert!(start.elapsed() < Duration::from_millis(600));
    let (_, said) = answer(&mut flood);
    let (kind, took) = said.split_once(' ').unwrap();
    assert_eq!(kind, "TimedOut");
    assert!((900..2000).contains(&took.parse().unwrap()), "{took} ms");
}

#[test]
fn a_turn_is_asked_for_and_given_back() {
    let t = Folder::new();
    let go = ready(&t);
    for (n, how) in [(1, "plain"), (2, "panic")] {
        let mut asks = begin(&go, &format!("/turn/{how}"));
        want(&go, &format!(r#"{{"turn":{{"n":{n},"do":"job"}}}}"#));
        go.send(&format!(r#"{{"turn":{{"n":{n},"refused":""}}}}"#), &[]);
        want(&go, &format!(r#"{{"turn_over":{{"n":{n}}}}}"#));
        let got = answer(&mut asks);
        match how {
            "plain" => assert_eq!(got, (200, "open=true".into())),
            _ => assert_eq!(got.0, 500),
        }
    }
    // no
    let mut asks = begin(&go, "/turn/plain");
    want(&go, r#"{"turn":{"n":3,"do":"job"}}"#);
    go.send(r#"{"turn":{"n":3,"refused":"An update runs."}}"#, &[]);
    assert_eq!(answer(&mut asks), (409, "An update runs.\n".into()));
    go.send(r#"{"turn":{"n":3,"refused":""}}"#, &[]);
    until("logged", || {
        go.log().contains("turn ignored: number not known")
    });
}

#[test]
fn a_late_yes_is_given_back() {
    let t = Folder::new();
    let go = ready(&t);
    let start = Instant::now();
    let mut asks = begin(&go, "/turn/plain");
    want(&go, r#"{"turn":{"n":1,"do":"job"}}"#);
    let busy = "Push Manager is busy. Try again in a moment.\n";
    assert_eq!(answer(&mut asks), (503, busy.into()));
    assert!(start.elapsed() < Duration::from_secs(3)); // 1 s here
    go.send(r#"{"turn":{"n":1,"refused":""}}"#, &[]);
    want(&go, r#"{"turn_over":{"n":1}}"#);
    // a late no: nothing to give back
    let mut asks = begin(&go, "/turn/plain");
    want(&go, r#"{"turn":{"n":2,"do":"job"}}"#);
    assert_eq!(answer(&mut asks).0, 503);
    go.send(r#"{"turn":{"n":2,"refused":"No."}}"#, &[]);
    assert_eq!(get_on(&mut asks, "/newest").0, 200);
    want(&go, r#"{"newest":["Vital"]}"#);
}

#[test]
fn the_end_of_the_link_ends_who_waits_for_a_turn() {
    let t = Folder::new();
    let mut go = ready(&t);
    let _asks = begin(&go, "/turn/plain");
    want(&go, r#"{"turn":{"n":1,"do":"job"}}"#);
    let start = Instant::now();
    go.link = None;
    // work gets 500 ms: that it ended before shows that nobody waited
    assert!(go.want_end(SOON).success());
    assert!(
        start.elapsed() < Duration::from_millis(450),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn wrong_answers_are_ignored() {
    let t = Folder::new();
    let go = ready(&t);
    for (text, why) in [
        (
            r#"{"turn":{"n":9,"refused":""}}"#,
            "turn ignored: number not known",
        ),
        (r#"{"turn":{"refused":""}}"#, "turn ignored: no number"),
        (r#"{"turn":{"n":1}}"#, "turn ignored: no text"),
        (
            r#"{"fetched":{"n":9,"error":""}}"#,
            "fetched ignored: number not known",
        ),
        (
            r#"{"fetched":{"n":1,"error":null}}"#,
            "fetched ignored: no text",
        ),
    ] {
        go.send(text, &[]);
        until(why, || go.log().contains(why));
    }
    assert_eq!(go.get("/newest").0, 200);
}

#[test]
fn one_thing_at_a_time_here_too() {
    let t = Folder::new();
    let go = Go::new(part(), &t.0);
    go.send(&with_plugins(&hello(&t.0, false)), &[]);
    go.want_ready(READY);
    let mut first = begin(&go, "/own");
    want(&go, r#"{"turn":{"n":1,"do":"change"}}"#);
    assert_eq!(go.get("/own"), (409, "Does(Change)\n".into())); // without asking Go
    go.send(r#"{"turn":{"n":1,"refused":"Go is busy."}}"#, &[]);
    assert_eq!(answer(&mut first), (409, "Go is busy.\n".into()));
    let mut next = begin(&go, "/own");
    want(&go, r#"{"turn":{"n":2,"do":"change"}}"#);
    go.send(r#"{"turn":{"n":2,"refused":""}}"#, &[]);
    want(&go, r#"{"turn_over":{"n":2}}"#);
    assert_eq!(answer(&mut next), (200, "changed".into()));
}

/// hello of a Go that knows the slice.
fn with_plugins(hello: &str) -> String {
    let more = r#""media":"/run/media","owns":["plugins"],"plugins":{"dir":"/p","vst3":"/v","library":"/l","configs":"/c","database":"/d","folders":"/f","racks":"/r","push_display":"/data/pd","backup":"/b","marker":"/m"},"recipes":[{"id":"vital"}],"environment":["RUNLEVEL=5","A=b=c"]"#;
    hello.replace(r#""media":"/run/media""#, more)
}

#[test]
fn hello_can_have_plugins() {
    let t = Folder::new();
    let all = with_plugins(&hello(&t.0, false));
    let go = Go::new(part(), &t.0);
    go.send(&all, &[]);
    go.want_ready(READY);
    let want = r#"(true, false) Some("/data/pd") [Object {"id": String("vital")}] ["RUNLEVEL=5", "A=b=c"]"#;
    assert_eq!(go.get("/plugins").1, want);
    drop(go);
    // a Go before this slice
    assert_eq!(ready(&t).get("/plugins").1, "(false, false) None [] []");
    for (good, bad, field) in [
        (r#""marker":"/m""#, r#""marker":"m""#, "plugins"),
        (r#"["plugins"]"#, r#""plugins""#, "owns"),
        (r#""A=b=c""#, "1", "environment"),
        (r#"[{"id":"vital"}]"#, "{}", "recipes"),
    ] {
        let mut go = Go::new(part(), &t.0);
        go.send(&all.replace(good, bad), &[]);
        assert_eq!(go.want_end(SOON).code(), Some(1));
        assert!(
            go.log().contains(&format!("hello: bad {field}")),
            "{}",
            go.log()
        );
    }
}

/// The next message is this one.
#[track_caller]
fn want(go: &Go, text: &str) -> Vec<std::os::fd::OwnedFd> {
    let (got, with) = go.receive().expect("no message");
    assert_eq!(got, text, "log: {}", go.log());
    with
}

/// The write end that comes with `fetch`.
#[track_caller]
fn fetch(go: &Go, n: u64) -> std::os::unix::net::UnixStream {
    let ask = format!(r#"{{"fetch":{{"n":{n},"url":"https://a.b/c","size":5}}}}"#);
    let mut with = want(go, &ask);
    assert_eq!(with.len(), 1);
    with.pop().unwrap().into()
}

#[test]
fn go_downloads_and_we_read() {
    let t = Folder::new();
    let go = ready(&t);
    let word = |n, error| {
        go.send(
            &format!(r#"{{"fetched":{{"n":{n},"error":"{error}"}}}}"#),
            &[],
        )
    };
    // its word after the last byte
    let mut asks = begin(&go, "/fetch/all");
    let mut to = fetch(&go, 1);
    to.write_all(b"hello").unwrap();
    drop(to);
    sleep(Duration::from_millis(100));
    word(1, "");
    assert_eq!(answer(&mut asks).1, "Ok(5) quick=true");
    // before it
    let mut asks = begin(&go, "/fetch/all");
    let mut to = fetch(&go, 2);
    word(2, "");
    sleep(Duration::from_millis(50));
    to.write_all(b"hello").unwrap();
    drop(to);
    assert_eq!(answer(&mut asks).1, "Ok(5) quick=true");
    // cut
    let mut asks = begin(&go, "/fetch/all");
    let mut to = fetch(&go, 3);
    to.write_all(b"he").unwrap();
    drop(to);
    word(3, "it broke");
    assert_eq!(answer(&mut asks).1, r#"Err("it broke") quick=true"#);
    // no word
    let mut asks = begin(&go, "/fetch/all");
    drop(fetch(&go, 4));
    let none = r#"Err("Push Manager did not say how the download ended") quick=false"#;
    assert_eq!(answer(&mut asks).1, none);
    word(4, "");
    // the numbers go on, also after a turn
    let mut asks = begin(&go, "/turn/plain");
    want(&go, r#"{"turn":{"n":5,"do":"job"}}"#);
    go.send(r#"{"turn":{"n":5,"refused":"No."}}"#, &[]);
    assert_eq!(answer(&mut asks).0, 409);
    assert_eq!(go.log().matches("ignored").count(), 0, "{}", go.log());
}

#[test]
fn a_download_ends_when_we_want() {
    let t = Folder::new();
    let go = ready(&t);
    // silent after the first byte: 1 s here
    let mut asks = begin(&go, "/fetch/all");
    let mut to = fetch(&go, 1);
    to.write_all(b"h").unwrap();
    let (_, text) = answer(&mut asks);
    assert!(
        text.starts_with(r#"Err("no data came for too long")"#),
        "{text}"
    );
    // then our end is closed, and Go sees it
    until("closed", || (&to).write_all(b"e").is_err());
    let word = r#"{"fetched":{"n":1,"error":"broken pipe"}}"#;
    go.send(word, &[]);
    // stopped in the middle of a read
    let mut asks = begin(&go, "/fetch/stop");
    let to = fetch(&go, 2);
    assert_eq!(answer(&mut asks).1, r#"Err("stopped") quick=true"#);
    until("closed", || (&to).write_all(b"e").is_err());
    // dropped
    let mut asks = begin(&go, "/fetch/drop");
    let mut to = fetch(&go, 3);
    to.write_all(b"h").unwrap();
    assert_eq!(answer(&mut asks).1, "dropped");
    until("closed", || (&to).write_all(b"e").is_err());
    go.send(r#"{"fetched":{"n":3,"error":"broken pipe"}}"#, &[]);
    assert_eq!(go.get("/newest").0, 200);
    assert_eq!(go.log().matches("ignored").count(), 0, "{}", go.log());
}

/// The link in this process, and Go's end of it. Goes with link/go.rs.
struct OldLink {
    link: crate::link::Link,
    go: std::os::fd::OwnedFd,
}

impl OldLink {
    fn new() -> OldLink {
        let (link, go) = crate::link::Link::for_tests();
        let ears = link.clone();
        std::thread::spawn(move || ears.listen(|_| {}));
        OldLink { link, go }
    }

    fn send(&self, text: &str) {
        send_on(&self.go, text.as_bytes(), &[]);
    }

    #[track_caller]
    fn want(&self, text: &str) -> Vec<std::os::fd::OwnedFd> {
        let (got, with) = receive_on(&self.go).expect("no message");
        assert_eq!(got, text);
        with
    }
}

impl Drop for OldLink {
    fn drop(&mut self) {
        let _ = rustix::net::shutdown(&self.go, rustix::net::Shutdown::Both); // ends the thread
    }
}

/// A download in this process, and Go's end of its socket.
fn download(
    part: &OldLink,
    stop: &Stop,
) -> (crate::link::Download, std::os::unix::net::UnixStream) {
    let from = part.link.fetch("https://a.b/c", 5, stop).unwrap();
    let mut with = part.want(r#"{"fetch":{"n":1,"url":"https://a.b/c","size":5}}"#);
    (from, with.pop().unwrap().into())
}

/// Gives how long the reader slept after the stop.
fn stop_before_the_word() -> Duration {
    let (part, stop) = (OldLink::new(), Stop::default());
    let (mut from, mut to) = download(&part, &stop);
    to.write_all(b"hello").unwrap();
    drop(to); // all bytes are here, the word is not
    from.read_exact(&mut [0; 5]).unwrap();
    let stopper = std::thread::spawn(move || {
        sleep(Duration::from_millis(100));
        stop.stop();
        Instant::now()
    });
    assert_eq!(from.read(&mut [0]).unwrap_err().to_string(), "stopped");
    let end = Instant::now();
    let slept = end.saturating_duration_since(stopper.join().unwrap());
    // a word that comes now changes nothing
    part.send(r#"{"fetched":{"n":1,"error":""}}"#);
    sleep(Duration::from_millis(100));
    assert_eq!(from.read(&mut [0]).unwrap_err().to_string(), "stopped");
    slept
}

#[test]
fn a_stop_wakes_who_waits_for_the_word_of_go() {
    // not woken: about 900 ms, each time. Tries again, the machine can be busy
    let quick = |_| stop_before_the_word() < Duration::from_millis(400);
    assert!((0..5).any(quick));
}

#[test]
fn a_download_that_was_stopped_before_it_began_is_no_empty_one() {
    let (part, stop) = (OldLink::new(), Stop::default());
    stop.stop();
    let (mut from, _to) = download(&part, &stop);
    let e = from.read_to_end(&mut Vec::new()).unwrap_err();
    assert_eq!(e.to_string(), "stopped");
}

#[test]
fn a_whole_download_ends_as_often_as_asked() {
    let (part, stop) = (OldLink::new(), Stop::default());
    let (mut from, to) = download(&part, &stop);
    part.send(r#"{"fetched":{"n":1,"error":""}}"#);
    drop(to);
    assert_eq!(from.read(&mut [0; 9]).unwrap(), 0);
    assert_eq!(from.read(&mut [0; 9]).unwrap(), 0);
}

/// A turn that Go gave.
fn held(part: &OldLink) -> crate::link::Held {
    let link = part.link.clone();
    let held = std::thread::spawn(move || link.turn(Turn::Job).unwrap());
    part.want(r#"{"turn":{"n":1,"do":"job"}}"#);
    part.send(r#"{"turn":{"n":1,"refused":""}}"#);
    held.join().unwrap()
}

#[test]
fn a_turn_that_go_does_not_take_back_ends_us() {
    let part = OldLink::new();
    let held = held(&part);
    let null = File::open("/dev/null").unwrap();
    while part.link.hand_over(&null).is_ok() {}
    let start = Instant::now();
    drop(held);
    assert!(
        start.elapsed() >= Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    ); // 10 s on the Push
    until("closed", || !part.link.open());
}

#[test]
fn any_error_with_a_turn_ends_us() {
    let part = OldLink::new();
    let held = held(&part);
    // we cannot send any more, but still hear Go
    part.link.close_to_send();
    drop(held);
    until("closed", || !part.link.open());
}
