//! In front: port 7701 for everybody in the network. Limits, the log line of each request, paths as Go's
//! ServeMux reads them, and what is no route of a slice: the page, `/api/status`, the WebSocket.

pub mod file;
mod pages;
pub mod pin;

use crate::link::Asks;
use crate::log;
use crate::query::{Query, unescaped};
use crate::web::{App, BUFFER, HEADERS, Refused, THREAD_WAIT, busy};
use crate::{origin, rest};
use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::http::header::{HOST, LOCATION, ORIGIN};
use axum::http::{HeaderValue, Method, Request, StatusCode, Uri, Version};
use axum::response::{IntoResponse, Response};
use hyper::body::{Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::{Service, service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use std::convert::Infallible;
use std::future::{pending, poll_fn};
use std::io::{self, ErrorKind};
use std::net::IpAddr;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::task::JoinSet;
use tokio::time::{Sleep, sleep, timeout};

/// Connections at the same time, also those that wait for the next request. More wait to be taken.
const OPEN: usize = 400;
/// Requests at the same time. One more waits `THREAD_WAIT`, then it is refused.
const RUN: usize = 256;
/// For the head of a request, and between two of them.
const HEAD: Duration = Duration::from_secs(120);
/// Without a byte of the body that we want to read.
const STALL: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// Without a byte that goes out.
const SEND: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 300 });

/// Of hack.json, only for us.
#[derive(Clone, Default)]
pub struct Front {
    pub version: String,
    pub port: u16,
}

/// The two ends of the connection of a request: the browser, and our address there.
#[derive(Clone, Copy)]
pub struct Ends {
    pub to: IpAddr,
    pub from: IpAddr,
}

/// What each request needs.
struct Desk {
    app: Arc<App>,
    routes: TowerToHyperService<Router>,
    places: Arc<Semaphore>,
}

/// What nobody outside may ask.
fn hidden(path: &[u8]) -> bool {
    path.starts_with(b"/inside/")
}

/// `slices`: all routes of them. The first: for requests from inside.
pub fn routes(app: &Arc<App>, front: Front, slices: Router) -> Router {
    origin::gate(pages::routes(app, front).merge(pin::needs_screen(app, slices)))
}

/// Until `end`. Then all connections are dropped, and with them their open uploads.
pub async fn serve(
    listener: TcpListener,
    app: Arc<App>,
    routes: Router,
    end: impl Future<Output = ()>,
) {
    let desk = Arc::new(Desk {
        app,
        routes: TowerToHyperService::new(routes),
        places: Arc::new(Semaphore::new(RUN)),
    });
    let room = Arc::new(Semaphore::new(OPEN));
    let mut open = JoinSet::new();
    let mut end = pin!(end);
    loop {
        let mut next = pin!(async {
            let place = room.clone().acquire_owned().await;
            (place, listener.accept().await)
        });
        let next = poll_fn(|cx| {
            while let Poll::Ready(Some(_)) = open.poll_join_next(cx) {}
            if end.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            next.as_mut().poll(cx).map(Some)
        });
        let Some((place, stream)) = next.await else {
            break;
        };
        match stream {
            Ok((stream, _)) => {
                let desk = desk.clone();
                open.spawn(async move {
                    let _place = place;
                    connection(stream, desk).await;
                });
            }
            // the client is gone already, or too many files are open here
            Err(e) => {
                if e.kind() != ErrorKind::ConnectionAborted {
                    log::line(&format!("accept: {e}"));
                }
                sleep(Duration::from_millis(100)).await;
            }
        }
    }
    drop(listener);
    open.shutdown().await;
}

async fn connection(stream: TcpStream, desk: Arc<Desk>) {
    let _ = stream.set_nodelay(true);
    let ends = match (stream.peer_addr(), stream.local_addr()) {
        (Ok(to), Ok(from)) => Some(Ends {
            to: to.ip(),
            from: from.ip(),
        }),
        _ => None,
    };
    let (take, taken) = oneshot::channel::<Asks>();
    let take = Mutex::new(Some(take));
    let service = service_fn(|mut request| {
        if let Some(ends) = ends {
            request.extensions_mut().insert(ends);
        }
        answer(&desk, &take, request)
    });
    let io = TokioIo::new(Moving::new(stream));
    let mut served = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD)
        .max_buf_size(BUFFER)
        .max_headers(HEADERS)
        .serve_connection(io, service);
    let mut taken = pin!(taken);
    let asks = poll_fn(|cx| {
        // Err: client went away, or a bad request, which hyper has answered
        if Pin::new(&mut served).poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        match taken.as_mut().poll(cx) {
            Poll::Ready(Ok(asks)) => Poll::Ready(Some(asks)),
            _ => Poll::Pending,
        }
    });
    let asks = asks.await;
    let stream = served.into_parts().io.into_inner().inner;
    let Some(asks) = asks else {
        return rest::close(stream).await;
    };
    if let Ok(stream) = stream.into_std() {
        desk.app.socket(asks, stream);
    }
}

type Take = Mutex<Option<oneshot::Sender<Asks>>>;

async fn answer(
    desk: &Desk,
    take: &Take,
    request: Request<Incoming>,
) -> Result<Response, Infallible> {
    let raw = request.uri().path().as_bytes();
    let path = unescaped(raw, false).unwrap_or_else(|| raw.to_vec());
    let mut done = Done {
        line: format!("{} {}", request.method(), log::plain(&path)),
        began: Instant::now(),
        _place: None,
    };
    let (no, bad) = (|e: Refused| Ok(e.into_response()), StatusCode::BAD_REQUEST);
    if request.version() == Version::HTTP_11 && !request.headers().contains_key(HOST) {
        return no(Refused::new(
            bad,
            "400 Bad Request: missing required Host header",
        ));
    }
    if hidden(&path) {
        return Ok(origin::everybody(nothing().into_response()));
    }
    let mut request = request.map(Body::new);
    match tidy(&path, request.uri()) {
        Tidy::Right => {}
        Tidy::So(uri) => *request.uri_mut() = uri,
        Tidy::Go(to) => {
            let to = [(LOCATION, to)];
            return Ok(origin::everybody(
                (StatusCode::TEMPORARY_REDIRECT, to).into_response(),
            ));
        }
    }
    if path == b"/api/plugins/window/ws" && request.method() != Method::OPTIONS {
        let Some(asks) = asks(&request) else {
            let no = Refused::new(bad, "WebSocket required");
            return Ok(origin::everybody(no.into_response()));
        };
        let take = take.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(take) = take {
            let _ = take.send(asks);
            return pending().await; // the connection is not ours any more
        }
    }
    match timeout(THREAD_WAIT, desk.places.clone().acquire_owned()).await {
        Ok(place) => done._place = place.ok(),
        Err(_) => return no(busy()),
    }
    let stalled = Arc::new(AtomicBool::new(false));
    if !request.body().is_end_stream() {
        let stalled = stalled.clone();
        request = request.map(|body| {
            Body::new(Waits {
                body,
                stalled,
                limit: None,
            })
        });
    }
    let Ok(answer) = desk.routes.call(request).await;
    if stalled.load(Ordering::Relaxed) {
        let why = "The request was cut off: no data came for too long.";
        let mut answer = Refused::new(bad, why).into_response();
        let close = HeaderValue::from_static("close");
        answer.headers_mut().insert("connection", close);
        return Ok(answer);
    }
    Ok(answer.map(|body| Body::new(Sent { body, _done: done })))
}

pub fn nothing() -> Refused {
    Refused::new(StatusCode::NOT_FOUND, "404 page not found")
}

pub fn wrong(text: String) -> Refused {
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text)
}

/// The log line, when all has gone out or the client has gone.
struct Done {
    line: String,
    began: Instant,
    _place: Option<OwnedSemaphorePermit>,
}

impl Drop for Done {
    fn drop(&mut self) {
        log::line(&format!("{} {:.3?}", self.line, self.began.elapsed()));
    }
}

enum Tidy {
    Right,
    /// The same path without %.
    So(Uri),
    /// Go's mux sends the client to the path without "//" and "..".
    Go(HeaderValue),
}

fn tidy(path: &[u8], uri: &Uri) -> Tidy {
    let mut out: Vec<&[u8]> = Vec::new();
    for part in path.split(|b| *b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => _ = out.pop(),
            part => out.push(part),
        }
    }
    let mut clean = [b"/", &out.join(&b'/')[..]].concat();
    if path.ends_with(b"/") && clean.len() > 1 {
        clean.push(b'/');
    }
    let query = uri.query().map_or(String::new(), |q| format!("?{q}"));
    let mut plain = String::new();
    for b in &clean {
        match b {
            b'/' | b'-' | b'_' | b'.' | b'~' | b'+' | b'@' => plain.push(char::from(*b)),
            b if b.is_ascii_alphanumeric() => plain.push(char::from(*b)),
            b => plain.push_str(&format!("%{b:02X}")),
        }
    }
    let right = plain == uri.path();
    let whole = plain + &query;
    if clean != path {
        return HeaderValue::from_str(&whole).map_or(Tidy::Right, Tidy::Go);
    }
    match whole.parse() {
        Ok(uri) if !right => Tidy::So(uri),
        _ => Tidy::Right,
    }
}

fn asks(request: &Request<Body>) -> Option<Asks> {
    let text = |name: &str| Some(request.headers().get(name)?.to_str().ok()?.to_owned());
    let key = text("sec-websocket-key").filter(|key| !key.is_empty())?;
    if request.method() != Method::GET || text("sec-websocket-version")? != "13" {
        return None;
    }
    let token = Query::new(request.uri().query());
    Some(Asks {
        host: text(HOST.as_str()).unwrap_or_default(),
        origin: text(ORIGIN.as_str()).unwrap_or_default(),
        key,
        token: String::from_utf8_lossy(token.get("token")).into_owned(),
    })
}

/// A body that must move. An error after `STALL`.
struct Waits {
    body: Body,
    stalled: Arc<AtomicBool>,
    limit: Option<Pin<Box<Sleep>>>,
}

impl HttpBody for Waits {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        if let Poll::Ready(piece) = Pin::new(&mut self.body).poll_frame(cx) {
            self.limit = None;
            return Poll::Ready(piece);
        }
        let limit = self.limit.get_or_insert_with(|| Box::pin(sleep(STALL)));
        ready!(limit.as_mut().poll(cx));
        self.stalled.store(true, Ordering::Relaxed);
        let why = io::Error::new(ErrorKind::TimedOut, "no data came for too long");
        Poll::Ready(Some(Err(axum::Error::new(why))))
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// An answer on its way out.
struct Sent {
    body: Body,
    _done: Done,
}

impl HttpBody for Sent {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// A connection. An error when nothing goes out for `SEND`: a client that sleeps would keep it.
struct Moving<S> {
    inner: S,
    limit: Option<Pin<Box<Sleep>>>,
}

impl<S> Moving<S> {
    fn new(inner: S) -> Moving<S> {
        Moving { inner, limit: None }
    }

    fn sent<T>(&mut self, cx: &mut Context, now: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if now.is_ready() {
            self.limit = None;
            return now;
        }
        let limit = self.limit.get_or_insert_with(|| Box::pin(sleep(SEND)));
        ready!(limit.as_mut().poll(cx));
        Poll::Ready(Err(ErrorKind::TimedOut.into()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Moving<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        into: &mut ReadBuf,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, into)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Moving<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let now = Pin::new(&mut self.inner).poll_write(cx, data);
        self.sent(cx, now)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        data: &[io::IoSlice],
    ) -> Poll<io::Result<usize>> {
        let now = Pin::new(&mut self.inner).poll_write_vectored(cx, data);
        self.sent(cx, now)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        let now = Pin::new(&mut self.inner).poll_flush(cx);
        self.sent(cx, now)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::part::Part;
    use axum::body::to_bytes;
    use axum::routing::any;
    use std::io::{Read, Write};
    use std::net::{Shutdown, SocketAddr, TcpStream as Client};
    use std::sync::mpsc::channel;
    use std::thread;

    /// A server until the end of the test program. Its part must live as long.
    fn begin(part: &Part) -> SocketAddr {
        let app = part.app.clone();
        let (tell, address) = channel();
        thread::spawn(move || {
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            runtime.enable_all().build().unwrap().block_on(async {
                let door = TcpListener::bind("127.0.0.1:0").await.unwrap();
                tell.send(door.local_addr().unwrap()).unwrap();
                let own = Router::new()
                    .route("/api/list", any(async || "list"))
                    .route("/inside/pin", any(async || "secret"))
                    .route("/big", any(async || vec![7u8; 64 << 20]))
                    .route(
                        "/body",
                        any(async |body: Body| match to_bytes(body, 1 << 20).await {
                            Ok(all) => format!("{} bytes", all.len()),
                            Err(_) => "broken".into(),
                        }),
                    )
                    .fallback(any(async || nothing()));
                let routes = routes(&app, Front::default(), own);
                serve(door, app, routes, pending()).await
            })
        });
        address.recv().unwrap()
    }

    fn say(to: SocketAddr, text: &str) -> Client {
        let mut client = Client::connect(to).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        client.write_all(text.as_bytes()).unwrap();
        client
    }

    /// Status, and all of the answer.
    fn ask(to: SocketAddr, text: &str) -> (u16, String) {
        let mut all = Vec::new();
        say(to, text).read_to_end(&mut all).unwrap();
        let all = String::from_utf8_lossy(&all).into_owned();
        (all[9..12].parse().unwrap(), all)
    }

    fn get(to: SocketAddr, path: &str) -> (u16, String) {
        ask(
            to,
            &format!("GET {path} HTTP/1.1\r\nHost: push\r\nConnection: close\r\n\r\n"),
        )
    }

    #[test]
    fn paths_as_in_go() {
        let part = Part::new();
        let to = begin(&part);
        for path in ["/api/list", "/api/%6cist", "/api/list?path=/a%20b"] {
            let (status, all) = get(to, path);
            assert!(status == 200 && all.ends_with("list"), "{path} {all}");
            assert!(all.contains("\r\nvary: Origin\r\n"), "{all}");
        }
        let everybody = "\r\naccess-control-allow-origin: *\r\naccess-control-allow-methods: GET, POST, DELETE, OPTIONS\r\naccess-control-allow-headers: Content-Type\r\n";
        for (path, want) in [
            ("//api/list?a=1", "/api/list?a=1"),
            ("/api/x/../list", "/api/list"),
            ("/api/%2e%2e/list", "/list"),
            ("/a%20b//", "/a%20b/"),
            ("/novnc", "/novnc/"),
            ("/novnc?a=1", "/novnc/?a=1"),
        ] {
            let (status, all) = get(to, path);
            assert_eq!(status, 307, "{path}");
            assert!(all.contains(everybody), "{path} {all}");
            assert!(
                all.contains(&format!("location: {want}\r\n")),
                "{path} {all}"
            );
        }
        for path in ["/inside/pin", "/%69nside/pin", "/ping", "/api/nothing"] {
            let (status, all) = get(to, path);
            assert!(
                status == 404 && all.ends_with("404 page not found\n"),
                "{path} {all}"
            );
            assert!(all.contains(everybody), "{path} {all}");
        }
        assert_eq!(
            ask(to, "GET / HTTP/1.1\r\nConnection: close\r\n\r\n").0,
            400
        ); // no Host
        assert_eq!(get(to, "/").0, 200);
    }

    #[test]
    fn a_body_that_stops_is_cut_off() {
        let part = Part::new();
        let to = begin(&part);
        let head = "POST /body HTTP/1.1\r\nHost: push\r\nContent-Length: 10\r\n";
        let (status, all) = ask(to, &format!("{head}Connection: close\r\n\r\n0123456789"));
        assert!(status == 200 && all.ends_with("10 bytes"), "{all}");
        let (status, all) = ask(to, &format!("{head}\r\n012"));
        assert!(
            status == 400 && all.contains("The request was cut off:"),
            "{all}"
        );
    }

    #[test]
    fn who_does_not_read_is_dropped() {
        let part = Part::new();
        let to = begin(&part);
        let mut client = say(to, "GET /big HTTP/1.1\r\nHost: push\r\n\r\n");
        thread::sleep(SEND + Duration::from_secs(1));
        let mut all = Vec::new();
        let _ = client.read_to_end(&mut all); // can be an error too
        assert!(all.len() < 64 << 20, "{}", all.len());
    }

    #[test]
    fn a_websocket_leaves_with_its_connection() {
        let part = Part::new();
        let (tell, heard) = channel();
        part.app.on_socket(move |asks, mut stream| {
            stream.set_nonblocking(false).unwrap();
            stream.write_all(b"taken").unwrap();
            stream.shutdown(Shutdown::Both).unwrap();
            tell.send((asks.host, asks.origin, asks.key, asks.token))
                .unwrap();
        });
        let to = begin(&part);
        let head = "GET /api/plugins/window/ws?token=a%2Fb HTTP/1.1\r\nHost: push:1\r\nOrigin: http://push:1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: k\r\n";
        let mut client = say(to, &format!("{head}Sec-WebSocket-Version: 13\r\n\r\n"));
        let mut all = String::new();
        client.read_to_string(&mut all).unwrap();
        assert_eq!(all, "taken");
        let want = ["push:1", "http://push:1", "k", "a/b"].map(String::from);
        assert_eq!(<[String; 4]>::from(heard.recv().unwrap()), want);
        let mut old = say(to, &format!("{head}Sec-WebSocket-Version: 8\r\n\r\n"));
        let mut some = [0; 12];
        old.read_exact(&mut some).unwrap();
        assert_eq!(&some, b"HTTP/1.1 400");
    }
}
