//! The routes of all slices, and the life of the worker (watch.rs). Its connections come from front.rs, or
//! from Go while Go is in front.

use crate::files::steps::Steps;
use crate::front::{self, Front, pin::Shown};
use crate::link::{Asks, Hello, Link, Message};
use crate::safestart::{Guard, Hook, hook_in};
use crate::{brand, log, rest, tmp, watch};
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
use std::collections::HashMap;
use std::convert::Infallible;
use std::fs::File;
use std::future::poll_fn;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::task::Poll;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use tokio::runtime::Handle;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::{Semaphore, TryAcquireError};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout_at;

/// Exit code, if the Rust part before us still runs. Go then waits longer for the next start, and
/// does not count this one. The same number: heldCode in src/rustpart/rustpart.go.
pub const HELD: i32 = 3;
/// Blocking code at the same time.
const THREADS: usize = 24;
/// For the one before us to end.
const FOLDER_WAIT: Duration = Duration::from_secs(2);
/// After the link has closed: for running work, then for all. Go promises 1 s.
const WORK_WAIT: Duration = Duration::from_millis(500);
const END_WAIT: Duration = Duration::from_millis(800);

/// For a free thread, if all work.
pub const THREAD_WAIT: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 10 });
/// One connection, each direction. hyper's own limit is 400 KB. A longer request head gets 431.
pub const BUFFER: usize = 64 << 10;
/// In one request, else 431. hyper's own limit is 100. It makes a list of 64 bytes for each while it
/// reads a head, for each request: 32 KB, gone after it. So not more than we need: 500, and Go's own.
pub const HEADERS: usize = 512;

const BUSY: &str = "Push Manager is busy. Try again in a moment.";
const BUG: &str = "Push Manager has a bug here, see its log";

/// A free thread. Closed: Go has ended, no work begins any more.
static PLACES: Semaphore = Semaphore::const_new(THREADS);
/// The server still has connections.
static SERVES: AtomicBool = AtomicBool::new(false);

/// What all slices share. What only one needs, it makes itself in `routes`.
#[allow(dead_code)] // slices need it
pub struct App {
    pub hello: Hello,
    pub link: Link,
    tmp: OnceLock<File>,
    steps: OnceLock<Arc<Steps>>,
    quiet: AtomicBool,
    at_end: Arc<Mutex<Ends>>,
    sockets: OnceLock<Sockets>,
    before_restart: OnceLock<Box<dyn Fn() + Send + Sync>>,
    battery: OnceLock<Box<dyn Fn() -> Option<Battery> + Send + Sync>>,
    has_screen: OnceLock<Box<dyn Fn() -> bool + Send + Sync>>,
    /// Is a PIN on the screen?
    pub pin: Shown,
    /// All routes, for requests from inside. Not set while Go is in front.
    pub inside: OnceLock<(Handle, Router)>,
}

/// Percent, and a word for the page.
pub type Battery = (u8, &'static str);

/// Takes a WebSocket request. Comes back at once.
type Sockets = Box<dyn Fn(Asks, TcpStream) + Send + Sync>;

#[allow(dead_code)] // slices need it
impl App {
    /// Who gets the WebSocket requests. Only one can.
    pub fn on_socket(&self, f: impl Fn(Asks, TcpStream) + Send + Sync + 'static) {
        let _ = self.sockets.set(Box::new(f));
    }

    /// Who has the screen lets go of it here, before Live restarts. Only one can.
    pub fn on_restart(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.before_restart.set(Box::new(f));
    }

    pub fn before_restart(&self) {
        if let Some(f) = self.before_restart.get() {
            f();
        }
    }

    /// Who hears the Push tells the battery. Only one can.
    pub fn on_battery(&self, f: impl Fn() -> Option<Battery> + Send + Sync + 'static) {
        let _ = self.battery.set(Box::new(f));
    }

    /// Can a picture be shown? Who has the screen says it. Only one can.
    pub fn on_screen(&self, f: impl Fn() -> bool + Send + Sync + 'static) {
        let _ = self.has_screen.set(Box::new(f));
    }

    pub fn has_screen(&self) -> bool {
        self.has_screen.get().is_some_and(|f| f())
    }

    /// Gives a WebSocket request on.
    pub fn socket(&self, asks: Asks, stream: TcpStream) {
        if let Some(take) = self.sockets.get() {
            take(asks, stream);
        }
    }

    pub fn battery(&self) -> Option<Battery> {
        self.battery.get()?()
    }

    /// The opened folder files-tmp: ours alone, on the disk of /data. Empty at the start.
    pub fn tmp(&self) -> &File {
        self.tmp.get().expect("set before the routes are made")
    }

    /// For all that writes much, in any slice: they count together what waits for the disks.
    pub fn steps(&self) -> Arc<Steps> {
        let new = || Arc::new(Steps::new(self.tmp()));
        self.steps.get_or_init(new).clone()
    }

    fn new(hello: Hello, link: Link, tmp: OnceLock<File>) -> App {
        App {
            quiet: AtomicBool::new(hello.quiet),
            hello,
            link,
            tmp,
            steps: OnceLock::new(),
            at_end: Arc::default(),
            sockets: OnceLock::new(),
            before_restart: OnceLock::new(),
            battery: OnceLock::new(),
            has_screen: OnceLock::new(),
            pin: Shown::default(),
            inside: OnceLock::new(),
        }
    }

    /// May we begin this slice by ourselves? Else it belongs to Go.
    pub fn owns(&self, slice: &str) -> bool {
        self.hello.owns.iter().any(|s| s == slice)
    }

    /// Push Manager started quietly, before a system update: open nothing of the Push app.
    pub fn quiet(&self) -> bool {
        self.quiet.load(Ordering::Relaxed)
    }

    /// Runs `f` when Go has ended, right before we do: to remove a temporary file that is open. First
    /// make the file, then call this, and drop the answer when the file has its place. Each `f` has
    /// its own thread, and 300 ms. Too late: runs at once.
    pub fn at_end(&self, f: impl FnOnce() + Send + 'static) -> AtEnd {
        let mut ends = self.at_end.lock().unwrap();
        ends.last += 1;
        let number = ends.last;
        if ends.over {
            drop(ends);
            f();
        } else {
            ends.all.insert(number, Box::new(f));
        }
        AtEnd {
            ends: self.at_end.clone(),
            number,
        }
    }
}

#[cfg(test)]
impl App {
    /// Without a server and without a thread for the link, see `tests::part`.
    pub fn for_tests(hello: Hello, link: Link, tmp: File) -> App {
        App::new(hello, link, OnceLock::from(tmp))
    }

    pub fn set_quiet(&self, on: bool) {
        self.quiet.store(on, Ordering::Relaxed);
    }

    /// The functions of `at_end`, as when Go ends.
    pub fn run_ends(&self) {
        let all = {
            let mut ends = self.at_end.lock().unwrap();
            ends.over = true;
            std::mem::take(&mut ends.all)
        };
        all.into_values().for_each(|f| f());
    }
}

#[derive(Default)]
struct Ends {
    all: HashMap<u64, Box<dyn FnOnce() + Send>>,
    last: u64,
    over: bool, // they run, or have run
}

/// Takes the function of `App::at_end` back when dropped.
#[must_use]
pub struct AtEnd {
    ends: Arc<Mutex<Ends>>,
    number: u64,
}

impl Drop for AtEnd {
    fn drop(&mut self) {
        let f = self.ends.lock().unwrap().all.remove(&self.number);
        drop(f); // lock is free again: it can hold anything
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

/// No thread free, or no answer from Go.
pub fn busy() -> Refused {
    Refused::new(StatusCode::SERVICE_UNAVAILABLE, BUSY)
}

fn bug() -> Refused {
    Refused {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        text: BUG.into(),
    }
}

/// Runs blocking code on its own thread. Once begun it runs to its end, also when the client has
/// gone. A panic is an error of this request only. No thread free for 10 s: 503, and `f` never runs.
/// `f` must not wait for the network or for other work: it would hold a thread. It touches no drive:
/// one that hangs could take all threads. Who does has a limit of its own, see files/drives.rs.
#[allow(dead_code)] // slices need it
pub async fn work<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    work_until(tokio::time::Instant::now() + THREAD_WAIT, f).await
}

/// The same for one that has waited for something else already.
pub async fn work_until<T: Send + 'static>(
    until: tokio::time::Instant,
    f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    let ends = || Refused::new(StatusCode::SERVICE_UNAVAILABLE, "Push Manager is ending.");
    let place = match PLACES.try_acquire() {
        Err(TryAcquireError::NoPermits) => match timeout_at(until, PLACES.acquire()).await {
            Ok(place) => place.map_err(|_| ends())?,
            Err(_) => return Err(busy()),
        },
        place => place.map_err(|_| ends())?,
    };
    let done = spawn_blocking(move || {
        let _place = place;
        f()
    });
    done.await.unwrap_or_else(|_| Err(bug()))
}

/// The part behind Go. Comes back only with an error at the start: the end of Go ends it.
pub fn run(slices: &[&str], routes: impl FnOnce(Arc<App>) -> Router) -> io::Error {
    std::panic::set_hook(Box::new(|info| log::line(&format!("panic: {info}"))));
    let begin = || {
        let (link, hello) = Link::from_stdin()?;
        start(link, hello, None, slices, routes)
    };
    let Err(e) = begin();
    e
}

/// The worker. `door`: port 7701, already open. Comes back only with an error at the start.
pub fn alone(
    mut hello: Hello,
    front: Front,
    door: TcpListener,
    routes: impl FnOnce(Arc<App>) -> Router,
) -> io::Error {
    std::panic::set_hook(Box::new(|info| log::line(&format!("panic: {info}"))));
    if let Some(paths) = &hello.plugins {
        let guard = Guard::new(&paths.push_display, Vec::new(), || false);
        // Push3 has the hook: the power cycle has not come yet, and Live needs us to give the screen back
        hello.quiet = guard.updating() && hook_in(Path::new("/proc")) != Hook::Yes;
        if hello.quiet {
            log::line("safestart: prepared for a system update: web page only, no screen, no MIDI");
            watch::free_screen(&paths.push_display);
        }
    }
    if !hello.again {
        log::line(&format!(
            "{} {} ({} {}) starting on :{}",
            hello.name,
            front.version,
            brand::NAME,
            hello.version,
            front.port
        ));
        let roots: Vec<_> = hello.roots.iter().map(|r| r.to_string_lossy()).collect();
        log::line(&format!("Allowed roots: {}", roots.join(", ")));
    }
    let Err(e) = start(Link::here(&hello), hello, Some((front, door)), &[], routes);
    e
}

/// Another installer put its own line into the start script of Push3: Push3 has the hook all the same.
/// Then nothing of the update is safe any more, and Live and the hook need us.
fn end_quiet(app: &App) {
    while app.quiet() {
        sleep(Duration::from_secs(5));
        if hook_in(Path::new("/proc")) == Hook::Yes {
            log::line("safestart: Push3 has the hook all the same: normal start");
            app.quiet.store(false, Ordering::Relaxed);
        }
    }
}

/// After `run` or `alone`.
pub fn exit(e: io::Error) -> ! {
    if e.kind() == io::ErrorKind::ResourceBusy {
        std::process::exit(HELD) // no line: who starts us says it, but not each time
    }
    log::line(&format!("ends: {e}"));
    std::process::exit(1)
}

fn start(
    link: Link,
    hello: Hello,
    front: Option<(Front, TcpListener)>,
    slices: &[&str],
    routes: impl FnOnce(Arc<App>) -> Router,
) -> io::Result<Infallible> {
    push_midi::log_to(log::line);
    push_screen::log_to(log::line);
    let began = Instant::now();
    let app = Arc::new(App::new(hello, link, OnceLock::new()));

    // before anything that waits: this thread sees that Go, or the program, has ended
    let (send, messages) = unbounded_channel();
    let ears = app.clone();
    thread::Builder::new().name("link".into()).spawn(move || {
        let code = exit_code(|| ears.link.listen(|message| _ = send.send(message)));
        drop(send);
        let _ = catch_unwind(AssertUnwindSafe(|| end(&ears.at_end)));
        std::process::exit(code)
    })?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(THREADS)
        .build()?;
    let mut term = {
        let _in = runtime.enter();
        signal(SignalKind::terminate())?
    };
    let (folder, old) = tmp::take(&app.hello.config_dir, FOLDER_WAIT)?;
    let _ = app.tmp.set(folder);
    if app.quiet() && front.is_some() {
        let app = app.clone();
        thread::Builder::new()
            .name("quiet".into())
            .spawn(move || end_quiet(&app))?;
    }
    let routes = around(routes(app.clone()));
    let ears = app.clone();
    runtime.spawn(async move {
        term.recv().await;
        ears.link.close(); // same way out
    });
    if front.is_some() {
        runtime.spawn(watch::answer());
    }
    if !slices.is_empty() || front.is_some() {
        log::line(&format!(
            "ready for {} {} after {} ms{}{}",
            app.hello.name,
            app.hello.version,
            began.elapsed().as_millis(),
            if slices.is_empty() { "" } else { ": " },
            slices.join(", ")
        ));
    }
    app.link.ready(slices)?;
    if !old.is_empty() {
        let app = app.clone();
        thread::Builder::new().spawn(move || tmp::remove(app.tmp(), old))?;
    }

    SERVES.store(true, Ordering::SeqCst);
    match front {
        None => runtime.block_on(serve(routes, messages, &app)),
        Some((front, door)) => {
            let _ = app.inside.set((runtime.handle().clone(), routes.clone()));
            let routes = front::routes(&app, front, routes);
            runtime.block_on(async {
                let door = tokio::net::TcpListener::from_std(door)?;
                let mut messages = messages;
                let end = async move { while messages.recv().await.is_some() {} };
                front::serve(door, app.clone(), routes, end).await;
                io::Result::Ok(())
            })?;
        }
    }
    SERVES.store(false, Ordering::SeqCst);
    loop {
        thread::park(); // `end` ends us. runtime lives: work still runs
    }
}

/// 0: Go has closed the link. 1: it broke, or we have a bug.
fn exit_code(listen: impl FnOnce() -> io::Result<()>) -> i32 {
    match catch_unwind(AssertUnwindSafe(listen)) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            log::line(&format!("control link: {e}"));
            1
        }
        Err(_) => 1, // logged by the hook
    }
}

/// Nothing new begins. Running work gets a moment, then the functions of `at_end`.
fn end(ends: &Mutex<Ends>) {
    let start = Instant::now();
    PLACES.close();
    let works = || SERVES.load(Ordering::SeqCst) || PLACES.available_permits() < THREADS;
    while works() && start.elapsed() < WORK_WAIT {
        sleep(Duration::from_millis(5));
    }
    let all = {
        let mut ends = ends.lock().unwrap();
        ends.over = true;
        std::mem::take(&mut ends.all)
    };
    let (runs, wait) = mpsc::channel::<()>();
    for f in all.into_values() {
        let runs = runs.clone();
        // own threads: one can hang on a drive
        let begun = thread::Builder::new().spawn(move || {
            let _runs = runs;
            f()
        });
        if let Err(e) = begun {
            log::line(&format!("at the end: {e}"));
        }
    }
    drop(runs);
    let _ = wait.recv_timeout(END_WAIT.saturating_sub(start.elapsed())); // until all have dropped it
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
            Some(Message::Socket(asks, stream)) => {
                app.socket(asks, stream);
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
        let mut served = http1::Builder::new()
            .header_read_timeout(None)
            .max_buf_size(BUFFER)
            .max_headers(HEADERS)
            .serve_connection(TokioIo::new(stream), routes.clone());
        open.spawn(async {
            let _ = (&mut served).await; // Err: client went away, or a bad request, which hyper has answered
            rest::close(served.into_parts().io.into_inner()).await
        });
    }
}

fn around(slices: Router) -> Router {
    let nothing = async || front::nothing();
    slices
        .route("/ping", any(async || "ok\n")) // Go asks it when an answer takes long
        .fallback(nothing)
        .layer(from_fn(catch))
}

/// A panic in a route: 500, and the connection lives on if the body has ended.
async fn catch(request: Request, next: Next) -> Response {
    rest::answer(request, async |request| {
        let mut answer = pin!(next.run(request));
        poll_fn(|cx| {
            catch_unwind(AssertUnwindSafe(|| answer.as_mut().poll(cx)))
                .unwrap_or_else(|_| Poll::Ready(bug().into_response()))
        })
        .await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_link_or_a_panic_ends_with_1() {
        assert_eq!(exit_code(|| Ok(())), 0);
        assert_eq!(exit_code(|| Err(io::Error::other("made up"))), 1);
        assert_eq!(exit_code(|| panic!("asked for")), 1);
    }

    // from outside not to be seen: waiting work goes with its connection too
    #[test]
    fn the_end_lets_no_work_begin() {
        let name = "web::tests::the_end_in_a_process_of_its_own";
        let out = std::process::Command::new("/proc/self/exe")
            .args(["--exact", name, "--ignored"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
    }

    #[test]
    #[ignore = "another one starts it: no work can begin here any more"]
    fn the_end_in_a_process_of_its_own() {
        end(&Mutex::default());
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let done = runtime.unwrap().block_on(work(|| -> Result<(), _> {
            panic!("began");
        }));
        assert_eq!(done.unwrap_err().text, "Push Manager is ending.");
    }
}
