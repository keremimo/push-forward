//! /api/live/plugin-folders: the user's own folders for plugins, in plugin-folders.json.

use crate::owner::{Now, Owner};
use crate::racks::top::{May, There, Top};
use crate::web::{Refused, work};
use axum::Router;
use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use serde_json::{Map, Value, json};
use std::fmt::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

/// All routes are here. false: Go answers them.
pub const READY: bool = true;

/// Of a name. The panel font has only ASCII.
const LONG: usize = 40;
const DEEP: usize = 8;
/// Of the whole file, and of one change.
const MOST: usize = 1 << 20;
const EDIT: usize = 64 << 10;

const STARTS: &str = "Push Manager is still starting. Try again in a moment.";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub name: String,
    pub plugins: Vec<String>,
    pub folders: Vec<Folder>,
}

/// The whole file. None: no list in it, Go writes null then.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree(Option<Vec<Folder>>);

fn valid(name: &str) -> bool {
    (1..=LONG).contains(&name.len())
        && name == name.trim()
        && name
            .bytes()
            .all(|b| (b' '..=b'~').contains(&b) && b != b'/')
}

fn check(name: &str) -> Result<(), String> {
    match valid(name) {
        true => Ok(()),
        false => Err(format!("bad folder name {}", quoted(name))),
    }
}

fn deep(levels: usize) -> Result<(), String> {
    match levels <= DEEP {
        true => Ok(()),
        false => Err(format!("folders nested deeper than {DEEP}")),
    }
}

/// Go's %+q.
fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        let _ = match c {
            '"' | '\\' => write!(out, "\\{c}"),
            ' '..='~' => write!(out, "{c}"),
            '\x07' => write!(out, "\\a"),
            '\x08' => write!(out, "\\b"),
            '\x0b' => write!(out, "\\v"),
            '\x0c' => write!(out, "\\f"),
            '\n' | '\r' | '\t' => write!(out, "{}", c.escape_default()),
            '\0'..='\x7f' => write!(out, "\\x{:02x}", c as u32),
            '\u{80}'..='\u{ffff}' => write!(out, "\\u{:04x}", c as u32),
            _ => write!(out, "\\U{:08x}", c as u32),
        };
    }
    out + "\""
}

/// Not there, or null: empty.
fn list<T>(
    from: &Map<String, Value>,
    key: &str,
    read: impl Fn(&Value) -> Result<T, String>,
) -> Result<Option<Vec<T>>, String> {
    match from.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(all)) => all.iter().map(read).collect::<Result<_, _>>().map(Some),
        Some(_) => Err(format!("{key} is no list")),
    }
}

fn text(from: &Value) -> Result<String, String> {
    let text = from.as_str().map(String::from);
    text.ok_or_else(|| "a name is no text".into())
}

/// A key of ours in other letters is an error: Go reads it, so it may not be lost without a word.
fn object<'a>(from: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>, String> {
    let all = from.as_object().ok_or("not a JSON object")?;
    let ours = |key: &str| {
        keys.iter()
            .any(|k| *k != key && k.eq_ignore_ascii_case(key))
    };
    match all.keys().find(|key| ours(key)) {
        Some(key) => Err(format!("{} must be in small letters", quoted(key))),
        None => Ok(all),
    }
}

impl Folder {
    fn read(from: &Value) -> Result<Folder, String> {
        let all = object(from, &["name", "plugins", "folders"])?;
        Ok(Folder {
            name: all.get("name").map_or(Ok(String::new()), text)?,
            plugins: list(all, "plugins", text)?.unwrap_or_default(),
            folders: list(all, "folders", Folder::read)?.unwrap_or_default(),
        })
    }

    fn json(&self) -> Value {
        let mut out = json!({ "name": self.name });
        if !self.plugins.is_empty() {
            out["plugins"] = json!(self.plugins);
        }
        if !self.folders.is_empty() {
            out["folders"] = self.folders.iter().map(Folder::json).collect();
        }
        out
    }
}

/// Go's rule: what is in the last folder counts too, so 7 levels are possible. Go reads this file
/// for the screen and refuses all of it otherwise.
fn check_all(folders: &[Folder], level: usize) -> Result<(), String> {
    deep(level)?;
    folders.iter().try_for_each(|f| {
        check(&f.name)?;
        check_all(&f.folders, level + 1)
    })
}

impl Tree {
    /// Names and depth are good too.
    fn read(from: &Value) -> Result<Tree, String> {
        let tree = Tree(list(object(from, &["folders"])?, "folders", Folder::read)?);
        tree.check()?;
        Ok(tree)
    }

    fn check(&self) -> Result<(), String> {
        check_all(self.0.as_deref().unwrap_or_default(), 1)
    }

    fn json(&self) -> Value {
        let list = |all: &Vec<Folder>| all.iter().map(Folder::json).collect();
        json!({ "folders": self.0.as_ref().map_or(Value::Null, list) })
    }

    /// Makes folders that are missing. There already: fine.
    fn add(&mut self, path: &[String], plugin: &str) -> Result<(), String> {
        if path.is_empty() || plugin.is_empty() {
            return Err("path and plugin are required".into());
        }
        deep(path.len())?;
        path.iter().try_for_each(|name| check(name))?;
        let mut at = &mut Folder::default();
        let mut folders = self.0.get_or_insert_default();
        for name in path {
            let n = folders.iter().position(|f| f.name == *name);
            let n = n.unwrap_or_else(|| {
                folders.push(Folder {
                    name: name.clone(),
                    ..Folder::default()
                });
                folders.len() - 1
            });
            at = &mut folders[n];
            folders = &mut at.folders;
        }
        if !at.plugins.iter().any(|p| p == plugin) {
            at.plugins.push(plugin.into());
        }
        Ok(())
    }

    /// The folder stays. Not there: fine.
    fn remove(&mut self, path: &[String], plugin: &str) {
        let Some((last, above)) = path.split_last() else {
            return;
        };
        let mut folders = self.0.as_mut();
        for name in above {
            let next = folders.and_then(|all| all.iter_mut().find(|f| f.name == *name));
            folders = next.map(|f| &mut f.folders);
        }
        if let Some(f) = folders.and_then(|all| all.iter_mut().find(|f| f.name == *last)) {
            f.plugins.retain(|p| p != plugin);
        }
    }

    /// Names of the folders that this plugin is in, the first ones in the file.
    pub fn path_of(&self, plugin: &str) -> Option<Vec<&str>> {
        fn find<'a>(folders: &'a [Folder], plugin: &str) -> Option<Vec<&'a str>> {
            folders.iter().find_map(|f| {
                let here = f.plugins.iter().any(|p| p == plugin);
                let mut path = match here {
                    true => Vec::new(),
                    false => find(&f.folders, plugin)?,
                };
                path.insert(0, &f.name);
                Some(path)
            })
        }
        find(self.0.as_deref()?, plugin)
    }
}

const ODD: &str = "this is not a plain file";

/// The file, in its opened folder.
pub struct File {
    top: Top,
    name: String,
}

impl File {
    pub fn at(owner: &Owner, may: &May) -> Result<File, String> {
        let path = &owner.paths.folders;
        let name = path.file_name().and_then(|name| name.to_str());
        Ok(File {
            top: Top::ours(&owner.app, may, path.parent().unwrap_or(Path::new("/")))?,
            name: name.ok_or("it has no name")?.into(),
        })
    }

    /// Not there: empty.
    pub fn load(&self) -> Result<Tree, String> {
        match self.top.read(&self.name, 16 * MOST as u64)? {
            There::Nothing => Ok(Tree::default()),
            There::Else => Err(ODD.into()),
            There::File(text) => {
                let all = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
                Tree::read(&all)
            }
        }
    }

    fn save(&self, tree: &Tree) -> Result<(), String> {
        // a link of the user stays. A file that cannot be read may be replaced
        if let Ok(There::Else) = self.top.read(&self.name, 16 * MOST as u64) {
            return Err(format!("{}: {ODD}", self.name));
        }
        let text = go_text(&tree.json(), 2) + "\n";
        self.top.put(&self.name, text.as_bytes())
    }
}

/// Only for a look, also while the owner starts: the file is always a whole one. Not there: empty.
pub fn look(file: &Path) -> Result<Vec<Folder>, String> {
    let text = match crate::whole::read(file, 16 * MOST as u64) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        text => text.map_err(|e| e.to_string())?,
    };
    let all = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    Ok(Tree::read(&all)?.0.unwrap_or_default())
}

/// As Go writes it: `spaces` for each level, and some letters as \u.
pub fn go_text(value: &Value, spaces: usize) -> String {
    let mut out = String::new();
    for line in format!("{value:#}").split_inclusive('\n') {
        let text = line.trim_start_matches(' '); // no line begins inside a text
        out.extend(std::iter::repeat_n(
            ' ',
            (line.len() - text.len()) / 2 * spaces,
        ));
        out += text;
    }
    go_letters(out)
}

pub fn go_letters(mut text: String) -> String {
    for c in ['<', '>', '&', '\u{2028}', '\u{2029}'] {
        if text.contains(c) {
            text = text.replace(c, &format!("\\u{:04x}", c as u32));
        }
    }
    text
}

fn wrong(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::BAD_REQUEST, text)
}

fn failed(text: String) -> Refused {
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text)
}

/// For folders and racks: another method, in plain text.
pub fn method(text: &str) -> Response {
    Refused::new(StatusCode::METHOD_NOT_ALLOWED, text).into_response()
}

/// For folders and racks: the answer, or `{"error": "...", "ok": false}`.
pub fn answer(done: Result<Value, Refused>) -> Response {
    let (status, text) = match done {
        Ok(value) => (StatusCode::OK, go_text(&value, 2)),
        Err(e) => {
            let text = json!({ "error": e.text, "ok": false }).to_string();
            (e.status, go_letters(text))
        }
    };
    let kind = [(CONTENT_TYPE, "application/json")];
    (status, kind, text + "\n").into_response()
}

/// For folders and racks: may this request read our files, or change them?
pub fn may(owner: &Owner, change: bool) -> Result<(), Refused> {
    if change && owner.app.hello.read_only {
        return Err(Refused::new(StatusCode::FORBIDDEN, "read-only mode"));
    }
    let no = |text: String| Err(Refused::new(StatusCode::CONFLICT, text));
    match owner.now() {
        Now::Starts => no(STARTS.into()),
        Now::Broken(why) => no(why),
        Now::Nothing | Now::Does(_) => Ok(()),
    }
}

/// For folders and racks: a small request, exactly one JSON object with these keys.
pub async fn body(request: Request, most: usize, keys: &[&str]) -> Result<Value, Refused> {
    let bad = |why: String| wrong(format!("bad JSON: {why}"));
    let body = to_bytes(request.into_body(), most).await;
    let body = body.map_err(|e| bad(e.to_string()))?;
    let all: Value = serde_json::from_slice(&body).map_err(|e| bad(e.to_string()))?;
    object(&all, keys).map_err(bad)?;
    if let Some(key) = keys.iter().find(|key| all[**key].is_null()) {
        return Err(bad(format!("{key} is missing")));
    }
    Ok(all)
}

/// Folders do not ask Go for the turn, as today: nothing else writes this file.
struct Folders {
    owner: Owner,
    /// From reading to saving.
    one: Mutex<()>,
}

pub fn routes(owner: Owner) -> Router {
    let all = Arc::new(Folders {
        owner,
        one: Mutex::default(),
    });
    macro_rules! route {
        ($f:expr) => {{
            let all = all.clone();
            any(async move |request: Request| $f(all, request).await)
        }};
    }
    let add = |tree: &mut Tree, path: &[String], plugin: &str| tree.add(path, plugin);
    let remove = |tree: &mut Tree, path: &[String], plugin: &str| {
        tree.remove(path, plugin);
        Ok(())
    };
    Router::new()
        .route("/api/live/plugin-folders", route!(whole))
        .route(
            "/api/live/plugin-folders/add",
            route!(async |all, request| edit(all, request, add).await),
        )
        .route(
            "/api/live/plugin-folders/remove",
            route!(async |all, request| edit(all, request, remove).await),
        )
}

impl Folders {
    async fn with(
        self: Arc<Self>,
        f: impl FnOnce(File) -> Result<Value, Refused> + Send + 'static,
    ) -> Result<Value, Refused> {
        work(move || {
            let _one = self.one.lock().unwrap_or_else(PoisonError::into_inner);
            let link = self.owner.app.link.clone();
            let may: May = Arc::new(move || link.open());
            f(File::at(&self.owner, &may).map_err(failed)?)
        })
        .await
    }
}

async fn whole(all: Arc<Folders>, request: Request) -> Response {
    let done = match *request.method() {
        Method::GET => read(all).await,
        Method::PUT => replace(all, request).await,
        _ => return method("GET or PUT required"),
    };
    answer(done)
}

async fn read(all: Arc<Folders>) -> Result<Value, Refused> {
    may(&all.owner, false)?;
    all.with(|file| {
        let tree = file.load();
        let tree = tree.map_err(|e| Refused::new(StatusCode::UNPROCESSABLE_ENTITY, e))?;
        let tree = Tree(tree.0.or(Some(Vec::new())));
        Ok(json!({ "config": tree.json(), "ok": true }))
    })
    .await
}

async fn replace(all: Arc<Folders>, request: Request) -> Result<Value, Refused> {
    may(&all.owner, true)?;
    let tree = Tree::read(&body(request, MOST, &["folders"]).await?).map_err(wrong)?;
    all.with(move |file| {
        file.save(&tree).map_err(failed)?;
        Ok(json!({ "ok": true }))
    })
    .await
}

/// A file that is not valid is not overwritten: the user repairs it first.
async fn edit(
    all: Arc<Folders>,
    request: Request,
    change: impl FnOnce(&mut Tree, &[String], &str) -> Result<(), String> + Send + 'static,
) -> Response {
    if request.method() != Method::POST {
        return method("POST required");
    }
    let done = async {
        may(&all.owner, true)?;
        let required = || wrong("plugin and path required");
        let asked = body(request, EDIT, &["plugin", "path"]).await;
        let asked = asked.map_err(|_| required())?;
        let plugin = asked["plugin"].as_str().filter(|p| !p.is_empty());
        let plugin = plugin.ok_or_else(required)?.to_string();
        let path = asked["path"].as_array().ok_or_else(required)?;
        let path = path.iter().map(text).collect::<Result<Vec<_>, _>>();
        let path = path.map_err(|_| required())?;
        all.with(move |file| {
            let mut tree = file.load().map_err(|e| {
                let text = format!("plugin-folders.json is not valid: {e}");
                Refused::new(StatusCode::UNPROCESSABLE_ENTITY, text)
            })?;
            change(&mut tree, &path, &plugin).map_err(wrong)?;
            tree.check().map_err(wrong)?;
            file.save(&tree).map_err(failed)?;
            Ok(json!({ "ok": true }))
        })
        .await
    };
    answer(done.await)
}

#[cfg(test)]
mod tests;
