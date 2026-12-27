//! routes. thin: each request goes to blocking code on its own thread, which goes on when the
//! browser has closed the page.

use crate::catalog;
use crate::lock::{self, LockError};
use crate::log;
use crate::names;
use crate::origin::cross_site;
use crate::places::Places;
use crate::store::install::Shared;
use crate::store::{self, valid_id};
use axum::Router;
use axum::extract::{Query, Request};
use axum::http::header::{CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{Method, StatusCode};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::{Service, service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde_json::Value;
use socket2::{Domain, SockRef, Socket, TcpKeepalive, Type};
use std::future::poll_fn;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, ToSocketAddrs};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{Notify, Semaphore};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::sleep;

/// To send a request, also for the next one on the same connection.
const HEADER_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
/// After TERM, for running actions. The init script kills after about 5 s.
const END_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 4 });
/// Open at the same time, far below the number of files a program may open.
const CONNECTIONS: usize = 40;
/// To send the rest of an answer, for one that must make room.
const ROOM_WAIT: Duration = Duration::from_secs(1);
/// Blocking code at the same time.
const THREADS: usize = 32;
/// Actions that run or wait for the lock, and loading catalogs: so many of each. The other
/// threads stay free for short reading.
const PLACES: usize = 8;

const PAGE: &[u8] = include_bytes!("../../src/index.html");

/// Answer after a panic.
pub const BUG: &str = "error: Push Catalog has a bug here, see its log";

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
    pub places: Places,
    pub shared: Shared,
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
    /// registry: address of the catalog.
    pub fn new(places: Places, registry: String) -> Store {
        Store {
            places,
            shared: Shared::new(registry),
            lock_wait: LOCK_WAIT,
            catalog: |s| catalog::show(&s.places, &s.shared.registry),
            installed: |s| {
                let all = store::installed(&s.places).into_iter();
                let all = all.map(|(id, on)| serde_json::json!({"id": id, "enabled": on}));
                Ok(all.collect())
            },
            progress: |s| Ok(s.shared.progress()),
            install: |s, id, say| store::install::install(&s.places, &s.shared, id, say),
            remove: |s, id, say| store::remove(&s.places, id, say),
            disable: |s, id, say| store::disable(&s.places, id, say),
            enable: |s, id, say| store::enable(&s.places, id, say),
        }
    }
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
        return listen_all(Ipv6Addr::UNSPECIFIED, port);
    }
    let mut found: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    found.sort_by_key(SocketAddr::is_ipv6); // a name: IPv4 first, as Go
    let mut last = wrong();
    for at in found {
        match bind(at) {
            Ok(listener) => return Ok(listener),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// IPv6 and IPv4 on one socket. six: tests give an address that cannot work.
fn listen_all(six: Ipv6Addr, port: u16) -> io::Result<TcpListener> {
    match bind((six, port).into()) {
        // IPv6 is off
        Err(e) if e.kind() != ErrorKind::AddrInUse => bind((Ipv4Addr::UNSPECIFIED, port).into()),
        both => both,
    }
}

// not TcpListener::bind: that leaves it to the system if [::] takes IPv4
fn bind(at: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(at), Type::STREAM, None)?; // close-on-exec
    if at.is_ipv6() {
        socket.set_only_v6(false)?;
    }
    socket.set_reuse_address(true)?;
    socket.bind(&at.into())?;
    socket.listen(128)?;
    Ok(socket.into())
}

/// Until TERM, or an error.
pub fn serve(listener: TcpListener, store: Store) -> io::Result<()> {
    serve_until(listener, store, async {
        match signal(SignalKind::terminate()) {
            Ok(mut term) => _ = term.recv().await,
            Err(e) => {
                log::line(&format!("TERM will not wait for actions: {e}"));
                std::future::pending().await
            }
        }
    })
}

fn serve_until(
    listener: TcpListener,
    store: Store,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(THREADS)
        .build()?;
    let ended = runtime.block_on(async {
        let actions = Arc::new(Semaphore::new(PLACES));
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let store = Arc::new(store);
        accept(listener, router(store.clone(), actions.clone()), stop).await;
        // a cut action leaves a hack half done: let it end, start no other
        actions.close();
        let start = Instant::now();
        let running = || actions.available_permits() < PLACES;
        if running() {
            while running() && start.elapsed() < END_WAIT {
                sleep(Duration::from_millis(20)).await;
            }
            if !running() {
                sleep(Duration::from_millis(50)).await; // its answer goes out
            }
        }
        // files that go over old ones: to their end, however long. Never given back: no other begins
        std::mem::forget(store.shared.placing.lock());
        Ok(())
    });
    runtime.shutdown_background(); // drop would wait for all blocking work
    ended
}

struct Connection {
    task: JoinHandle<()>,
    busy: Arc<AtomicBool>, // a request is being worked on
    leave: Arc<Notify>,    // send the rest of the answer, then end
}

/// One task for each connection, until `stop`.
async fn accept(listener: tokio::net::TcpListener, routes: Router, stop: impl Future<Output = ()>) {
    let mut stop = pin!(stop);
    let mut open: Vec<Connection> = Vec::new(); // oldest first
    let mut leaving: Vec<JoinHandle<()>> = Vec::new(); // the same
    loop {
        let next = poll_fn(|cx| match stop.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(None),
            Poll::Pending => listener.poll_accept(cx).map(Some),
        });
        let stream = match next.await {
            Some(Ok((stream, _))) => stream,
            Some(Err(_)) => {
                sleep(Duration::from_millis(100)).await; // client gone, or no more files: old ones end
                continue;
            }
            None => return,
        };
        open.retain(|c| !c.task.is_finished());
        leaving.retain(|task| !task.is_finished());
        if open.len() >= CONNECTIONS {
            // oldest that only waits makes room. all work: new one is closed
            match open.iter().position(|c| !c.busy.load(Ordering::Relaxed)) {
                Some(i) => {
                    let Connection { task, leave, .. } = open.remove(i);
                    leave.notify_one();
                    let end = task.abort_handle();
                    tokio::spawn(async move {
                        sleep(ROOM_WAIT).await;
                        end.abort();
                    });
                    leaving.push(task);
                    if leaving.len() > CONNECTIONS {
                        leaving.remove(0).abort(); // too many files open
                    }
                }
                None => continue,
            }
        }
        let (busy, leave) = (Arc::new(AtomicBool::new(false)), Arc::new(Notify::new()));
        let work = connection(stream, routes.clone(), busy.clone(), leave.clone());
        let task = tokio::spawn(work);
        open.push(Connection { task, busy, leave });
    }
}

async fn connection(stream: TcpStream, routes: Router, busy: Arc<AtomicBool>, leave: Arc<Notify>) {
    let _ = stream.set_nodelay(true);
    // finds a phone that is gone. no read timeout: answer of a long install must arrive
    let alive = TcpKeepalive::new()
        .with_time(Duration::from_secs(15))
        .with_interval(Duration::from_secs(15));
    let _ = SockRef::from(&stream).set_tcp_keepalive(&alive);
    let routes = TowerToHyperService::new(routes);
    let service = service_fn(move |request: Request<Incoming>| {
        busy.store(true, Ordering::Relaxed);
        let (answer, busy) = (routes.call(request), busy.clone());
        async move {
            let answer = answer.await;
            busy.store(false, Ordering::Relaxed);
            answer
        }
    });
    let served = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_WAIT)
        .serve_connection(TokioIo::new(stream), service);
    let (mut served, mut leave) = (pin!(served), pin!(leave.notified()));
    let mut asked = false;
    let _ = poll_fn(|cx| {
        if !asked && leave.as_mut().poll(cx).is_ready() {
            asked = true;
            served.as_mut().graceful_shutdown();
        }
        served.as_mut().poll(cx)
    })
    .await; // Err: client went away or was too slow
}

fn router(store: Arc<Store>, actions: Arc<Semaphore>) -> Router {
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
        let places = (path == "/api/catalog").then(|| Arc::new(Semaphore::new(PLACES)));
        let answer = async move || {
            let place = places.map(Semaphore::try_acquire_owned).transpose();
            let Ok(place) = place else {
                return text(
                    failed,
                    "error: the catalog is loading too many times at once",
                );
            };
            let done = work(path, move || {
                let _place = place;
                read(&store)
            });
            match done.await {
                Ok(value) => json(&value),
                Err(why) => text(failed, &why),
            }
        };
        routes = routes.route(path, any(answer));
    }
    for (verb, act) in [
        ("install", store.install),
        ("remove", store.remove),
        ("disable", store.disable),
        ("enable", store.enable),
    ] {
        let (store, places) = (store.clone(), actions.clone());
        let answer = async move |method: Method, Query(query): Query<Vec<(String, String)>>| {
            action(store, places, verb, act, method, query).await
        };
        routes = routes.route(&format!("/api/{verb}"), any(answer));
    }
    let nothing = async || text(StatusCode::NOT_FOUND, "404 page not found");
    routes.fallback(nothing).layer(from_fn(refuse_cross_site)) // around all, unknown routes too
}

async fn refuse_cross_site(request: Request, next: Next) -> Response {
    if let Some(why) = foreign_name(&request) {
        return text(StatusCode::FORBIDDEN, &why);
    }
    if foreign(&request) {
        return text(
            StatusCode::FORBIDDEN,
            "This request comes from another web site.",
        );
    }
    next.run(request).await
}

fn foreign_name(request: &Request) -> Option<String> {
    let header = |name| request.headers().get(name).map(|v| v.as_bytes());
    let header = |name| String::from_utf8_lossy(header(name).unwrap_or_default());
    let host = header("host");
    names::foreign_name(&header("user-agent"), &host).then(|| names::refusal(names::port(&host)))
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
    places: Arc<Semaphore>,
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
    let busy = || text(StatusCode::CONFLICT, &LockError::Busy.to_string());
    let Ok(place) = places.clone().try_acquire_owned() else {
        return busy();
    };
    let name = format!("{verb} {id}");
    let logged = name.clone();
    let done = work(&name, move || {
        let _place = place;
        // in here, not after the await: nobody comes back when the page is closed
        let log = |why: &str| {
            log::line(&format!(
                "{logged}: {}",
                why.trim_end().replace('\n', " | ")
            ))
        };
        let _lock = match lock::take(&store.places.push_hack, store.lock_wait) {
            Ok(lock) => lock,
            Err(LockError::Busy) => return Ok(None),
            Err(LockError::Other(why)) => {
                log(&why);
                return Err(why);
            }
        };
        if places.is_closed() {
            return Ok(None); // program ends
        }
        let mut output = String::new();
        let ok = act(&store, &id, &mut |line| output.extend([line, "\n"])).is_ok();
        if !ok {
            log(&output);
        }
        Ok(Some((ok, output)))
    });
    let (ok, output) = match done.await {
        Ok(None) => return busy(),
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
        Err(BUG.into())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::{archive, file};
    use crate::fetch::tests::Site;
    use crate::lock::tests::Folder;
    use crate::places::tests::below;
    use serde_json::json;
    use std::fs;
    use std::io::{Read as _, Write as _};
    use std::net::{SocketAddr, TcpStream};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::thread::{JoinHandle, ScopedJoinHandle, sleep};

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
            .open(s.places.push_hack.join("ran"))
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
            "long" => {
                sleep(HEADER_WAIT * 3 / 2); // END_WAIT is as long
                mark(s, "long has ended");
            }
            "slow" => {
                sleep(Duration::from_millis(500));
                mark(s, "slow has ended");
                say(&format!("error: {}", s.places.push_hack.display()));
                return Err(());
            }
            _ => {}
        }
        Ok(())
    }

    /// Address of a server that runs until the tests end.
    fn start(t: &Folder) -> SocketAddr {
        start_store(marking(t))
    }

    /// This is /data/push-hack.
    fn at(dir: &Path) -> Places {
        let mut places = below(dir);
        places.push_hack = dir.into();
        places
    }

    fn marking(t: &Folder) -> Store {
        Store {
            places: at(&t.0),
            shared: Shared::default(),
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
        }
    }

    /// For routes that must wait: until the test makes the file.
    fn wait_for_go(s: &Store) -> Result<Value, String> {
        mark(s, "waits");
        until(|| s.places.push_hack.join("go").exists());
        Ok(json!([]))
    }

    /// A server that a test can end as TERM does.
    struct Server {
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
        thread: JoinHandle<io::Result<()>>,
    }

    impl Server {
        fn new(store: Store) -> Server {
            let listener = listen("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let seen = stop.clone();
            let stopped = async move {
                while !seen.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            let thread = std::thread::spawn(move || serve_until(listener, store, stopped));
            Server { addr, stop, thread }
        }

        /// How long it took to end.
        fn end(self) -> Duration {
            let start = Instant::now();
            self.stop.store(true, Ordering::Relaxed);
            until(|| self.thread.is_finished());
            self.thread.join().unwrap().unwrap();
            start.elapsed()
        }
    }

    /// Sends this and leaves the connection open.
    fn send(to: SocketAddr, text: &str) -> TcpStream {
        let mut c = TcpStream::connect(to).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        c.write_all(text.as_bytes()).unwrap();
        c
    }

    /// Closed without an answer. A reset is closed too.
    fn closed(mut c: &TcpStream) -> bool {
        // read_exact tries again after a signal, read does not
        let e = c.read_exact(&mut [0; 1]).map_err(|e| e.kind());
        use ErrorKind::{ConnectionReset, UnexpectedEof};
        matches!(e, Err(UnexpectedEof | ConnectionReset))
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
    fn a_foreign_name_gets_nothing() {
        let t = Folder::new();
        let to = start(&t);
        for (host, status) in [("evil.example:7702", "403"), ("push.local:7702", "200")] {
            let mut c = TcpStream::connect(to).unwrap();
            let ask = format!(
                "GET / HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0\r\nConnection: close\r\n\r\n"
            );
            c.write_all(ask.as_bytes()).unwrap();
            let mut all = String::new();
            c.read_to_string(&mut all).unwrap();
            assert!(all.starts_with(&format!("HTTP/1.1 {status} ")), "{all}");
            assert_eq!(
                all.contains("Open http://push.local:7702 or"),
                status == "403"
            );
        }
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
        let a = post(
            start_store(Store::new(at(&file), String::new())),
            "/api/enable?id=x",
        );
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
    fn catalog_install_and_progress() {
        let t = Folder::new();
        let site = Site::new();
        let to = |registry: &str| start_store(Store::new(at(&t.0), registry.into()));
        let none = ask(to(""), "GET", "/api/catalog", &[]);
        let why = "error: no registry configured — set settings.registry in hack.json (or export PUSH_CATALOG_REGISTRY)\n";
        assert_eq!((none.status, none.body.as_str()), (502, why));
        let to = to(&site.url("/catalog.json"));
        let progress = || ask(to, "GET", "/api/progress", &[]).body;
        assert_eq!(progress(), r#"{"done":0,"total":0}"#);

        let data = archive(&[file("a/hack.json", "{}")]);
        site.put("/a.tar.gz", &data);
        let release = json!({"version": "1", "download_url": site.url("/a.tar.gz")});
        site.put("/a.json", release.to_string().as_bytes());
        let hacks = json!([{"id": "a", "release_url": site.url("/a.json")}]);
        let catalog = json!({"catalog_version": 2, "hacks": hacks});
        site.put("/catalog.json", catalog.to_string().as_bytes());
        let a = post(to, "/api/install?id=a");
        let output = ">> checking release for a\n>> fetching a v1\n>> no binary — nothing to run\n>> installed a v1\n";
        let answer: Value = serde_json::from_str(&a.body).unwrap();
        assert_eq!(answer, json!({"ok": true, "output": output}));
        let all = format!(r#"{{"done":{0},"total":{0}}}"#, data.len());
        assert_eq!(progress(), all);
        let a = ask(to, "GET", "/api/catalog", &[]);
        let answer: Value = serde_json::from_str(&a.body).unwrap();
        assert_eq!((a.status, &answer[0]["version"]), (200, &json!("1")));
        assert_eq!(progress(), all, "a page that loads changes nothing");
    }

    #[test]
    fn routes_of_the_store() {
        let t = Folder::new();
        let to = start_store(Store::new(at(&t.0), String::new()));
        let installed = || ask(to, "GET", "/api/installed", &[]);
        assert_eq!((installed().status, installed().body.as_str()), (200, "[]"));
        fs::create_dir_all(t.0.join("hacks/a")).unwrap();
        fs::write(t.0.join("hacks/a/hack.json"), "broken").unwrap();
        assert_eq!(installed().body, r#"[{"id":"a","enabled":true}]"#);
        for (verb, ok, output) in [
            (
                "disable",
                true,
                ">> a: its hack.json is broken\n>> disabled a\n",
            ),
            (
                "enable",
                false,
                "error: add-on 'a' has no service to enable — was it installed?\n",
            ),
            ("remove", true, ">> removed a\n"),
        ] {
            let a = post(to, &format!("/api/{verb}?id=a"));
            let answer: Value = serde_json::from_str(&a.body).unwrap();
            assert_eq!(answer, json!({"ok": ok, "output": output}), "{verb}");
        }
        assert_eq!(installed().body, "[]");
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

        let mut store = Store::new(at(&t.0), String::new());
        store.catalog = |_| panic!("asked for");
        assert_eq!(
            ask(start_store(store), "GET", "/api/catalog", &[]).status,
            502
        );
    }

    // --- limits ---

    #[test]
    fn half_requests_do_not_keep_others_out() {
        let t = Folder::new();
        let to = start(&t);
        let half: Vec<_> = (0..100)
            .map(|_| send(to, "GET / HTTP/1.1\r\nHost:"))
            .collect();
        let start = Instant::now();
        assert_eq!(ask(to, "GET", "/", &[]).status, 200);
        assert!(start.elapsed() < HEADER_WAIT / 2, "{:?}", start.elapsed());
        assert!(half.iter().all(closed)); // each one after HEADER_WAIT at the latest
        assert!(start.elapsed() < HEADER_WAIT * 4, "{:?}", start.elapsed());
    }

    #[test]
    fn an_idle_connection_ends_a_waiting_one_does_not() {
        let t = Folder::new();
        let to = start(&t);
        for path in ["/api/installed", "/api/install?id=long"] {
            let mut c = send(to, &format!("POST {path} HTTP/1.1\r\nHost: a\r\n\r\n"));
            let mut all = String::new();
            c.read_to_string(&mut all).unwrap(); // to its end: server has closed it
            assert!(all.starts_with("HTTP/1.1 200 "), "{path} {all}");
        }
        assert_eq!(ran(&t), "install long\nlong has ended\n");
    }

    #[test]
    fn waiting_actions_leave_room_for_reading() {
        let t = Folder::new();
        let mut store = marking(&t);
        store.lock_wait = Duration::from_secs(20);
        store.catalog = wait_for_go;
        let to = start_store(store);
        let held = lock::take(&t.0, Duration::ZERO).unwrap();
        std::thread::scope(|s| {
            let ask_many = |method, path| {
                (0..20)
                    .map(|_| s.spawn(move || ask(to, method, path, &[])))
                    .collect::<Vec<_>>()
            };
            let actions = ask_many("POST", "/api/enable?id=x");
            let catalogs = ask_many("GET", "/api/catalog");
            let done =
                |all: &[ScopedJoinHandle<Answer>]| all.iter().filter(|a| a.is_finished()).count();
            // 8 of each wait, the others have their answer at once
            until(|| done(&actions) == 12 && done(&catalogs) == 12);
            let start = Instant::now();
            for path in ["/api/installed", "/api/progress"] {
                assert_eq!(ask(to, "GET", path, &[]).status, 200);
            }
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "{:?}",
                start.elapsed()
            );
            drop(held);
            fs::write(t.0.join("go"), "").unwrap();
            let answers = |all: Vec<ScopedJoinHandle<Answer>>, good, bad, why: &str| {
                let all: Vec<Answer> = all.into_iter().map(|a| a.join().unwrap()).collect();
                assert_eq!(all.iter().filter(|a| a.status == good).count(), 8);
                assert_eq!(
                    all.iter()
                        .filter(|a| a.status == bad && a.body == why)
                        .count(),
                    12
                );
            };
            answers(actions, 200, 409, BUSY);
            answers(
                catalogs,
                200,
                502,
                "error: the catalog is loading too many times at once\n",
            );
        });
        assert_eq!(
            post(to, "/api/enable?id=x").status,
            200,
            "all places are free again"
        );
    }

    #[test]
    fn when_all_connections_work_a_new_one_is_closed() {
        let t = Folder::new();
        let mut store = marking(&t);
        store.installed = wait_for_go;
        let to = start_store(store);
        let mut busy: Vec<_> = (0..CONNECTIONS)
            .map(|_| {
                send(
                    to,
                    "GET /api/installed HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n",
                )
            })
            .collect();
        until(|| ran(&t).lines().count() == THREADS);
        sleep(Duration::from_millis(300)); // the other 8 are read too, they only have no thread
        assert!(closed(&send(to, "")));
        fs::write(t.0.join("go"), "").unwrap();
        for c in &mut busy {
            let mut all = String::new();
            c.read_to_string(&mut all).unwrap();
            assert!(all.starts_with("HTTP/1.1 200 "), "{all}");
        }
        assert_eq!(ask(to, "GET", "/", &[]).status, 200);
    }

    // a big catalog on a slow phone
    #[test]
    fn making_room_does_not_cut_an_answer() {
        let t = Folder::new();
        let mut store = marking(&t);
        const BIG: usize = 20 << 20;
        store.catalog = |s| {
            mark(s, "catalog");
            Ok("x".repeat(BIG).into())
        };
        let to = start_store(store);
        let mut slow = send(to, "GET /api/catalog HTTP/1.1\r\nHost: a\r\n\r\n");
        until(|| ran(&t) == "catalog\n");
        let mut first = [0; 1000];
        slow.read_exact(&mut first).unwrap(); // the answer has begun
        let _others: Vec<_> = (0..CONNECTIONS).map(|_| send(to, "GET /")).collect();
        assert_eq!(ask(to, "GET", "/api/installed", &[]).status, 200);
        let mut rest = Vec::new();
        slow.read_to_end(&mut rest).unwrap();
        assert!(first.len() + rest.len() > BIG, "cut after {}", rest.len());
    }

    // one that never reads
    #[test]
    fn who_must_go_is_gone_after_a_second() {
        let t = Folder::new();
        let mut store = marking(&t);
        store.catalog = |_| Ok("x".repeat(20 << 20).into());
        let to = start_store(store);
        let mut slow = send(to, "GET /api/catalog HTTP/1.1\r\nHost: a\r\n\r\n");
        slow.read_exact(&mut [0; 1000]).unwrap();
        let _others: Vec<_> = (0..CONNECTIONS).map(|_| send(to, "GET /")).collect();
        assert_eq!(ask(to, "GET", "/", &[]).status, 200);
        sleep(ROOM_WAIT * 2);
        let mut rest = Vec::new();
        let _ = slow.read_to_end(&mut rest); // a reset is fine too
        assert!(rest.len() < 19 << 20, "was not cut");
    }

    // each one keeps a file open
    #[test]
    fn only_so_many_have_a_second_to_go() {
        let to = start_store(marking(&Folder::new()));
        let start = Instant::now();
        let all: Vec<_> = (0..CONNECTIONS * 2 + 5)
            .map(|_| send(to, "GET /"))
            .collect();
        let slow = start.elapsed() > ROOM_WAIT / 2; // this computer: then it proves nothing
        assert!(all[..5].iter().all(closed));
        assert!(slow || start.elapsed() < ROOM_WAIT, "they had their second");
    }

    // --- TERM ---

    #[test]
    fn waits_for_files_that_go_over_old_ones_and_starts_no_more() {
        let t = Folder::new();
        let mut store = marking(&t);
        store.install = |s, id, _| {
            for part in ["first", "second"] {
                sleep(Duration::from_millis(100)); // its own download, with the second
                let _placing = s.shared.placing.lock().unwrap();
                mark(s, &format!("{id} {part}"));
                sleep(END_WAIT * 2);
                mark(s, &format!("{id} {part} is done"));
            }
            Ok(())
        };
        let server = Server::new(store);
        let _page = send(
            server.addr,
            "POST /api/install?id=a HTTP/1.1\r\nHost: a\r\n\r\n",
        );
        until(|| ran(&t) == "a first\n");
        let took = server.end();
        assert!(took > END_WAIT * 3 / 2 && took < END_WAIT * 3, "{took:?}");
        sleep(END_WAIT / 2);
        assert_eq!(ran(&t), "a first\na first is done\n");
    }

    #[test]
    fn ends_at_once_without_an_action() {
        let t = Folder::new();
        let server = Server::new(marking(&t));
        let addr = server.addr;
        assert_eq!(ask(addr, "GET", "/", &[]).status, 200);
        let _idle = send(addr, "GET / HTTP/1.1\r\n");
        let took = server.end();
        assert!(took < Duration::from_millis(500), "{took:?}");
        // a process that a test beside this one starts has a copy of the socket for a moment
        until(|| TcpStream::connect(addr).is_err());
    }

    #[test]
    fn ends_after_the_running_action_and_starts_no_other() {
        let t = Folder::new();
        let mut store = marking(&t);
        store.lock_wait = Duration::from_secs(5);
        let server = Server::new(store);
        let addr = server.addr;
        std::thread::scope(|s| {
            let first = s.spawn(move || post(addr, "/api/install?id=slow"));
            until(|| ran(&t) == "install slow\n");
            let second = s.spawn(move || post(addr, "/api/enable?id=x"));
            sleep(Duration::from_millis(100));
            let took = server.end();
            assert!(took < END_WAIT, "{took:?}");
            assert!(first.join().unwrap().body.contains("install slow"));
            assert_eq!(second.join().unwrap().status, 409);
        });
        assert_eq!(ran(&t), "install slow\nslow has ended\n");
    }

    #[test]
    fn does_not_wait_for_ever_for_an_action() {
        let t = Folder::new();
        let server = Server::new(marking(&t));
        let _page = send(
            server.addr,
            "POST /api/install?id=long HTTP/1.1\r\nHost: a\r\n\r\n",
        );
        until(|| ran(&t) == "install long\n");
        let took = server.end();
        assert!(took >= END_WAIT && took < END_WAIT * 5 / 4, "{took:?}");
        assert_eq!(ran(&t), "install long\n");
    }

    // --- listening ---

    #[test]
    fn without_ipv6_it_takes_ipv4() {
        // no machine has this address, so it fails as with IPv6 off
        let l = listen_all("2001:db8::1".parse().unwrap(), 0).unwrap();
        assert_eq!(l.local_addr().unwrap().ip(), Ipv4Addr::UNSPECIFIED);
        // a port in use is no reason for IPv4 alone
        let taken = listen(":0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let e = listen_all(Ipv6Addr::UNSPECIFIED, port).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::AddrInUse);
    }

    #[test]
    fn listens_where_it_is_told() {
        let port = |l: &TcpListener| l.local_addr().unwrap().port();
        let reach = |host: &str, port: u16| TcpStream::connect((host, port)).is_ok();
        // not "the other one cannot be reached": another test can have that port there
        let ip = |l: &TcpListener| l.local_addr().unwrap().ip();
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
                reach("127.0.0.1", port(&l)) && ip(&l) == Ipv4Addr::LOCALHOST,
                "{four}"
            );
        }
        let l = listen("[::1]:0").unwrap();
        assert!(reach("::1", port(&l)) && ip(&l) == Ipv6Addr::LOCALHOST);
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
