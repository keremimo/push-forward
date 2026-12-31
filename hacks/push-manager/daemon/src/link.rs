//! What the slices need from the rest of the program: their turn, downloads, a PIN on the screen, the
//! settings.

use crate::https::{Client, Download};
use crate::run::Stop;
use crate::turns::{Held, Turns};
use crate::update;
use crate::web::Refused;
use crate::{log, presets};
use axum::http::StatusCode;
use serde_json::Value;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

/// Clones are the same.
#[derive(Clone)]
pub struct Link(Arc<Here>);

struct Here {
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

/// Settings, fixed until the end. `quiet` changes: ask `App::quiet`.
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
    /// Slices that work here. A test can have less.
    pub owns: Vec<String>,
    /// Of the slice "plugins". None: not here, as in some tests. The same for the next three.
    pub plugins: Option<Paths>,
    /// Of the slice "updates".
    pub updates: Option<update::Paths>,
    /// Of the slice "presets".
    pub presets: Option<presets::Paths>,
    /// Live's folder Remote Scripts, for the slice "live".
    pub script: Option<PathBuf>,
    /// recipes.json, see `plugins::recipe`.
    pub recipes: Vec<Value>,
    /// Our own, "A=b", to start Live with.
    pub environment: Vec<String>,
    /// Of our yabridge, see `winplugins`. "": this build has none.
    pub bridge_url: String,
    /// Another start of us, after the one before ended.
    pub again: bool,
    /// The one before had the buttons, and the watcher gave them back: Live's lights are missing.
    pub freed: bool,
}

/// Of the slice "plugins". All absolute.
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

impl Link {
    pub fn here(hello: &Hello) -> Link {
        let slug = hello.updates.as_ref().map_or("push-manager", |u| &u.slug);
        Link(Arc::new(Here {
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

    /// Who draws a PIN. Comes back at once.
    pub fn on_show(&self, f: impl Fn(Vec<Line>, u64) -> io::Result<()> + Send + Sync + 'static) {
        let _ = self.0.show.set(Box::new(f));
    }

    /// Who keeps the names of new plugins.
    pub fn on_newest(&self, f: impl Fn(&[String]) -> Result<(), String> + Send + Sync + 'static) {
        let _ = self.0.newest.set(Box::new(f));
    }

    fn over(&self) -> MutexGuard<'_, bool> {
        self.0.over.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The end of the program begins.
    pub fn close(&self) {
        *self.over() = true;
        self.0.ends.notify_all();
    }

    /// Until `close`.
    pub fn await_end(&self) {
        drop(self.0.ends.wait_while(self.over(), |over| !*over));
    }

    /// After false no new step begins.
    pub fn open(&self) -> bool {
        !*self.over()
    }

    /// 409 with a text for the user when something else has the turn. Our own state comes first, see
    /// `Owner::begin`.
    pub fn turn(&self, what: Turn) -> Result<Held, Refused> {
        let held = self.0.turns.take(what);
        held.map_err(|text| Refused::new(StatusCode::CONFLICT, text))
    }

    /// It runs, or not any more: safestart/offer.rs knows it.
    pub fn system_update(&self, runs: bool) {
        self.0.turns.system_update(runs);
    }

    pub fn in_system_update(&self) -> bool {
        self.0.turns.in_system_update()
    }

    /// Only https. `stop` ends it within a moment, also in the middle of a `read`. Read until 0 comes:
    /// only that says that there was no trouble. The hash is not checked here.
    pub fn fetch(&self, url: &str, size: u64, stop: &Stop) -> io::Result<Download> {
        let (here, url) = (self.0.clone(), url.to_owned());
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
            return Download::begin(get, stop);
        }
        let get = move |to: &mut UnixStream| here.client.download(&url, size, to);
        Download::begin(get, stop)
    }

    /// Plugins that Live has loaded for the first time. Safe start names them when Live then crashes.
    pub fn newest(&self, names: &[String]) {
        if let Err(e) = self.0.newest.get().map_or(Ok(()), |f| f(names)) {
            log::line(&format!("safestart: newest plugins: {e}"));
        }
    }

    /// A PIN on the Push's screen: lines, each with its size, for so many seconds. None: it goes away.
    pub fn show(&self, lines: &[(&str, u8)], seconds: u64) -> io::Result<()> {
        let own = |(text, size): &(&str, u8)| (String::from(*text), *size);
        let nobody = || Err(io::Error::other("nobody has the screen"));
        let show = self.0.show.get();
        show.map_or_else(nobody, |f| f(lines.iter().map(own).collect(), seconds))
    }
}

#[cfg(test)]
impl Link {
    /// The turns, and all downloads from now on.
    pub fn played(&self) -> (Turns, std::sync::mpsc::Receiver<Wanted>) {
        let (server, asked) = std::sync::mpsc::channel();
        assert!(self.0.server.set(server).is_ok());
        (self.0.turns.clone(), asked)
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
        // not there, or null: empty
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
                Value::Null if from.get("roots").is_some() => Some(Vec::new()),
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
                Value::Null => String::new(),
                url => url.as_str().map(String::from).ok_or("bridge_url")?,
            },
            // only the watcher says them
            again: from["again"] == true,
            freed: from["freed"] == true,
        })
    }

    /// May we begin work of this slice by ourselves, without a request?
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
