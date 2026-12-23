//! HTTP over the connections that Go sends, and the life of the program. The slices have the routes.

use crate::link::{Hello, Link, Message};
use crate::{log, tmp};
use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::{CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use std::convert::Infallible;
use std::fs::File;
use std::future::poll_fn;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::task::Poll;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::{JoinSet, spawn_blocking};

/// Blocking code at the same time.
const THREADS: usize = 24;
/// For the one before us to end.
const FOLDER_WAIT: Duration = Duration::from_secs(3);
/// After the link has closed: for running work, then for all. Go promises 1 s.
const WORK_WAIT: Duration = Duration::from_millis(500);
const END_WAIT: Duration = Duration::from_millis(800);

const BUG: &str = "Push Manager has a bug here, see its log";

/// Work that runs or waits for a thread, and the server itself.
static BUSY: AtomicUsize = AtomicUsize::new(0);

struct Busy;

impl Busy {
    fn new() -> Busy {
        BUSY.fetch_add(1, Ordering::SeqCst);
        Busy
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What all slices share. What only one needs, it makes itself in `routes`.
#[allow(dead_code)] // slices need it
pub struct App {
    pub hello: Hello,
    pub link: Link,
    tmp: OnceLock<File>,
    quiet: AtomicBool,
    at_end: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}

#[allow(dead_code)] // slices need it
impl App {
    /// The opened folder files-tmp: ours alone, on the disk of /data. Empty at the start.
    pub fn tmp(&self) -> &File {
        self.tmp.get().expect("set before the routes are made")
    }

    /// Push Manager started quietly, before a system update: open nothing of the Push app.
    pub fn quiet(&self) -> bool {
        self.quiet.load(Ordering::Relaxed)
    }

    /// Runs when Go has ended, right before we do: remove open temporary files. 300 ms at most.
    pub fn at_end(&self, f: impl FnOnce() + Send + 'static) {
        self.at_end.lock().unwrap().push(Box::new(f));
    }
}

/// An error for the user, as Go's http.Error.
#[derive(Debug)]
pub struct Refused {
    pub status: StatusCode,
    pub text: String,
}

impl Refused {
    #[allow(dead_code)] // slices need it
    pub fn new(status: StatusCode, text: impl Into<String>) -> Refused {
        let text = text.into();
        Refused { status, text }
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let kind = (CONTENT_TYPE, "text/plain; charset=utf-8");
        let headers = [kind, (X_CONTENT_TYPE_OPTIONS, "nosniff")];
        (self.status, headers, self.text + "\n").into_response()
    }
}

fn bug() -> Refused {
    Refused {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        text: BUG.into(),
    }
}

/// Runs blocking code on its own thread, to its end, also when the client has gone. A panic is an
/// error of this request only.
#[allow(dead_code)] // slices need it
pub async fn work<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    let busy = Busy::new();
    let done = spawn_blocking(move || {
        let _busy = busy;
        f()
    });
    done.await.unwrap_or_else(|_| Err(bug()))
}

/// The whole program. Comes back only with an error at the start: the end of Go ends it.
pub fn run(slices: &[&str], routes: impl FnOnce(Arc<App>) -> Router) -> io::Error {
    let Err(e) = start(slices, routes);
    e
}

fn start(slices: &[&str], routes: impl FnOnce(Arc<App>) -> Router) -> io::Result<Infallible> {
    std::panic::set_hook(Box::new(|info| log::line(&format!("panic: {info}"))));
    let began = Instant::now();
    let (link, hello) = Link::from_stdin()?;
    let app = Arc::new(App {
        quiet: AtomicBool::new(hello.quiet),
        hello,
        link,
        tmp: OnceLock::new(),
        at_end: Mutex::default(),
    });

    // before anything that waits: this thread sees that Go has ended
    let (send, messages) = unbounded_channel();
    let ears = app.clone();
    thread::Builder::new().name("link".into()).spawn(move || {
        ears.link.listen(|message| _ = send.send(message));
        drop(send);
        end(ears)
    })?;

    let folder = tmp::take(&app.hello.config_dir, FOLDER_WAIT)?;
    let old = tmp::leftovers(&folder);
    let _ = app.tmp.set(folder);
    let routes = around(routes(app.clone()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(THREADS)
        .build()?;
    log::line(&format!(
        "ready for {} {} after {} ms: {}",
        app.hello.name,
        app.hello.version,
        began.elapsed().as_millis(),
        slices.join(", ")
    ));
    app.link.ready(slices)?;
    if !old.is_empty() {
        let app = app.clone();
        thread::Builder::new().spawn(move || tmp::remove(app.tmp(), old))?;
    }

    let busy = Busy::new();
    runtime.block_on(serve(routes, messages, &app));
    drop(busy);
    loop {
        thread::park(); // `end` ends us. runtime lives: work still runs
    }
}

/// Go has ended. Nothing new comes in, so give running work a moment, then end whatever happens.
fn end(app: Arc<App>) -> ! {
    let start = Instant::now();
    let (done, wait) = mpsc::channel();
    let last = move || {
        while BUSY.load(Ordering::SeqCst) > 0 && start.elapsed() < WORK_WAIT {
            sleep(Duration::from_millis(5));
        }
        let all = std::mem::take(&mut *app.at_end.lock().unwrap());
        for f in all {
            let _ = catch_unwind(AssertUnwindSafe(f)); // logged by the hook
        }
        let _ = done.send(());
    };
    if thread::Builder::new().spawn(last).is_ok() {
        let _ = wait.recv_timeout(END_WAIT);
    }
    std::process::exit(0)
}

/// Until the link closes. Then all connections are dropped, and with them their open uploads.
async fn serve(routes: Router, mut messages: UnboundedReceiver<Message>, app: &App) {
    let routes = TowerToHyperService::new(routes);
    let mut open = JoinSet::new();
    loop {
        let next = poll_fn(|cx| {
            while let Poll::Ready(Some(_)) = open.poll_join_next(cx) {}
            messages.poll_recv(cx)
        });
        let stream = match next.await {
            Some(Message::Conn(stream)) => stream,
            Some(Message::Quiet(on)) => {
                app.quiet.store(on, Ordering::Relaxed);
                continue;
            }
            None => return open.shutdown().await, // dropping the set would only mark them
        };
        let stream = match UnixStream::from_std(stream) {
            Ok(stream) => stream,
            Err(e) => {
                log::line(&format!("conn: {e}"));
                continue;
            }
        };
        // no time limits here, Go has them. an idle connection stays until Go closes it
        let served = http1::Builder::new()
            .header_read_timeout(None)
            .serve_connection(TokioIo::new(stream), routes.clone());
        open.spawn(async { _ = served.await }); // Err: client went away
    }
}

fn around(slices: Router) -> Router {
    let nothing = async || Refused {
        status: StatusCode::NOT_FOUND,
        text: "404 page not found".into(),
    };
    slices
        .route("/ping", any(async || "ok\n")) // Go asks it when an answer takes long
        .fallback(nothing)
        .layer(from_fn(catch))
}

/// A panic in a route: 500, and the connection lives on.
async fn catch(request: Request, next: Next) -> Response {
    let mut answer = pin!(next.run(request));
    poll_fn(|cx| {
        catch_unwind(AssertUnwindSafe(|| answer.as_mut().poll(cx)))
            .unwrap_or_else(|_| Poll::Ready(bug().into_response()))
    })
    .await
}
