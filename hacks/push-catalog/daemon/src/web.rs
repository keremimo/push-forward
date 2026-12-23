//! routes. thin: each request goes to blocking code on its own thread, which goes on when the
//! browser has closed the page.

use crate::lock::{self, LockError};
use crate::log;
use crate::origin::cross_site;
use axum::Router;
use axum::extract::{Query, Request};
use axum::http::header::{CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{Method, StatusCode};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::serve::ListenerExt;
use serde_json::Value;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::spawn_blocking;

const PAGE: &[u8] = include_bytes!("../../src/index.html");

/// How long an action waits for another one.
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Takes one line of the answer.
pub type Say<'a> = &'a mut dyn FnMut(&str);
/// Reads only, never waits. Err: text for the page.
pub type Read = fn(&Store) -> Result<Value, String>;
/// Changes something, runs with the lock. Err: something failed, its lines say what.
pub type Act = fn(&Store, &str, Say) -> Result<(), ()>;

/// What the routes do, one function for each.
pub struct Store {
    pub dir: PathBuf, // /data/push-hack
    pub lock_wait: Duration,
    pub catalog: Read,
    pub installed: Read,
    pub progress: Read,
    pub install: Act,
    pub remove: Act,
    pub disable: Act,
    pub enable: Act,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        let read: Read = |_| Err("error: not yet".into());
        let act: Act = |_, _, say| not_yet(say);
        Store {
            dir,
            lock_wait: LOCK_WAIT,
            catalog: read,
            installed: read,
            progress: read,
            install: act,
            remove: act,
            disable: act,
            enable: act,
        }
    }
}

pub fn not_yet(say: Say) -> Result<(), ()> {
    say("error: not yet");
    Err(())
}

/// ":7702", "127.0.0.1:7702", "[::1]:7702", "localhost:7702". No host: IPv6 and IPv4.
pub fn listen(addr: &str) -> io::Result<TcpListener> {
    let wrong = || io::Error::new(ErrorKind::InvalidInput, "not an address with a port");
    let (host, port) = addr.rsplit_once(':').ok_or_else(wrong)?;
    let port: u16 = port.parse().map_err(|_| wrong())?;
    let host = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(six) => six,
        None if host.contains(':') => return Err(wrong()),
        None => host,
    };
    if host.is_empty() || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_unspecified()) {
        return match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)) {
            Err(e) if e.kind() != ErrorKind::AddrInUse => {
                TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            } // IPv6 is off
            both => both,
        };
    }
    let mut found: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    found.sort_by_key(SocketAddr::is_ipv6); // a name: IPv4 first, as Go
    TcpListener::bind(&found[..])
}

/// Ends only with an error.
pub fn serve(listener: TcpListener, store: Store) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    runtime
        .enable_all()
        .max_blocking_threads(32)
        .build()?
        .block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener)?.tap_io(|c| {
                let _ = c.set_nodelay(true);
            });
            axum::serve(listener, router(Arc::new(store))).await
        })
}

fn router(store: Arc<Store>) -> Router {
    let html = [(CONTENT_TYPE, "text/html; charset=utf-8")];
    let mut routes = Router::new().route("/", any(async move || (html, PAGE)));
    for (path, read, failed) in [
        ("/api/catalog", store.catalog, StatusCode::BAD_GATEWAY),
        (
            "/api/installed",
            store.installed,
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            "/api/progress",
            store.progress,
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let store = store.clone();
        let answer = async move || match work(path, move || read(&store)).await {
            Ok(value) => json(&value),
            Err(why) => text(failed, &why),
        };
        routes = routes.route(path, any(answer));
    }
    for (verb, act) in [
        ("install", store.install),
        ("remove", store.remove),
        ("disable", store.disable),
        ("enable", store.enable),
    ] {
        let store = store.clone();
        let answer = async move |method: Method, Query(query): Query<Vec<(String, String)>>| {
            action(store, verb, act, method, query).await
        };
        routes = routes.route(&format!("/api/{verb}"), any(answer));
    }
    let nothing = async || text(StatusCode::NOT_FOUND, "404 page not found");
    routes.fallback(nothing).layer(from_fn(refuse_cross_site)) // around all, unknown routes too
}

async fn refuse_cross_site(request: Request, next: Next) -> Response {
    if foreign(&request) {
        return text(
            StatusCode::FORBIDDEN,
            "This request comes from another web site.",
        );
    }
    next.run(request).await
}

fn foreign(request: &Request) -> bool {
    // lossy: a header that is no text must not count as no header
    let header = |name| {
        request
            .headers()
            .get(name)
            .map(|v| String::from_utf8_lossy(v.as_bytes()))
    };
    let host = request
        .uri()
        .authority()
        .map(|a| a.as_str().into())
        .or(header("host"));
    let (site, origin) = (header("sec-fetch-site"), header("origin"));
    cross_site(
        request.method().as_str(),
        site.as_deref(),
        origin.as_deref(),
        host.as_deref().unwrap_or(""),
    )
}

/// install, remove, disable, enable: one at a time, lines go to the page.
async fn action(
    store: Arc<Store>,
    verb: &'static str,
    act: Act,
    method: Method,
    query: Vec<(String, String)>,
) -> Response {
    if method != Method::POST {
        return text(StatusCode::METHOD_NOT_ALLOWED, "POST only");
    }
    let id = query
        .into_iter()
        .find(|(key, _)| key == "id")
        .map_or(String::new(), |(_, id)| id);
    if !valid_id(&id) {
        return text(StatusCode::BAD_REQUEST, "invalid id");
    }
    let name = format!("{verb} {id}");
    let logged = name.clone();
    let done = work(&name, move || {
        // in here, not after the await: nobody comes back when the page is closed
        let log = |why: &str| {
            log::line(&format!(
                "{logged}: {}",
                why.trim_end().replace('\n', " | ")
            ))
        };
        let _lock = match lock::take(&store.dir, store.lock_wait) {
            Ok(lock) => lock,
            Err(LockError::Busy) => return Ok(None),
            Err(LockError::Other(why)) => {
                log(&why);
                return Err(why);
            }
        };
        let mut output = String::new();
        let ok = act(&store, &id, &mut |line| output.extend([line, "\n"])).is_ok();
        if !ok {
            log(&output);
        }
        Ok(Some((ok, output)))
    });
    let (ok, output) = match done.await {
        Ok(None) => return text(StatusCode::CONFLICT, &LockError::Busy.to_string()),
        Ok(Some(done)) => done,
        Err(why) => (false, why),
    };
    json(&serde_json::json!({"ok": ok, "output": output}))
}

/// Blocking code on its own thread. It runs to its end, also when nobody waits for it any more.
/// A panic is an error of this request only.
async fn work<T: Send + 'static>(
    name: &str,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(f).await.unwrap_or_else(|e| {
        log::line(&format!("{name}: {e}"));
        Err("error: Push Catalog has a bug here, see its log".into())
    })
}

fn json(value: &Value) -> Response {
    ([(CONTENT_TYPE, "application/json")], value.to_string()).into_response()
}

fn text(status: StatusCode, text: &str) -> Response {
    (
        status,
        [
            (CONTENT_TYPE, "text/plain; charset=utf-8"),
            (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        format!("{text}\n"),
    )
        .into_response()
}

/// ^[a-z0-9][a-z0-9-]{0,63}$
fn valid_id(id: &str) -> bool {
    let good = |b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-');
    (1..=64).contains(&id.len()) && !id.starts_with('-') && id.bytes().all(good)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::tests::Folder;
    use serde_json::json;
    use std::fs;
    use std::io::{Read as _, Write as _};
    use std::net::{SocketAddr, TcpStream};
    use std::process::{Command, Stdio};
    use std::thread::sleep;
    use std::time::Instant;

    const VERBS: [&str; 4] = ["install", "remove", "disable", "enable"];
    const BUSY: &str = "Something else is running in Push Catalog.\n";

    /// lines of all runs so far
    fn ran(t: &Folder) -> String {
        fs::read_to_string(t.0.join("ran")).unwrap_or_default()
    }

    fn mark(s: &Store, what: &str) {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(s.dir.join("ran"))
            .unwrap();
        writeln!(f, "{what}").unwrap();
    }

    /// Notes each run. Ids that do more: "bad", "panic", "slow".
    fn act(s: &Store, verb: &str, id: &str, say: Say) -> Result<(), ()> {
        mark(s, &format!("{verb} {id}"));
        say(&format!(">> {verb} {id}"));
        match id {
            "bad" => {
                say("error: \"bad\"");
                return Err(());
            }
            "panic" => panic!("asked for"),
            "slow" => {
                sleep(Duration::from_millis(500));
                mark(s, "slow has ended");
                say(&format!("error: {}", s.dir.display()));
                return Err(());
            }
            _ => {}
        }
        Ok(())
    }

    /// Address of a server that runs until the tests end.
    fn start(t: &Folder) -> SocketAddr {
        start_store(Store {
            dir: t.0.clone(),
            lock_wait: Duration::from_millis(200),
            catalog: |s| {
                mark(s, "catalog");
                Ok(json!([{"id": "a"}]))
            },
            installed: |_| Ok(json!([])),
            progress: |_| Ok(json!({"done": 0, "total": 0})),
            install: |s, id, say| act(s, "install", id, say),
            remove: |s, id, say| act(s, "remove", id, say),
            disable: |s, id, say| act(s, "disable", id, say),
            enable: |s, id, say| act(s, "enable", id, say),
        })
    }

    fn start_store(store: Store) -> SocketAddr {
        let listener = listen("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || serve(listener, store));
        addr
    }

    struct Answer {
        status: u16,
        head: String, // lower case
        body: String,
    }

    fn ask(to: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)]) -> Answer {
        let mut c = TcpStream::connect(to).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
        if !headers.iter().any(|(k, _)| *k == "Host") {
            request += "Host: push.local:7702\r\n";
        }
        for (k, v) in headers {
            request += &format!("{k}: {v}\r\n");
        }
        c.write_all((request + "\r\n").as_bytes()).unwrap();
        let mut all = String::new();
        c.read_to_string(&mut all).unwrap();
        let (head, body) = all.split_once("\r\n\r\n").expect(&all);
        Answer {
            status: head[9..12].parse().unwrap(),
            head: head.to_lowercase(),
            body: body.into(),
        }
    }

    fn post(to: SocketAddr, path: &str) -> Answer {
        ask(to, "POST", path, &[])
    }

    fn until(what: impl Fn() -> bool) {
        let start = Instant::now();
        while !what() {
            assert!(start.elapsed() < Duration::from_secs(20), "waited too long");
            sleep(Duration::from_millis(20));
        }
    }

    // --- origin_test.go ---

    #[test]
    fn other_site_cannot_act() {
        let t = Folder::new();
        let to = start(&t);
        let foreign: [&[(&str, &str)]; 6] = [
            &[("Origin", "https://evil.example")],
            &[
                ("Origin", "https://evil.example"),
                ("Sec-Fetch-Site", "cross-site"),
            ],
            &[("Sec-Fetch-Site", "cross-site")],
            &[("Origin", "null")],
            &[("Origin", "http://push.local:7701")], // page of Push Manager
            &[
                ("Origin", "http://push.local:7711"),
                ("Sec-Fetch-Site", "same-site"),
            ],
        ];
        for h in foreign {
            for method in ["POST", "PUT", "DELETE"] {
                for path in VERBS
                    .map(|v| format!("/api/{v}?id=x"))
                    .iter()
                    .map(String::as_str)
                    .chain(["/", "/nope", "/api/catalog"])
                {
                    let a = ask(to, method, path, h);
                    assert_eq!(
                        (a.status, a.body.as_str()),
                        (403, "This request comes from another web site.\n"),
                        "{method} {path} {h:?}"
                    );
                }
            }
        }
        assert_eq!(ran(&t), "");
    }

    #[test]
    fn an_origin_that_is_no_text_is_refused() {
        let t = Folder::new();
        let mut c = TcpStream::connect(start(&t)).unwrap();
        c.write_all(b"POST /api/enable?id=x HTTP/1.1\r\nHost: a\r\nConnection: close\r\nOrigin: http://\xff\r\n\r\n").unwrap();
        let mut all = String::new();
        c.read_to_string(&mut all).unwrap();
        assert!(all.starts_with("HTTP/1.1 403 "), "{all}");
    }

    #[test]
    fn own_page_and_programs_act() {
        let t = Folder::new();
        let to = start(&t);
        let own: [&[(&str, &str)]; 5] = [
            &[("Origin", "http://push.local:7702")],
            &[
                ("Host", "192.168.1.20:7702"),
                ("Origin", "http://192.168.1.20:7702"),
            ],
            &[
                ("Host", "[fe80::1]:7702"),
                ("Origin", "http://[fe80::1]:7702"),
            ],
            &[
                ("Host", "localhost:7702"),
                ("Origin", "http://localhost:7702"),
                ("Sec-Fetch-Site", "same-origin"),
            ],
            &[("Host", "127.0.0.1:7702")], // Push Manager or curl
        ];
        for verb in VERBS {
            for h in own {
                let a = ask(to, "POST", &format!("/api/{verb}?id=x"), h);
                assert_eq!(a.status, 200, "{verb} {h:?} {}", a.body);
            }
        }
        assert_eq!(
            ran(&t),
            VERBS.map(|v| format!("{v} x\n").repeat(5)).concat()
        );
    }

    // <img src="http://push.local:7702/api/remove?id=x"> sends no Origin
    #[test]
    fn get_starts_nothing() {
        let t = Folder::new();
        let to = start(&t);
        for verb in VERBS {
            for method in ["GET", "HEAD", "OPTIONS"] {
                let a = ask(to, method, &format!("/api/{verb}?id=x"), &[]);
                assert_eq!(a.status, 405, "{method} {verb}");
                assert_eq!(a.body, if method == "HEAD" { "" } else { "POST only\n" });
            }
        }
        assert_eq!(ran(&t), "");
    }

    #[test]
    fn reading_stays_open() {
        let t = Folder::new();
        let to = start(&t);
        for path in ["/", "/api/catalog", "/api/installed", "/api/progress"] {
            assert_eq!(
                ask(to, "GET", path, &[("Origin", "http://push.local:7711")]).status,
                200,
                "{path}"
            );
        }
    }

    // --- lock_test.go ---

    #[test]
    fn actions_wait_for_the_lock_reading_never() {
        let t = Folder::new();
        let to = start(&t);
        let held = lock::take(&t.0, Duration::ZERO).unwrap();
        for verb in VERBS {
            let start = Instant::now();
            let a = post(to, &format!("/api/{verb}?id=x"));
            assert_eq!((a.status, a.body.as_str()), (409, BUSY), "{verb}");
            assert!(
                start.elapsed() >= Duration::from_millis(200),
                "{verb} did not wait"
            );
        }
        assert_eq!(ran(&t), "");
        for path in ["/", "/api/catalog", "/api/installed", "/api/progress"] {
            assert_eq!(ask(to, "GET", path, &[]).status, 200, "{path}");
        }
        drop(held);
        assert_eq!(post(to, "/api/enable?id=x").status, 200);
    }

    // no lock to be had (full disk): say why, on page and in log
    #[test]
    fn lock_failure_is_shown_and_logged() {
        let t = Folder::new();
        let file = t.0.join("file");
        fs::write(&file, "").unwrap();
        let a = post(start_store(Store::new(file.clone())), "/api/enable?id=x");
        let file = file.to_str().unwrap();
        let answer: Value = serde_json::from_str(&a.body).unwrap();
        assert_eq!((a.status, &answer["ok"]), (200, &json!(false)));
        assert!(
            answer["output"].as_str().unwrap().contains(file),
            "{}",
            a.body
        );
        let seen = log::SEEN.lock().unwrap();
        assert!(
            seen.iter()
                .any(|l| l.starts_with("enable x: ") && l.contains(file)),
            "{seen:?}"
        );
    }

    // --- new ---

    #[test]
    fn answers_of_an_action() {
        let t = Folder::new();
        let to = start(&t);
        let a = post(to, "/api/install?id=a");
        assert!(
            a.head.contains("\r\ncontent-type: application/json\r\n"),
            "{}",
            a.head
        );
        assert_eq!(
            serde_json::from_str::<Value>(&a.body).unwrap(),
            json!({"ok": true, "output": ">> install a\n"})
        );
        let a = post(to, "/api/remove?id=bad");
        assert_eq!(a.status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&a.body).unwrap(),
            json!({"ok": false, "output": ">> remove bad\nerror: \"bad\"\n"})
        );
    }

    #[test]
    fn ids() {
        let t = Folder::new();
        let to = start(&t);
        let long = "x".repeat(65);
        for verb in VERBS {
            for q in [
                "?id=..",
                "?id=a/b",
                "?id=a%2Fb",
                "?id=",
                "?id=A",
                "",
                "?id",
                "?other=a",
                "?id=-a",
                "?id=a%0A",
                "?id=a%20",
                "?id=a+b",
                "?id=%ff",
                "?id=%zz",
                "?id=..&id=b",
                &format!("?id={long}"),
            ] {
                let a = post(to, &format!("/api/{verb}{q}"));
                assert_eq!(
                    (a.status, a.body.as_str()),
                    (400, "invalid id\n"),
                    "{verb} {q}"
                );
            }
        }
        assert_eq!(ran(&t), "");
        for q in [&long[1..], "a&id=b", "0-", "%61"] {
            assert_eq!(post(to, &format!("/api/disable?id={q}")).status, 200, "{q}");
        }
        assert_eq!(
            ran(&t),
            format!("disable {}\ndisable a\ndisable 0-\ndisable a\n", &long[1..])
        );
    }

    #[test]
    fn page_and_unknown_routes() {
        let t = Folder::new();
        let to = start(&t);
        let page = include_str!("../../src/index.html");
        for method in ["GET", "POST"] {
            let a = ask(to, method, "/", &[]);
            assert_eq!((a.status, a.body.as_str()), (200, page));
            assert!(
                a.head
                    .contains("\r\ncontent-type: text/html; charset=utf-8\r\n"),
                "{}",
                a.head
            );
        }
        let a = ask(to, "HEAD", "/", &[]);
        assert_eq!((a.status, a.body.as_str()), (200, ""));
        assert!(
            a.head
                .contains(&format!("\r\ncontent-length: {}\r\n", page.len())),
            "{}",
            a.head
        );
        for path in [
            "/nope",
            "/api",
            "/api/",
            "/api/nope",
            "/index.html",
            "/api/installed/",
            "/api/install/",
        ] {
            for method in ["GET", "POST"] {
                let a = ask(to, method, path, &[]);
                assert_eq!(
                    (a.status, a.body.as_str()),
                    (404, "404 page not found\n"),
                    "{method} {path}"
                );
                assert!(
                    a.head
                        .contains("\r\ncontent-type: text/plain; charset=utf-8\r\n"),
                    "{}",
                    a.head
                );
            }
        }
    }

    #[test]
    fn what_comes_later_says_so() {
        let t = Folder::new();
        let to = start_store(Store::new(t.0.clone()));
        for (path, status) in [
            ("/api/catalog", 502),
            ("/api/installed", 500),
            ("/api/progress", 500),
        ] {
            let a = ask(to, "GET", path, &[]);
            assert_eq!(
                (a.status, a.body.as_str()),
                (status, "error: not yet\n"),
                "{path}"
            );
        }
        for verb in VERBS {
            let a = post(to, &format!("/api/{verb}?id=x"));
            assert_eq!(
                (a.status, a.body.as_str()),
                (200, r#"{"ok":false,"output":"error: not yet\n"}"#),
                "{verb}"
            );
        }
    }

    // phone closes the page
    #[test]
    fn a_closed_connection_does_not_end_the_action() {
        let t = Folder::new();
        let to = start(&t);
        let mut c = TcpStream::connect(to).unwrap();
        c.write_all(b"POST /api/install?id=slow HTTP/1.1\r\nHost: a\r\n\r\n")
            .unwrap();
        until(|| ran(&t) == "install slow\n");
        drop(c);
        until(|| ran(&t) == "install slow\nslow has ended\n");
        let logged = format!("install slow: >> install slow | error: {}", t.0.display());
        until(|| log::SEEN.lock().unwrap().contains(&logged));
        assert_eq!(
            post(to, "/api/enable?id=x").status,
            200,
            "lock is free again"
        );
    }

    #[test]
    fn a_panic_ends_only_its_action() {
        let t = Folder::new();
        let to = start(&t);
        let a = post(to, "/api/install?id=panic");
        let answer: Value = serde_json::from_str(&a.body).unwrap();
        assert_eq!((a.status, &answer["ok"]), (200, &json!(false)));
        assert!(
            answer["output"].as_str().unwrap().starts_with("error: "),
            "{}",
            a.body
        );
        lock::take(&t.0, Duration::from_secs(5)).expect("lock is free again");
        assert_eq!(post(to, "/api/enable?id=x").status, 200);

        let mut store = Store::new(t.0.clone());
        store.catalog = |_| panic!("asked for");
        assert_eq!(
            ask(start_store(store), "GET", "/api/catalog", &[]).status,
            502
        );
    }

    #[test]
    fn listens_where_it_is_told() {
        let port = |l: &TcpListener| l.local_addr().unwrap().port();
        let reach = |host: &str, port: u16| TcpStream::connect((host, port)).is_ok();
        for all in [":0", "[::]:0", "0.0.0.0:0"] {
            let l = listen(all).unwrap();
            assert!(
                reach("127.0.0.1", port(&l)) && reach("::1", port(&l)),
                "{all}"
            );
        }
        for four in ["127.0.0.1:0", "localhost:0"] {
            let l = listen(four).unwrap();
            assert!(
                reach("127.0.0.1", port(&l)) && !reach("::1", port(&l)),
                "{four}"
            );
        }
        let l = listen("[::1]:0").unwrap();
        assert!(reach("::1", port(&l)) && !reach("127.0.0.1", port(&l)));
        let taken = listen(":0").unwrap();
        assert_eq!(
            listen(&format!(":{}", port(&taken))).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        for bad in [
            "",
            "7702",
            "::1:7702",
            "127.0.0.1",
            ":x",
            ":70000",
            ":-5",
            "[::1]",
        ] {
            assert!(listen(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_started_hack_does_not_keep_the_port() {
        let l = listen(":0").unwrap();
        let addr = format!(":{}", l.local_addr().unwrap().port());
        let mut hack = Command::new("sleep")
            .arg("30")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        drop(l);
        let start = Instant::now(); // a test beside this one starts a process too, that has a copy for a moment
        while listen(&addr).is_err() && start.elapsed() < Duration::from_secs(5) {
            sleep(Duration::from_millis(20));
        }
        let again = listen(&addr);
        let alive = hack.try_wait().unwrap().is_none();
        hack.kill().unwrap();
        hack.wait().unwrap();
        assert!(alive, "hack is gone, test proves nothing");
        again.unwrap();
    }
}
