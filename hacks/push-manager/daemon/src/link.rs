//! What the slices need from the rest of the program: their turn, downloads, a PIN on the screen, the
//! settings. All of it is here, or Go has it (`go`, the old way).

mod go;

use crate::https::{self, Client};
use crate::run::Stop;
use crate::turns::{self, Turns};
use crate::update::{self, Bar};
use crate::web::Refused;
use crate::{log, presets};
use axum::http::StatusCode;
use rustix::net::SocketType;
use rustix::net::sockopt::socket_type;
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

/// Did Go start us?
pub fn from_go() -> bool {
    socket_type(io::stdin()) == Ok(SocketType::SEQPACKET)
}

/// Clones are the same.
#[derive(Clone)]
pub enum Link {
    Go(go::Go),
    Here(Arc<Here>),
}

/// Without Go.
pub struct Here {
    turns: Turns,
    over: Mutex<bool>,
    ends: Condvar,
    client: Client,
    show: OnceLock<Box<Show>>,
    newest: OnceLock<Box<Newest>>,
    /// Tests: who gives the bytes of a download, in place of the network.
    #[cfg(test)]
    server: OnceLock<std::sync::mpsc::Sender<Wanted>>,
}

/// A download that a test answers: bytes into `to`, then the word. The word closes `to` here.
#[cfg(test)]
pub struct Wanted {
    pub url: String,
    pub size: u64,
    pub to: UnixStream,
    pub word: std::sync::mpsc::Sender<Result<(), String>>,
}

/// A line for the screen, and its size.
pub type Line = (String, u8);
type Show = dyn Fn(Vec<Line>, u64) -> io::Result<()> + Send + Sync;
type Newest = dyn Fn(&[String]) -> Result<(), String> + Send + Sync;

/// What for. Who comes second is refused, but never `Recover`.
#[allow(dead_code)] // plugins need it
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    Job,
    Change,
    Restart,
    Recover,
    /// An update of Push Hack: from the press until we end, or it has failed.
    Update,
    /// Hacks go off or on for a system update.
    Prepare,
}

/// A turn. Gives it back when dropped, also after a panic.
#[must_use]
#[allow(dead_code)] // only dropped
pub enum Held {
    Go(go::Held),
    Here(turns::Held),
}

/// The body of a download, as it comes. No limit in all, 60 s without a byte. Its end (0 bytes) comes
/// only when all went well. Else an error: half a sentence.
#[must_use = "dropped, the download ends"]
pub enum Download {
    Go(go::Download),
    Here(https::Download),
}

impl Read for Download {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self {
            Download::Go(from) => from.read(into),
            Download::Here(from) => from.read(into),
        }
    }
}

/// Settings, fixed until the end. `quiet` changes: ask `App::quiet`.
#[allow(dead_code)] // slices need them
pub struct Hello {
    pub version: String,
    pub name: String,
    pub config_dir: PathBuf,
    pub roots: Vec<PathBuf>,
    pub show_hidden: bool,
    pub read_only: bool,
    pub max_upload_mb: u64,
    pub quiet: bool,
    pub files: PathBuf,
    pub media: PathBuf,
    /// Slices that we may begin by ourselves. Others can still belong to Go.
    pub owns: Vec<String>,
    /// None: a Go that does not know this slice.
    pub plugins: Option<Paths>,
    /// Of the slice "updates". None: a Go that does not know it.
    pub updates: Option<update::Paths>,
    /// Of the slice "presets". None: the same.
    pub presets: Option<presets::Paths>,
    /// Live's folder Remote Scripts, for the slice "live". None: the same.
    pub script: Option<PathBuf>,
    /// recipes.json, see `plugins::recipe`.
    pub recipes: Vec<Value>,
    /// Go's own, "A=b", to start Live with.
    pub environment: Vec<String>,
    /// Of our yabridge, see `winplugins`. "": this build has none.
    pub bridge_url: String,
    /// Another start of us, after the one before ended.
    pub again: bool,
    /// The one before had the buttons, and Go gave them back: Live's lights are missing.
    pub freed: bool,
}

/// Of the slice "plugins". All absolute.
#[allow(dead_code)] // plugins need them
#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    /// ours: state.json, tmp/, staged/
    pub dir: PathBuf,
    pub vst3: PathBuf,
    /// the User Library, all of it
    pub library: PathBuf,
    /// folder with "Live 12..." in it
    pub configs: PathBuf,
    /// Live's plugin database, the file
    pub database: PathBuf,
    /// plugin-folders.json
    pub folders: PathBuf,
    /// folder of settings.json, cache.json, configs.json
    pub racks: PathBuf,
    /// folder of Push Display
    pub push_display: PathBuf,
    /// Preferences.cfg.bak
    pub backup: PathBuf,
    /// live-stopped
    pub marker: PathBuf,
}

/// A WebSocket request, from its header and its address.
pub struct Asks {
    pub host: String,
    pub origin: String,
    pub key: String,
    pub token: String,
}

impl Asks {
    fn read(from: &Value) -> Option<Asks> {
        let text = |key: &str| from[key].as_str().map(String::from);
        Some(Asks {
            host: text("host")?,
            origin: text("origin")?,
            key: text("key")?,
            token: text("token")?,
        })
    }
}

/// After hello.
pub enum Message {
    Conn(UnixStream),
    Quiet(bool),
    /// a browser's own connection, before our answer to its WebSocket request
    Socket(Asks, TcpStream),
}

impl Link {
    pub fn from_stdin() -> io::Result<(Link, Hello)> {
        let (go, hello) = go::Go::from_stdin()?;
        Ok((Link::Go(go), hello))
    }

    pub fn here(hello: &Hello) -> Link {
        let slug = hello.updates.as_ref().map_or("push-manager", |u| &u.slug);
        Link::Here(Arc::new(Here {
            turns: Turns::new(hello.plugins.as_ref().map(|p| p.marker.clone())),
            over: Mutex::new(false),
            ends: Condvar::new(),
            client: Client::new(slug.into()),
            show: OnceLock::new(),
            newest: OnceLock::new(),
            #[cfg(test)]
            server: OnceLock::new(),
        }))
    }

    /// Without Go: who draws a PIN. Comes back at once.
    pub fn on_show(&self, f: impl Fn(Vec<Line>, u64) -> io::Result<()> + Send + Sync + 'static) {
        if let Link::Here(here) = self {
            let _ = here.show.set(Box::new(f));
        }
    }

    /// Without Go: who keeps the names of new plugins.
    pub fn on_newest(&self, f: impl Fn(&[String]) -> Result<(), String> + Send + Sync + 'static) {
        if let Link::Here(here) = self {
            let _ = here.newest.set(Box::new(f));
        }
    }

    /// Names of the slices that work here.
    pub fn ready(&self, slices: &[&str]) -> io::Result<()> {
        match self {
            Link::Go(go) => go.ready(slices),
            Link::Here(_) => Ok(()),
        }
    }

    /// Go sends an open file. None: we do it ourselves.
    pub fn hand_over(&self, file: &File) -> io::Result<Option<u64>> {
        match self {
            Link::Go(go) => go.hand_over(file).map(Some),
            Link::Here(_) => Ok(None),
        }
    }

    /// A connection for one HTTP request to Go's own routes. None: there is no Go.
    pub fn ask(&self) -> io::Result<Option<UnixStream>> {
        match self {
            Link::Go(go) => go.ask().map(Some),
            Link::Here(_) => Ok(None),
        }
    }

    /// The end of the program begins.
    pub fn close(&self) {
        match self {
            Link::Go(go) => go.close(),
            Link::Here(here) => {
                *here.over.lock().unwrap_or_else(PoisonError::into_inner) = true;
                here.ends.notify_all();
            }
        }
    }

    /// Each message of Go, until the program ends. Err: the link broke.
    pub fn listen(&self, take: impl FnMut(Message)) -> io::Result<()> {
        match self {
            Link::Go(go) => go.listen(take),
            Link::Here(here) => {
                let over = here.over.lock().unwrap_or_else(PoisonError::into_inner);
                let ended = here.ends.wait_while(over, |over| !*over);
                drop(ended);
                Ok(())
            }
        }
    }

    /// After false no new step begins.
    pub fn open(&self) -> bool {
        match self {
            Link::Go(go) => go.open(),
            Link::Here(here) => !*here.over.lock().unwrap_or_else(PoisonError::into_inner),
        }
    }

    /// 409 with a text for the user when something else has the turn. Go can take 5 s: call it from a
    /// thread. Our own state comes first, see `Owner::begin`.
    pub fn turn(&self, what: Turn) -> Result<Held, Refused> {
        match self {
            Link::Go(go) => go.turn(what).map(Held::Go),
            Link::Here(here) => match here.turns.take(what) {
                Ok(held) => Ok(Held::Here(held)),
                Err(text) => Err(Refused::new(StatusCode::CONFLICT, text)),
            },
        }
    }

    /// Only https. `stop` ends it within a moment, also in the middle of a `read`. Read until 0 comes:
    /// only that says that there was no trouble. The hash is not checked here.
    pub fn fetch(&self, url: &str, size: u64, stop: &Stop) -> io::Result<Download> {
        match self {
            Link::Go(go) => go.fetch(url, size, stop).map(Download::Go),
            Link::Here(here) => {
                let (here, url) = (here.clone(), url.to_owned());
                #[cfg(test)]
                if let Some(server) = here.server.get().cloned() {
                    let get = move |to: &mut UnixStream| {
                        let (word, comes) = std::sync::mpsc::channel();
                        let to = to.try_clone().unwrap();
                        let wanted = Wanted {
                            url,
                            size,
                            to,
                            word,
                        };
                        server.send(wanted).map_err(|e| e.to_string())?;
                        comes.recv().unwrap_or_else(|e| Err(e.to_string()))
                    };
                    return https::Download::begin(get, stop).map(Download::Here);
                }
                let get = move |to: &mut UnixStream| here.client.download(&url, size, to);
                https::Download::begin(get, stop).map(Download::Here)
            }
        }
    }

    /// Plugins that Live has loaded for the first time. Safe start names them when Live then crashes.
    pub fn newest(&self, names: &[String]) {
        let done = match self {
            Link::Go(go) => return go.newest(names),
            Link::Here(here) => here.newest.get().map_or(Ok(()), |f| f(names)),
        };
        if let Err(e) = done {
            log::line(&format!("safestart: newest plugins: {e}"));
        }
    }

    /// For the bar on the screen, when Go draws it.
    pub fn update(&self, bar: &Bar) -> io::Result<()> {
        match self {
            Link::Go(go) => go.update(bar),
            Link::Here(_) => Ok(()),
        }
    }

    /// A PIN on the Push's screen: lines, each with its size, for so many seconds. None: it goes away.
    pub fn show(&self, lines: &[(&str, u8)], seconds: u64) -> io::Result<()> {
        match self {
            Link::Go(go) => go.show(lines, seconds),
            Link::Here(here) => {
                let own = |(text, size): &(&str, u8)| (String::from(*text), *size);
                let nobody = || Err(io::Error::other("nobody has the screen"));
                let show = here.show.get();
                show.map_or_else(nobody, |f| f(lines.iter().map(own).collect(), seconds))
            }
        }
    }
}

#[cfg(test)]
impl Link {
    /// And the end of Go.
    pub fn for_tests() -> (Link, std::os::fd::OwnedFd) {
        let (go, end) = go::Go::for_tests();
        (Link::Go(go), end)
    }

    /// The turns, and all downloads from now on. Only without Go.
    pub fn played(&self) -> (Turns, std::sync::mpsc::Receiver<Wanted>) {
        let Link::Here(here) = self else {
            panic!("Go has them")
        };
        let (server, asked) = std::sync::mpsc::channel();
        assert!(here.server.set(server).is_ok());
        (here.turns.clone(), asked)
    }

    /// Each `send` fails after it.
    pub fn close_to_send(&self) {
        if let Link::Go(go) = self {
            go.close_to_send();
        }
    }
}

impl Hello {
    /// Err: name of the field that is missing or wrong. Fields that we do not know are fine.
    pub fn read(from: &Value) -> Result<Hello, &'static str> {
        let text = |key| from[key].as_str().map(String::from).ok_or(key);
        let yes = |key| from[key].as_bool().ok_or(key);
        // we run in /, a relative path would be another one
        let absolute = |v: &Value| v.as_str().map(PathBuf::from).filter(|p| p.is_absolute());
        let path = |key| absolute(&from[key]).ok_or(key);
        // not there, in a Go before this slice, or null, an empty list in Go
        let list = |key| match &from[key] {
            Value::Null => Ok(Vec::new()),
            all => all.as_array().cloned().ok_or(key),
        };
        let texts = |key| {
            let text = |v: Value| v.as_str().map(String::from).ok_or(key);
            list(key)?.into_iter().map(text).collect::<Result<_, _>>()
        };
        let plugins = match &from["plugins"] {
            Value::Null => None,
            all => Some(Paths::read(|key| absolute(&all[key])).ok_or("plugins")?),
        };
        Ok(Hello {
            version: text("version")?,
            name: text("name")?,
            config_dir: path("config_dir")?,
            roots: match &from["roots"] {
                Value::Null if from.get("roots").is_some() => Some(Vec::new()), // empty list in Go
                roots => roots
                    .as_array()
                    .and_then(|all| all.iter().map(absolute).collect()),
            }
            .ok_or("roots")?,
            show_hidden: yes("show_hidden")?,
            read_only: yes("read_only")?,
            max_upload_mb: from["max_upload_mb"].as_u64().ok_or("max_upload_mb")?,
            quiet: yes("quiet")?,
            files: path("files")?,
            media: path("media")?,
            owns: texts("owns")?,
            plugins,
            updates: match &from["updates"] {
                Value::Null => None,
                all => Some(update::Paths::read(all).ok_or("updates")?),
            },
            presets: match &from["presets"] {
                Value::Null => None,
                all => Some(presets::Paths::read(all).ok_or("presets")?),
            },
            script: match &from["script"] {
                Value::Null => None,
                _ => Some(path("script")?),
            },
            recipes: list("recipes")?,
            environment: texts("environment")?,
            bridge_url: match &from["bridge_url"] {
                Value::Null => String::new(), // a Go before this
                url => url.as_str().map(String::from).ok_or("bridge_url")?,
            },
            // a Go before this never says them
            again: from["again"] == true,
            freed: from["freed"] == true,
        })
    }

    /// May we begin work of this slice by ourselves, without a request?
    #[allow(dead_code)] // plugins need it
    pub fn owns(&self, slice: &str) -> bool {
        self.owns.iter().any(|s| s == slice)
    }
}

impl Paths {
    fn read(path: impl Fn(&str) -> Option<PathBuf>) -> Option<Paths> {
        Some(Paths {
            dir: path("dir")?,
            vst3: path("vst3")?,
            library: path("library")?,
            configs: path("configs")?,
            database: path("database")?,
            folders: path("folders")?,
            racks: path("racks")?,
            push_display: path("push_display")?,
            backup: path("backup")?,
            marker: path("marker")?,
        })
    }
}
