//! The web page, on a free port of this computer.

use super::*;
use serde_json::json;
use std::net::{Shutdown, SocketAddr};

const WAIT: Duration = Duration::from_secs(5);

fn door(time: Duration, ask: impl Ask) -> (SocketAddr, Pages) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (addr, pages) = (l.local_addr().unwrap(), Pages::default());
    let p = pages.clone();
    thread::spawn(move || serve(&l, &p, ask, time));
    (addr, pages)
}
/// Says what it was asked.
fn echo(q: Request) -> Option<Answer> {
    Some(Answer::json(&json!([
        q.method,
        q.path,
        q.query,
        String::from_utf8_lossy(&q.body)
    ])))
}
fn send(to: SocketAddr, text: &[u8]) -> TcpStream {
    let mut s = TcpStream::connect(to).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    let _ = s.write_all(text); // it can be closed before all is there
    s
}
/// Status, headers, body.
fn ask(to: SocketAddr, text: &str) -> (u16, String, String) {
    let mut all = String::new();
    let _ = send(to, text.as_bytes()).read_to_string(&mut all);
    let (head, body) = all.split_once("\r\n\r\n").unwrap_or((&all, ""));
    let status = head.split(' ').nth(1).map_or(0, |n| n.parse().unwrap());
    (status, head.into(), body.into())
}

#[test]
fn a_request_reaches_the_add_on() {
    let (to, _) = door(WAIT, echo);
    let (status, head, body) = ask(
        to,
        "GET /api/a?b=1&c=%20 HTTP/1.1\r\nHost: push:7711\r\n\r\n",
    );
    assert_eq!(
        (status, body.as_str()),
        (200, r#"["GET","/api/a","b=1&c=%20",""]"#)
    );
    assert!(
        head.contains("\r\nContent-Type: application/json\r\n")
            && head.contains("\r\nContent-Length: 31"),
        "{head}"
    );
    assert!(!head.to_lowercase().contains("access-control"), "{head}");
    let (_, _, body) = ask(
        to,
        "POST /x HTTP/1.1\r\ncontent-LENGTH: 7\r\n\r\n{\"a\":1}and more",
    );
    assert_eq!(body, r#"["POST","/x","","{\"a\":1}"]"#);
    let (_, head, body) = ask(to, "HEAD / HTTP/1.1\r\n\r\n");
    assert!(head.contains("Content-Length: 0") && body.is_empty());
    let q = Request {
        body: b"{\"a\":1}".into(),
        ..Request::default()
    };
    assert_eq!(
        (q.json()["a"].as_i64(), Request::default().json()),
        (Some(1), Value::Null)
    );
}

#[test]
fn a_page_of_another_site_can_change_nothing() {
    let (to, _) = door(WAIT, echo);
    let post = |more: &str| {
        ask(
            to,
            &format!("POST / HTTP/1.1\r\nHost: push.local:7711\r\n{more}\r\n"),
        )
        .0
    };
    assert_eq!(post(""), 200); // Push Manager, curl
    assert_eq!(post("Origin: http://push.local:7711\r\n"), 200);
    assert_eq!(
        post("Origin: http://push.local:7711\r\nSec-Fetch-Site: same-origin\r\n"),
        200
    );
    for no in [
        "Origin: http://evil.example\r\n",
        "Origin: null\r\n",
        "Origin:\r\n",
        "Origin: http://push.local:7712\r\n", // another add-on
        "Sec-Fetch-Site: cross-site\r\n",
        "Origin: http://push.local:7711\r\nSec-Fetch-Site: same-site\r\n",
    ] {
        assert_eq!(post(no), 403, "{no}");
    }
    // a link from Push Manager
    assert_eq!(
        ask(to, "GET / HTTP/1.1\r\nSec-Fetch-Site: same-site\r\n\r\n").0,
        200
    );
}

/// Its owner can point it at the Push at any time. For the browser the page is then one of ours, and can read all.
#[test]
fn a_name_that_a_web_site_can_have_is_refused() {
    let (to, _) = door(WAIT, echo);
    let get = |path: &str, agent: &str, host: &str| {
        ask(
            to,
            &format!("GET {path} HTTP/1.1\r\nUser-Agent: {agent}\r\nHost: {host}\r\n\r\n"),
        )
    };
    let browser = "Mozilla/5.0 (iPhone)";
    for path in ["/", "/events"] {
        let (status, _, body) = get(path, browser, "evil.example:7711");
        assert_eq!(status, 403);
        assert!(body.contains("http://push.local:7711"), "{body}");
    }
    let evil = "POST / HTTP/1.1\r\nUser-Agent: Mozilla/5.0\r\nHost: evil.example:7711\r\nOrigin: http://evil.example:7711\r\n\r\n";
    assert_eq!(ask(to, evil).0, 403);
    assert_eq!(get("/", browser, "push.local:7711").0, 200);
    assert_eq!(get("/", browser, "192.168.1.20:7711").0, 200);
    assert_eq!(get("/", "curl/8", "my-tunnel.example").0, 200);
}

/// There are only a few places for pages that listen.
#[test]
fn a_page_of_another_site_cannot_listen() {
    let (to, _) = door(WAIT, echo);
    for no in [
        "Origin: http://evil.example\r\n",
        "Sec-Fetch-Site: cross-site\r\n",
    ] {
        let text = format!("GET /events HTTP/1.1\r\nHost: push.local:7711\r\n{no}\r\n");
        assert_eq!(ask(to, &text).0, 403, "{no}");
    }
}

#[test]
fn a_header_that_is_no_text_gets_an_answer() {
    let (to, _) = door(WAIT, echo);
    let mut all = String::new();
    let mut s = send(to, b"GET / HTTP/1.1\r\nCookie: \xff\r\n\r\n");
    s.read_to_string(&mut all).unwrap();
    assert!(all.starts_with("HTTP/1.1 400 "), "{all}");
}

#[test]
fn what_is_too_much_is_refused() {
    let (to, _) = door(WAIT, echo);
    for (text, status) in [
        ("nonsense\r\n\r\n".to_owned(), 400),
        ("GET / HTTP/2\r\n\r\n".into(), 400),
        ("GET / HTTP/1.1\r\nno colon\r\n\r\n".into(), 400),
        ("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n".into(), 400),
        (
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n".into(),
            411,
        ),
        (
            format!(
                "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n{}",
                BODY + 1,
                "x".repeat(BODY + 1)
            ),
            413,
        ),
        (
            format!("GET / HTTP/1.1\r\n{}\r\n", "a: b\r\n".repeat(HEAD + 5)),
            431,
        ),
        (format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(20_000)), 0), // no answer
    ] {
        assert_eq!(ask(to, &text).0, status, "{}", &text[..text.len().min(60)]);
    }
    assert_eq!(ask(to, "GET / HTTP/1.1\r\n\r\n").0, 200);
}

/// One byte at a time, each long before a limit for one read.
#[test]
fn a_slow_client_is_cut_off() {
    let (to, _) = door(Duration::from_millis(200), echo);
    let start = Instant::now();
    let mut s = send(to, b"GET / HTTP/1.1\r\n");
    while s.write_all(b"a").is_ok() {
        assert!(start.elapsed() < WAIT, "still open");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn many_connections_do_not_become_many_threads() {
    let (to, _) = door(WAIT * 4, echo);
    let mut all: Vec<_> = (0..CONNECTIONS).map(|_| send(to, b"GET")).collect();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(ask(to, "GET / HTTP/1.1\r\n\r\n").0, 0);
    all.truncate(CONNECTIONS - 1);
    let end = Instant::now() + WAIT;
    while ask(to, "GET / HTTP/1.1\r\n\r\n").0 != 200 {
        assert!(Instant::now() < end, "never free again");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn no_answer_from_the_add_on_is_an_answer_too() {
    let (to, _) = door(WAIT, |_| None);
    assert_eq!(ask(to, "GET / HTTP/1.1\r\n\r\n").0, 503);
}

#[test]
fn pages_hear_what_happens() {
    let (to, pages) = door(WAIT, echo);
    pages.send(&json!("nobody hears it"));
    let hear = |s: &mut BufReader<TcpStream>, want: &str| {
        let mut line = String::new();
        while !line.starts_with(want) {
            line.clear();
            assert!(
                io::BufRead::read_line(s, &mut line).unwrap() > 0,
                "closed before {want}"
            );
        }
    };
    let page = || {
        let mut s = BufReader::new(send(to, b"GET /events HTTP/1.1\r\n\r\n"));
        hear(&mut s, "Content-Type: text/event-stream");
        hear(&mut s, ": hello");
        s
    };
    let mut both = [page(), page()];
    pages.send(&json!({"text": "a\nb"}));
    both.iter_mut()
        .for_each(|s| hear(s, r#"data: {"text":"a\nb"}"#));
    let [mut a, b] = both;
    let _ = b.get_ref().shutdown(Shutdown::Both);
    drop(b);
    // one that does not read never makes the add-on wait
    let start = Instant::now();
    for n in 0..200_000 {
        pages.send(&json!(n));
    }
    assert!(start.elapsed() < WAIT);
    hear(&mut a, "data: 0");
    let more: Vec<_> = (0..PAGES).map(|_| page()).collect();
    assert_eq!(ask(to, "GET /events HTTP/1.1\r\n\r\n").0, 503);
    drop(more);
}
