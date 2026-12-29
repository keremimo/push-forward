//! `http`, `home` and `live` against a made-up server on a free port of this computer.

use crate::home::{self, Home};
use crate::http::Poster;
use crate::live::{self, LiveMsg};
use crate::screen;
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

const QUIET: Duration = Duration::from_millis(200);
const WAIT: Duration = Duration::from_secs(5);

/// Each connection gets the next of these functions.
fn server(answers: Vec<fn(&mut TcpStream)>) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        for a in answers {
            let mut s = l.accept().unwrap().0;
            thread::spawn(move || a(&mut s));
        }
        thread::sleep(WAIT * 2);
    });
    addr
}
/// Byte by byte: what comes behind stays in the stream.
fn head(s: &mut TcpStream) -> String {
    let (mut all, mut b) = (vec![], [0]);
    while !all.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b).unwrap();
        all.push(b[0]);
    }
    String::from_utf8(all).unwrap()
}
fn home_on(addr: SocketAddr) -> Receiver<Home> {
    let (tx, rx) = channel();
    thread::spawn(move || home::run(addr, "braids", &[3, 9], true, QUIET, |h| tx.send(h).is_ok()));
    rx
}

#[test]
fn reads_ready_focus_blur() {
    let addr = server(vec![|s| {
        assert!(
            head(s)
                .starts_with("GET /api/surface/session?app=braids&pass_cc=3,9&pads=1 HTTP/1.0\r\n")
        );
        s.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\n\r\nevent: ready\ndata: {}\n\n: ping\n\nevent: fo")
            .unwrap();
        thread::sleep(Duration::from_millis(30));
        s.write_all(
            b"cus\ndata: {\"input\": true, \"device_view\": true}\n\nevent: blur\ndata: {}\n\nevent: focus\n\n",
        )
        .unwrap();
        thread::sleep(WAIT);
    }]);
    let rx = home_on(addr);
    let got: Vec<_> = (0..5).map(|_| rx.recv_timeout(WAIT).unwrap()).collect();
    // quiet for longer than the limit: Push Manager is gone, and the screen with it
    assert_eq!(
        got,
        [
            Home::Ready,
            Home::Focus { device_view: true },
            Home::Blur,
            Home::Focus { device_view: false },
            Home::Blur
        ]
    );
}

#[test]
fn a_404_waits_and_tries_again() {
    let addr = server(vec![
        |s| {
            head(s);
            s.write_all(b"HTTP/1.0 404 Not Found\r\n\r\n").unwrap();
        },
        |s| {
            head(s);
            s.write_all(b"HTTP/1.0 200 OK\r\n\r\nevent: focus\ndata: {}\n\n")
                .unwrap();
            thread::sleep(WAIT);
        },
    ]);
    assert_eq!(
        home_on(addr).recv_timeout(WAIT),
        Ok(Home::Focus { device_view: false })
    );
}

#[test]
fn frames_go_over_one_connection_and_a_new_one_if_it_ends() {
    fn answer(s: &mut TcpStream) {
        let h = head(s);
        assert!(
            h.contains("X-Push-Hack-App: braids\r\n") && h.contains("Content-Length: 5\r\n"),
            "{h}"
        );
        let mut b = [0; 5];
        s.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"hello");
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .unwrap();
    }
    let addr = server(vec![
        |s| {
            answer(s);
            answer(s); // the same connection
        },
        |s| {
            answer(s);
            thread::sleep(WAIT);
        },
    ]);
    let mut p = Poster::new(addr, "braids");
    for i in 0..3 {
        assert_eq!(
            p.post("/api/display/frame", "application/octet-stream", b"hello")
                .unwrap(),
            200,
            "{i}"
        );
    }
}

fn live_on(addr: SocketAddr) -> (live::Sender, Receiver<LiveMsg>) {
    let (tx, rx) = channel();
    let sender = live::Sender::default();
    let s = sender.clone();
    thread::spawn(move || live::run(addr, &s, QUIET, |m| tx.send(m).is_ok()));
    (sender, rx)
}

#[test]
fn live_says_its_version_first() {
    let addr = server(vec![
        |s| {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut l = String::new();
            r.read_line(&mut l).unwrap();
            assert_eq!(l, "{\"cmd\":\"hello\",\"id\":0}\n");
            s.write_all(
                b"{\"id\":0,\"ok\":true,\"data\":{\"script_version\":\"0.6.0\"}}\n{\"t\":\"ev",
            )
            .unwrap();
            thread::sleep(Duration::from_millis(30));
            s.write_all(b"ent\",\"topic\":\"x\"}\nno json\n").unwrap();
            l.clear();
            r.read_line(&mut l).unwrap();
            s.write_all(format!("{{\"echo\":{}}}\n", l.trim()).as_bytes())
                .unwrap();
        },
        |_| {}, // ends at once
        |s| {
            s.write_all(b"{\"id\":0,\"ok\":true,\"data\":{\"script_version\":\"0.7.0\"}}\n")
                .unwrap();
            thread::sleep(WAIT);
        },
    ]);
    let (tx, rx) = live_on(addr);
    let next = || rx.recv_timeout(WAIT).unwrap();
    assert_eq!(next(), LiveMsg::Up("0.6.0".into()));
    assert_eq!(next(), LiveMsg::Line(json!({"t": "event", "topic": "x"}))); // a line in two pieces
    tx.send(&json!({"id": 1}));
    assert_eq!(next(), LiveMsg::Line(json!({"echo": {"id": 1}})));
    assert_eq!(next(), LiveMsg::Lost);
    tx.send(&json!({"id": 2})); // nobody there: no harm
    assert_eq!(next(), LiveMsg::Up("0.7.0".into())); // one Lost, not two
}

/// What Push Manager says of the screen, one look after the other. Each line with the number of its look.
fn screen_lines(looks: Vec<(&'static str, &'static str)>) -> Vec<(usize, String)> {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let look = Arc::new(AtomicUsize::new(0));
    let (n, (done, end)) = (look.clone(), channel());
    thread::spawn(move || {
        let answer = |path: &str, body: &str| {
            let mut s = l.accept().unwrap().0;
            n.fetch_add(usize::from(path.ends_with("status")), SeqCst); // the look before is done
            assert!(head(&mut s).starts_with(&format!("GET {path} HTTP/1.0\r\n")));
            let code = if body.is_empty() { "503 X" } else { "200 OK" };
            s.write_all(format!("HTTP/1.0 {code}\r\n\r\n{body}").as_bytes())
                .unwrap();
        };
        for (status, guard) in looks {
            answer("/api/display/status", status);
            if status == THERE {
                answer("/api/safestart", guard);
            }
        }
        let _late = l.accept(); // the next look: all before it is done
        done.send(()).unwrap();
    });
    let (tx, rx) = channel();
    thread::spawn(move || {
        screen::watch(addr, Duration::ZERO, |line| {
            tx.send((look.load(SeqCst), line.to_owned())).is_ok()
        });
    });
    end.recv_timeout(WAIT).unwrap();
    rx.try_iter().collect()
}
const THERE: &str = r#"{"connected":true,"direct":false}"#;
const NOT_THERE: &str = r#"{"connected":false,"direct":false}"#;
const ON: &str = r#"{"screen":"on","reason":""}"#;
const CRASHES: &str = r#"{"screen":"off","reason":"crashes"}"#;

/// Push Manager is there, Push Display is not: said once for each change. One look is nothing: Push's own app starts
/// again. No answer says nothing about the screen: `home` has a line for that.
#[test]
fn says_when_push_display_is_missing() {
    let got = screen_lines(vec![
        (NOT_THERE, ""),
        (THERE, ON),
        (NOT_THERE, ""),
        ("", ""),
        (NOT_THERE, ""),
        (NOT_THERE, ""), // 6
        (NOT_THERE, ""),
        (THERE, ON), // 8
        (THERE, ON),
        ("no json", ""),
        (r#"{"connected":7}"#, ""),
        (NOT_THERE, ""),
        (NOT_THERE, ""), // 13
    ]);
    let missing = "screen: Push Manager is there, but Push Display is not. No picture shows";
    let back = "screen: Push Display is there again";
    assert_eq!(
        got,
        [(6, missing), (8, back), (13, missing)].map(|(n, l)| (n, l.to_owned()))
    );
}

/// The start check left the hook out. Its file is still there from before, so Push Manager is connected.
#[test]
fn says_when_push_started_without_push_display() {
    let got = screen_lines(vec![
        (THERE, CRASHES),
        (THERE, CRASHES), // 2
        (THERE, CRASHES),
        (THERE, ""), // an older Push Manager does not know: no news
        (THERE, ON), // 5
        // the screen without Push's app, over USB
        (r#"{"connected":true,"direct":true}"#, ""),
        (r#"{"connected":true,"direct":true}"#, ""),
    ]);
    let out = "screen: Push has started without Push Display (reason: crashes). No picture shows";
    let back = "screen: Push Display is there again";
    assert_eq!(got, [(2, out), (5, back)].map(|(n, l)| (n, l.to_owned())));
}
