//! A plugin's window that is a web page. Our library web-view.dll stands where the plugin looks for
//! Microsoft's WebView2 (crates/web-view). It serves the page on the Push itself, and writes into a file
//! where it is. Here is the door to it for the user's browser, only while the window is open.
//!
//! It has a port of its own: the page of a plugin must not be able to do what ours can. origin.rs knows
//! this port and refuses it. Only a browser that has the session gets in: POST /api/plugins/window/web
//! gives a token, good once, and /__push/enter changes it into a cookie.
//!
//! `POST /__push/hand?1` (a button or a key is down in the page) and `?0` are for us: the plugin's program
//! must know that it is the user who changes something.
//!
//! What goes through is never logged.

use super::pace::Touch;
use super::{same, secret};
use crate::log;
use crate::plugins::disk::{plain, top};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// See docs/contract.md.
pub const PORT: u16 = 7705;
/// For the plugin, as Microsoft's loader wants it: EBWebView/x64/... below the folder in this variable.
pub const PROGRAM: &[u8] = include_bytes!("web-view.dll");
pub const PROGRAM_AT: &str = "EBWebView/x64/EmbeddedBrowserWebView.dll";
pub const FOLDER: &str = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";
/// Path of the file.
pub const FILE: &str = "PUSH_HACK_VIEW";

/// Of the file.
const MOST: u64 = 32 << 10;
const HEAD: usize = 64 << 10;
/// At the same time. A page keeps one, and a browser opens six more.
const OPEN: usize = 48;
const TOKEN: Duration = Duration::from_secs(30);
const PATIENCE: Duration = Duration::from_secs(20);
const LOOK: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 200_000_000,
};
const COOKIE: &str = "push_view";

/// Where the page is, as the library says it. Written by the plugin's process: nothing in it is sure.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    port: u16,
    key: String,
    number: u32,
    state: &'static str,
    /// x, y, width, height on the screen of the window
    at: [i32; 4],
    scale: f64,
    path: String,
}

impl Place {
    fn read(text: &str) -> Option<Place> {
        let (first, rest) = text.split_once('\n')?;
        let words: Vec<_> = first.split(' ').collect();
        let ["1", port, key, number, state, at @ .., scale] = &*words else {
            return None;
        };
        let state = ["open", "covered", "cannot"]
            .into_iter()
            .find(|s| s == state)?;
        let at: Vec<i32> = at.iter().map_while(|n| n.parse().ok()).collect();
        let scale = scale.parse().ok().filter(|s: &f64| s.is_finite())?;
        let path = rest.lines().next().unwrap_or_default();
        // "//host/x" would be another site
        let is_path = path.starts_with('/')
            && !path.starts_with("//")
            && path.bytes().all(|b| b.is_ascii_graphic() && b != b'\\');
        Some(Place {
            port: port.parse().ok()?,
            key: key
                .bytes()
                .all(|b| b.is_ascii_graphic())
                .then(|| (*key).to_owned())?,
            number: number.parse().ok()?,
            state,
            at: at.try_into().ok()?,
            scale: scale.clamp(0.25, 8.0),
            path: if is_path { path } else { "/" }.to_owned(),
        })
    }

    /// Everybody in the network can read it: not how to get in.
    fn json(&self) -> Value {
        let [x, y, width, height] = self.at;
        json!({
            "number": self.number, "state": self.state, "scale": self.scale,
            "x": x, "y": y, "width": width, "height": height,
        })
    }
}

#[derive(Default)]
struct Now {
    place: Option<Place>,
    token: Option<(String, Instant)>,
    /// "": nobody was let in
    cookie: String,
}

/// Of one window.
#[derive(Default)]
pub struct Web {
    folder: PathBuf,
    /// The library's file in it.
    name: String,
    now: Mutex<Now>,
    /// Our port is not free.
    shut: AtomicBool,
    /// Of the plugin's program, for a line.
    input: Option<File>,
    over: AtomicBool,
    open: AtomicUsize,
    touch: Touch,
}

impl Web {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has the page moved? Not only now and then: a menu that opens over it must show at once.
    fn look(&self) -> MutexGuard<'_, Now> {
        let read = || -> Option<Place> {
            let mut text = String::new();
            let file = plain(&top(&self.folder).ok()?, self.name.as_ref()).ok()?;
            file.take(MOST).read_to_string(&mut text).ok()?;
            Place::read(&text)
        };
        let mut place = read().filter(|_| !self.over.load(Ordering::Acquire));
        if let Some(place) = place.as_mut().filter(|_| self.shut.load(Ordering::Acquire)) {
            (place.port, place.state) = (0, "cannot"); // the page of the window says so
        }
        let mut now = self.now();
        now.place = place;
        now
    }

    /// null: the plugin has no web page.
    pub fn json(&self) -> Value {
        let now = self.look();
        now.place.as_ref().map_or(Value::Null, Place::json)
    }

    /// For the browser with the session. None: there is no page.
    pub fn token(&self) -> Option<String> {
        let mut now = self.look();
        now.place.as_ref().filter(|place| place.port != 0)?;
        let token = secret();
        now.token = Some((token.clone(), Instant::now() + TOKEN));
        Some(token)
    }
}

/// The file and the port, as long as the window is open.
pub struct Door {
    web: Arc<Web>,
    serves: Option<JoinHandle<()>>,
}

impl Door {
    /// `file`: what `FILE` says.
    pub fn new(file: &Path, touch: Touch, input: Option<File>) -> Door {
        let name = file.file_name().unwrap_or_default();
        Door {
            web: Arc::new(Web {
                folder: file.parent().unwrap_or(file).to_owned(),
                name: name.to_string_lossy().into_owned(),
                touch,
                input,
                ..Web::default()
            }),
            serves: None,
        }
    }

    pub fn web(&self) -> Arc<Web> {
        self.web.clone()
    }

    /// Opens the port when the plugin has a page. Most plugins have none.
    pub fn look(&mut self) {
        self.look_at(PORT);
    }

    fn look_at(&mut self, port: u16) {
        let shut = self.web.shut.load(Ordering::Acquire);
        if self.serves.is_some() || shut || self.web.look().place.is_none() {
            return;
        }
        match open(port).and_then(|door| serve(self.web.clone(), door)) {
            Ok(serves) => self.serves = Some(serves),
            Err(e) => {
                log::line(&format!("window: port {port}: {e}"));
                self.web.shut.store(true, Ordering::Release);
            }
        }
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.web.over.store(true, Ordering::Release);
        *self.web.now() = Now::default();
        if let Some(serves) = self.serves.take() {
            let _ = serves.join(); // the next window needs the port
        }
    }
}

/// As port 7701: a Mac finds push.local with IPv6.
fn open(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).or_else(|e| match e.kind() {
        ErrorKind::AddrInUse => Err(e),
        _ => TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)),
    })
}

fn serve(web: Arc<Web>, door: TcpListener) -> io::Result<JoinHandle<()>> {
    door.set_nonblocking(true)?;
    let run = move || {
        while !web.over.load(Ordering::Acquire) {
            let _ = poll(&mut [PollFd::new(&door, PollFlags::IN)], Some(&LOOK));
            let Ok((stream, _)) = door.accept() else {
                continue;
            };
            if web.open.fetch_add(1, Ordering::AcqRel) >= OPEN {
                web.open.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            let one = web.clone();
            let begun = thread::Builder::new().name("window page".into());
            let begun = begun.spawn(move || {
                let _ = answer(&one, &stream);
                let _ = stream.shutdown(Shutdown::Both);
                one.open.fetch_sub(1, Ordering::AcqRel);
            });
            if begun.is_err() {
                web.open.fetch_sub(1, Ordering::AcqRel);
            }
        }
    };
    thread::Builder::new()
        .name("window pages".into())
        .spawn(run)
}

fn say(mut to: &TcpStream, status: &str, more: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\n{more}Content-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    );
    to.write_all(head.as_bytes())
}

/// The head without its last empty line, and what came after it.
fn head(mut from: &TcpStream) -> io::Result<(String, Vec<u8>)> {
    let (mut data, mut piece) = (Vec::new(), [0; 8 << 10]);
    loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = data.split_off(end + 4);
            data.truncate(end);
            let head = String::from_utf8(data).map_err(|_| ErrorKind::InvalidData)?;
            return Ok((head, rest));
        }
        let n = from.read(&mut piece)?;
        if n == 0 || data.len() > HEAD {
            return Err(ErrorKind::InvalidData.into());
        }
        data.extend(&piece[..n]);
    }
}

/// Not for the plugin: the browser's cookies are ours, and each connection is for one request.
const OUT: [&str; 5] = [
    "cookie",
    "connection",
    "keep-alive",
    "upgrade",
    "x-push-key",
];

fn answer(web: &Web, browser: &TcpStream) -> io::Result<()> {
    browser.set_nonblocking(false)?;
    browser.set_nodelay(true)?;
    browser.set_read_timeout(Some(PATIENCE))?;
    browser.set_write_timeout(Some(PATIENCE))?;
    let (head, rest) = head(browser)?;
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut words = first.split(' ');
    let (method, path) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let headers: Vec<_> = lines.filter_map(|line| line.split_once(':')).collect();
    let find = |name: &str| {
        let mut all = headers.iter();
        let found = all.find(|(n, _)| n.eq_ignore_ascii_case(name));
        found.map_or("", |(_, value)| value.trim())
    };
    if let Some(token) = path.strip_prefix("/__push/enter?") {
        return enter(web, browser, token);
    }
    let cookie = find("cookie").split(';').find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        (name == COOKIE).then_some(value)
    });
    let place = {
        let now = web.now();
        let is_in = !now.cookie.is_empty() && cookie.is_some_and(|c| same(c, &now.cookie));
        now.place.clone().filter(|_| is_in)
    };
    // the page of a hack has the same cookies, but another port
    let origin = find("origin");
    let is_own = origin
        .split_once("://")
        .is_some_and(|(_, o)| o == find("host"));
    let place = place.filter(|_| origin.is_empty() || is_own);
    let Some(place) = place else {
        return say(browser, "403 Forbidden", "");
    };
    if !["GET", "HEAD"].contains(&method) {
        web.touch.now_touched();
    }
    if let Some(on) = path.strip_prefix("/__push/hand?") {
        if let (Some(mut input), "POST") = (web.input.as_ref(), method) {
            // a few bytes at once: they do not mix with another line
            input.write_all(if on == "1" { b"hand 1\n" } else { b"hand 0\n" })?;
        }
        return say(browser, "204 No Content", "");
    }
    let mut asks = format!("{first}\r\n");
    for (name, value) in &headers {
        if !OUT.iter().any(|out| out.eq_ignore_ascii_case(name)) {
            asks.push_str(&format!("{name}:{value}\r\n"));
        }
    }
    asks.push_str(&format!(
        "X-Push-Key: {}\r\nConnection: close\r\n\r\n",
        place.key
    ));
    let to = SocketAddr::from((Ipv4Addr::LOCALHOST, place.port));
    let Ok(plugin) = TcpStream::connect_timeout(&to, PATIENCE) else {
        return say(browser, "502 Bad Gateway", "");
    };
    plugin.set_nodelay(true)?;
    (&plugin).write_all(asks.as_bytes())?;
    (&plugin).write_all(&rest)?;
    browser.set_read_timeout(None)?;
    thread::scope(|scope| {
        let up = || {
            let (mut from, mut to) = (browser, &plugin);
            let _ = io::copy(&mut from, &mut to);
            let _ = to.shutdown(Shutdown::Both);
        };
        let (mut from, mut to) = (&plugin, browser);
        thread::Builder::new().spawn_scoped(scope, up)?;
        let done = io::copy(&mut from, &mut to);
        let _ = browser.shutdown(Shutdown::Both); // ends the other one
        done.map(|_| ())
    })
}

/// Once, also when the token is wrong.
fn enter(web: &Web, browser: &TcpStream, token: &str) -> io::Result<()> {
    let more = {
        let mut now = web.now();
        let good = now.token.take();
        let good = good.is_some_and(|(t, until)| same(&t, token) && Instant::now() < until);
        match now.place.as_ref().filter(|_| good).map(|p| p.path.clone()) {
            Some(path) => {
                // the browser that came before is out
                now.cookie = secret();
                Some(format!(
                    "Location: {path}\r\nSet-Cookie: {COOKIE}={}; Path=/; HttpOnly; SameSite=Strict\r\n",
                    now.cookie
                ))
            }
            None => None,
        }
    };
    match more {
        Some(more) => say(browser, "303 See Other", &more),
        None => say(browser, "403 Forbidden", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const GOOD: &str = "1 4000 abc 3 open 10 20 1440 892 2.000\n/index.html?x=1\n";

    #[test]
    fn reads_what_the_library_says() {
        let place = Place::read(GOOD).unwrap();
        assert_eq!((place.port, &*place.key, place.number), (4000, "abc", 3));
        assert_eq!((place.at, place.scale), ([10, 20, 1440, 892], 2.0));
        assert_eq!(place.path, "/index.html?x=1");
        let text = place.json().to_string();
        assert!(!text.contains("abc") && !text.contains("4000"), "{text}");
        for bad in [
            "",
            "1 2 3\n/\n",
            "2 4000 abc 3 open 10 20 1440 892 2\n/\n",
            "1 4000 abc 3 other 10 20 1440 892 2\n/\n",
            "1 4000 abc 3 open 10 20 1440 x 2\n/\n",
            "1 4000 abc 3 open 10 20 1440 892 NaN\n/\n",
            "1 70000 abc 3 open 10 20 1440 892 2\n/\n",
            "1 4000 a\rc 3 open 10 20 1440 892 2\n/\n",
        ] {
            assert_eq!(Place::read(bad), None, "{bad}");
        }
        for path in [
            "//evil.example/",
            "x",
            "",
            "/a b",
            "/\\evil.example",
            "/a\rb",
        ] {
            let text = format!("1 4000 abc 3 open 0 0 1 1 1\n{path}\n");
            assert_eq!(Place::read(&text).unwrap().path, "/", "{path}");
        }
    }

    fn ask(port: u16, text: &str) -> String {
        let mut to = TcpStream::connect(("127.0.0.1", port)).unwrap();
        to.write_all(text.as_bytes()).unwrap();
        let mut all = Vec::new();
        let _ = to.read_to_end(&mut all);
        String::from_utf8_lossy(&all).into_owned()
    }

    #[test]
    fn only_the_browser_of_the_session_gets_in() {
        let folder = std::env::temp_dir().join(format!("window-web-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // stands for the library: gives back what it is asked
        let library = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = library.local_addr().unwrap().port();
        thread::spawn(move || {
            for stream in library.incoming() {
                let mut stream = stream.unwrap();
                let (head, mut body) = head(&stream).unwrap();
                while head.contains("POST") && body.len() < 5 {
                    let mut more = [0; 5];
                    let n = stream.read(&mut more).unwrap();
                    body.extend(&more[..n]);
                }
                let body = String::from_utf8(body).unwrap();
                let _ = write!(stream, "HTTP/1.1 200 OK\r\n\r\n{head}|{body}");
            }
        });
        // not one that Linux gives to other connections
        let is_free = |port: &u16| TcpListener::bind(("127.0.0.1", *port)).is_ok();
        let port = (20_000..30_000).find(is_free).unwrap();
        let input = File::create(folder.join("input")).unwrap();
        let mut door = Door::new(&folder.join("view-1"), Touch::default(), Some(input));
        let web = door.web();
        door.look_at(port);
        assert_eq!((web.json(), web.token()), (Value::Null, None));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());

        fs::write(folder.join("view-1"), GOOD.replace("4000", &at.to_string())).unwrap();
        door.look_at(port);
        assert_eq!(web.json()["width"], 1440);
        let get = |cookie: &str, more: &str| {
            let head = "GET /a.js HTTP/1.1\r\nHost: push:7705\r\nCookie: x=1; push_view=";
            ask(port, &format!("{head}{cookie}\r\n{more}\r\n"))
        };
        assert!(get("", "").starts_with("HTTP/1.1 403"));
        let enter = |token: &str| ask(port, &format!("GET /__push/enter?{token} HTTP/1.1\r\n\r\n"));
        let token = web.token().unwrap();
        assert!(enter("wrong").starts_with("HTTP/1.1 403"));
        assert!(enter(&token).starts_with("HTTP/1.1 403")); // the wrong one has used it up
        let token = web.token().unwrap();
        let let_in = enter(&token);
        assert!(let_in.starts_with("HTTP/1.1 303"), "{let_in}");
        assert!(let_in.contains("Location: /index.html?x=1\r\n"));
        assert!(let_in.contains("HttpOnly; SameSite=Strict\r\n"));
        assert!(enter(&token).starts_with("HTTP/1.1 403"));

        let cookie = let_in.split_once("push_view=").unwrap().1;
        let cookie = cookie.split_once(';').unwrap().0;
        let got = get(cookie, "X-Push-Key: mine\r\n");
        assert!(got.starts_with("HTTP/1.1 200"), "{got}");
        assert!(got.contains("GET /a.js HTTP/1.1") && got.contains("X-Push-Key: abc"));
        assert!(!got.contains("push_view") && !got.contains("mine"), "{got}");
        assert!(get(cookie, "Origin: http://push:7711\r\n").starts_with("HTTP/1.1 403"));
        let post = format!(
            "POST /x HTTP/1.1\r\nHost: push:7705\r\nOrigin: http://push:7705\r\nCookie: push_view={cookie}\r\nContent-Length: 5\r\n\r\nhello"
        );
        assert!(ask(port, &post).ends_with("|hello"));

        for on in ["1", "0"] {
            let head =
                format!("POST /__push/hand?{on} HTTP/1.1\r\nHost: push:7705\r\nCookie: push_view=");
            assert!(ask(port, &format!("{head}{cookie}\r\n\r\n")).starts_with("HTTP/1.1 204"));
            assert!(ask(port, &format!("{head}no\r\n\r\n")).starts_with("HTTP/1.1 403"));
        }
        let hands = fs::read_to_string(folder.join("input")).unwrap();
        assert_eq!(hands, "hand 1\nhand 0\n");

        // another browser takes the window over
        assert!(enter(&web.token().unwrap()).starts_with("HTTP/1.1 303"));
        assert!(get(cookie, "").starts_with("HTTP/1.1 403"));
        drop(door);
        // a child of another test can hold the port for a moment, between fork and exec
        crate::tests::go::until("the port is free", || {
            TcpStream::connect(("127.0.0.1", port)).is_err()
        });
        assert_eq!(web.json(), Value::Null);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_library_is_for_windows() {
        assert!(PROGRAM.starts_with(b"MZ"));
        let name = b"CreateWebViewEnvironmentWithOptionsInternal\0";
        assert!(PROGRAM.windows(name.len()).any(|w| w == name));
    }
}
