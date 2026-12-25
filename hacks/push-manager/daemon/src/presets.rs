//! /api/presets: presets and samples on the disk, for the browser of the page and of the Push's screen.
//! Reads files only. Live is never asked: its API runs on its audio thread. Only the load goes through
//! the Remote Script, see `script`.

use crate::folders::go_text;
use crate::query::{Query, text};
use crate::web::{Refused, work};
use crate::{log, whole};
use axum::Router;
use axum::body::to_bytes;
use axum::extract::{RawQuery, Request};
use axum::http::header::CONTENT_TYPE;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::Instant;
use tokio::sync::oneshot;

/// All routes are here.
pub const READY: bool = true;

/// Of the page's filter, in its order.
const CATEGORIES: [&str; 5] = [INSTRUMENTS, AUDIO, MIDI, DRUMS, OTHER];
const INSTRUMENTS: &str = "Instruments";
const AUDIO: &str = "Audio Effects";
const MIDI: &str = "MIDI Effects";
const DRUMS: &str = "Drums";
const OTHER: &str = "Other";

/// Of our own files.
const MOST: u64 = 256 << 20;

/// Where all is. Absolute.
#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    /// presets.json: the last scan, for a warm start.
    pub index: PathBuf,
    /// preset_meta.json: favourites and tags of the user.
    pub meta: PathBuf,
    /// Folder of the Core Library, the packs and the User Library.
    pub music: PathBuf,
}

impl Paths {
    /// In hello.
    pub fn read(from: &Value) -> Option<Paths> {
        let path = |key: &str| {
            let path = from[key].as_str().map(PathBuf::from);
            path.filter(|p| p.is_absolute())
        };
        Some(Paths {
            index: path("index")?,
            meta: path("meta")?,
            music: path("music")?,
        })
    }
}

/// A preset, or a sample.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub category: String,
    /// .adg, not .adv
    pub rack: bool,
    pub sample: bool,
    /// Of a sample: Loops, One Shots, Multisamples, or "".
    pub kind: String,
    pub device: String,
    pub source: String,
}

/// What the user has added to one path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub favourite: bool,
    /// None: never set.
    pub tags: Option<Vec<String>>,
}

impl Meta {
    fn tags(&self) -> &[String] {
        self.tags.as_deref().unwrap_or_default()
    }
}

/// "" and false: all.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub category: String,
    /// In the name or in a tag, small letters.
    pub text: String,
    pub favourites: bool,
    pub tag: String,
    pub device: String,
    pub source: String,
    /// "rack": .adg, "preset": .adv. Both without samples.
    pub rack: String,
    /// "preset" or "sample"
    pub kind: String,
    /// Loops, One Shots, Multisamples
    pub sample_kind: String,
}

impl Entry {
    fn read(from: &Value) -> Option<Entry> {
        let all = from.as_object()?;
        let text = |key: &str| {
            all.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Some(Entry {
            name: text("name"),
            path: text("path"),
            category: text("category"),
            rack: all.get("is_rack")? == true,
            sample: text("type") == "sample",
            kind: text("sample_subtype"),
            device: text("device"),
            source: text("source"),
        })
    }

    fn json(&self, meta: Option<&Meta>) -> Value {
        let mut all = json!({
            "name": self.name,
            "path": self.path,
            "category": self.category,
            "is_rack": self.rack,
            "type": self.kind_of(),
        });
        for (key, text) in [
            ("sample_subtype", &self.kind),
            ("device", &self.device),
            ("source", &self.source),
        ] {
            if !text.is_empty() {
                all[key] = json!(text);
            }
        }
        all["favourite"] = json!(meta.is_some_and(|m| m.favourite));
        if let Some(meta) = meta.filter(|m| !m.tags().is_empty()) {
            all["tags"] = json!(meta.tags);
        }
        all
    }

    fn kind_of(&self) -> &'static str {
        if self.sample { "sample" } else { "preset" }
    }

    /// By its place and its end. None: something else.
    fn at(path: &Path) -> Option<Entry> {
        let file = path.file_name()?.to_string_lossy().into_owned();
        let dot = file.rfind('.')?;
        let end = file[dot..].to_lowercase();
        let path = path.to_string_lossy().into_owned();
        let sample = match &*end {
            ".adv" | ".adg" => false,
            ".wav" | ".aif" | ".aiff" => true,
            _ => return None,
        };
        Some(Entry {
            // a sample keeps its end: so Live's browser shows it
            name: if sample { file } else { file[..dot].into() },
            category: category(&path).into(),
            rack: end == ".adg",
            sample,
            kind: if sample { sample_kind(&path) } else { "" }.into(),
            device: if sample { String::new() } else { device(&path) },
            source: source(&path),
            path,
        })
    }
}

/// From words in the path. The narrow ones first.
fn category(path: &str) -> &'static str {
    let path = path.to_lowercase();
    let has = |word: &str| path.contains(word);
    match () {
        () if has("/drum rack") || has("/drums/") => DRUMS,
        () if has("midi effect") => MIDI,
        () if has("audio effect") => AUDIO,
        () if has("/instrument") => INSTRUMENTS, // and Instrument Racks
        () => OTHER,
    }
}

/// Devices/<category>/<device>/.. or Racks/<family>/<folder>/..
fn device(path: &str) -> String {
    let parts: Vec<_> = path.split('/').collect();
    let mut at = 0..parts.len().saturating_sub(2);
    let found = at.find(|i| ["Devices", "Racks"].contains(&parts[*i]));
    found.map_or(String::new(), |i| parts[i + 2].into())
}

fn source(path: &str) -> String {
    if path.contains("Core Library") {
        return "Core Library".into();
    }
    if let Some((_, rest)) = path.split_once("/Factory Packs/") {
        let pack = rest.split_once('/').map(|(pack, _)| pack);
        return pack
            .filter(|p| !p.is_empty())
            .unwrap_or("Factory Pack")
            .into();
    }
    match path.contains("/User Library/") {
        true => "User Library".into(),
        false => "Other".into(),
    }
}

fn sample_kind(path: &str) -> &'static str {
    let kinds = ["One Shots", "Multisamples", "Loops"];
    let found = kinds
        .into_iter()
        .find(|kind| path.contains(&format!("/{kind}/")));
    found.unwrap_or_default()
}

/// The owner of both files.
pub struct Presets {
    paths: Paths,
    index: RwLock<Arc<Vec<Entry>>>,
    meta: Mutex<BTreeMap<String, Meta>>,
    /// One scan at a time.
    scan: Mutex<()>,
}

impl Presets {
    /// With the list of the last scan, if there is one. Then call `begin`.
    pub fn new(paths: Paths) -> Arc<Presets> {
        let index = load(&paths.index).and_then(|all| {
            let all = all.as_array()?.iter().map(Entry::read);
            all.collect::<Option<Vec<_>>>()
        });
        let meta = load(&paths.meta).and_then(|all| {
            let one = |(path, meta): (&String, &Value)| {
                let tags = meta["tags"].as_array();
                let tags = tags.map(|t| {
                    t.iter()
                        .filter_map(|t| t.as_str().map(Into::into))
                        .collect()
                });
                let favourite = meta["favourite"] == true;
                (path.clone(), Meta { favourite, tags })
            };
            Some(all.as_object()?.iter().map(one).collect())
        });
        Arc::new(Presets {
            paths,
            index: RwLock::new(Arc::new(index.unwrap_or_default())),
            meta: Mutex::new(meta.unwrap_or_default()),
            scan: Mutex::default(),
        })
    }

    /// A new scan, beside all else.
    pub fn begin(self: &Arc<Self>) {
        let all = self.clone();
        let scan = move || _ = all.refresh();
        if let Err(e) = thread::Builder::new().name("presets".into()).spawn(scan) {
            log::line(&format!("presets: {e}"));
        }
    }

    fn index(&self) -> Arc<Vec<Entry>> {
        self.index
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Reads all folders again. Seconds. Gives the number.
    pub fn refresh(&self) -> usize {
        let _one = self.scan.lock().unwrap_or_else(PoisonError::into_inner);
        let start = Instant::now();
        let all = scan(&self.paths.music);
        let n = all.len();
        log::line(&format!("presets: {n} entries in {:?}", start.elapsed()));
        let list: Vec<_> = all.iter().map(|e| e.json(None)).collect();
        save(&self.paths.index, &Value::Array(list));
        *self.index.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(all);
        n
    }

    /// Those that fit, with what the user has added.
    pub fn query(&self, f: &Filter) -> Vec<(Entry, Meta)> {
        let index = self.index();
        let meta = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let none = Meta::default();
        let same = |want: &str, is: &str| want.is_empty() || want == is;
        let fits = |e: &&Entry| {
            same(&f.kind, e.kind_of())
                && same(&f.sample_kind, &e.kind)
                && same(&f.category, &e.category)
                && same(&f.device, &e.device)
                && same(&f.source, &e.source)
                && match &*f.rack {
                    "rack" => !e.sample && e.rack,
                    "preset" => !e.sample && !e.rack,
                    _ => true,
                }
        };
        let of_user = |e: &&Entry| {
            let meta = meta.get(&e.path).unwrap_or(&none);
            let tag = f.tag.to_lowercase();
            let has = |text: &String| text.to_lowercase().contains(&f.text);
            (!f.favourites || meta.favourite)
                && (tag.is_empty() || meta.tags().iter().any(|t| t.to_lowercase() == tag))
                && (f.text.is_empty() || has(&e.name) || meta.tags().iter().any(has))
        };
        let found = index.iter().filter(fits).filter(of_user);
        found
            .map(|e| (e.clone(), meta.get(&e.path).cloned().unwrap_or_default()))
            .collect()
    }

    /// What the page can choose from.
    fn facets(&self) -> Value {
        let index = self.index();
        let (mut devices, mut sources, mut kinds) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let mut by_category = BTreeMap::<_, BTreeSet<_>>::new();
        for e in index.iter() {
            sources.extend(Some(&e.source).filter(|s| !s.is_empty()));
            if e.sample {
                kinds.extend(Some(&e.kind).filter(|k| !k.is_empty()));
            } else if !e.device.is_empty() {
                devices.insert(&e.device);
                by_category
                    .entry(&e.category)
                    .or_default()
                    .insert(&e.device);
            }
        }
        let mut sources: Vec<_> = sources.into_iter().collect();
        sources.sort_by_key(|s| *s != "Core Library"); // that one first
        let meta = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let tags: BTreeSet<_> = meta.values().flat_map(Meta::tags).collect();
        json!({
            "categories": CATEGORIES,
            "devices": devices,
            "devices_by_category": by_category,
            "sample_subtypes": kinds,
            "sources": sources,
            "tags": tags,
        })
    }

    /// None: stays as it is.
    fn set_meta(&self, path: &str, favourite: Option<bool>, tags: Option<Vec<String>>) -> Meta {
        let mut all = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let mut meta = all.remove(path).unwrap_or_default();
        meta.favourite = favourite.unwrap_or(meta.favourite);
        meta.tags = tags.or(meta.tags);
        if meta.favourite || !meta.tags().is_empty() {
            all.insert(path.into(), meta.clone());
        }
        let one = |(path, meta): (&String, &Meta)| {
            let mut json = json!({ "favourite": meta.favourite });
            if !meta.tags().is_empty() {
                json["tags"] = json!(meta.tags);
            }
            (path.clone(), json)
        };
        let list: Map<_, _> = all.iter().map(one).collect();
        save(&self.paths.meta, &Value::Object(list)); // with the lock: the last wish must win
        meta
    }
}

fn load(path: &Path) -> Option<Value> {
    serde_json::from_slice(&whole::read(path, MOST).ok()?).ok()
}

fn save(path: &Path, all: &Value) {
    let text = crate::folders::go_letters(all.to_string());
    if let Err(e) = whole::write(path, text.as_bytes()) {
        log::line(&format!("presets: save {}: {e}", path.display()));
    }
}

fn scan(music: &Path) -> Vec<Entry> {
    // "*Core Library*": its name has the version
    let mut cores: Vec<_> = fs::read_dir(music)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("Core Library"))
        .map(|e| e.path())
        .collect();
    cores.sort();
    let (packs, user) = (music.join("Factory Packs"), music.join("User Library"));
    let core = |folder: &str| cores.iter().map(|c| c.join(folder)).collect::<Vec<_>>();
    let presets = [
        core("Devices"),
        core("Racks"),
        vec![packs.clone(), user.join("Presets"), user.join("Devices")],
    ];
    let samples = [core("Samples"), vec![packs, user.join("Samples")]];
    let (mut all, mut seen) = (Vec::new(), HashSet::new());
    for (roots, sample) in [(presets.concat(), false), (samples.concat(), true)] {
        for root in roots {
            walk(&root, &mut |path| {
                let entry = Entry::at(path).filter(|e| e.sample == sample);
                all.extend(entry.filter(|e| seen.insert(e.path.clone())));
            });
        }
    }
    all.sort_by_cached_key(|e| {
        (
            e.sample,
            e.category.clone(),
            e.name.to_lowercase(),
            e.path.clone(),
        )
    });
    all
}

/// Each file below it. No link is followed.
fn walk(folder: &Path, found: &mut impl FnMut(&Path)) {
    if !fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let mut left = vec![folder.to_owned()];
    while let Some(folder) = left.pop() {
        for one in fs::read_dir(folder).into_iter().flatten().flatten() {
            match one.file_type() {
                Ok(kind) if kind.is_dir() => left.push(one.path()),
                Ok(_) => found(&one.path()),
                Err(_) => {}
            }
        }
    }
}

// ── routes ──────────────────────────────────────────────────────────────────

pub fn routes(presets: Arc<Presets>) -> Router {
    let (facets, meta, again) = (presets.clone(), presets.clone(), presets.clone());
    Router::new()
        .route(
            "/api/presets",
            any(async move |RawQuery(q): RawQuery| {
                pretty(work(move || Ok(list(&presets, q.as_deref()))).await)
            }),
        )
        .route(
            "/api/presets/facets",
            any(async move || pretty(work(move || Ok(facets.facets())).await)),
        )
        .route(
            "/api/presets/meta",
            any(async move |request: Request| pretty(set(meta, request).await)),
        )
        .route(
            "/api/presets/refresh",
            any(async move |method: Method| pretty(refresh(again, method).await)),
        )
}

fn pretty(done: Result<Value, Refused>) -> Response {
    match done {
        Ok(value) => {
            let text = go_text(&value, 2) + "\n";
            ([(CONTENT_TYPE, "application/json")], text).into_response()
        }
        Err(e) => e.into_response(),
    }
}

fn list(presets: &Presets, query: Option<&str>) -> Value {
    let query = Query::new(query);
    let get = |key: &str| text(query.get(key));
    let found = presets.query(&Filter {
        category: get("filter"),
        text: get("q").trim().to_lowercase(),
        favourites: ["1", "true"].contains(&&*get("fav")),
        tag: get("tag"),
        device: get("device"),
        source: get("source"),
        rack: get("rack"),
        kind: get("type"),
        sample_kind: get("subtype"),
    });
    let found: Vec<_> = found.iter().map(|(e, meta)| e.json(Some(meta))).collect();
    json!({
        "count": found.len(),
        "presets": found,
        "total": presets.index().len(),
    })
}

fn post(method: &Method) -> Result<(), Refused> {
    match method {
        &Method::POST => Ok(()),
        _ => Err(Refused::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "POST required",
        )),
    }
}

/// {"path", "favourite"?, "tags"?}
async fn set(presets: Arc<Presets>, request: Request) -> Result<Value, Refused> {
    post(request.method())?;
    let bad = || Refused::new(StatusCode::BAD_REQUEST, "path required");
    let body = to_bytes(request.into_body(), 1 << 20)
        .await
        .map_err(|_| bad())?;
    let body: Map<String, Value> = serde_json::from_slice(&body).map_err(|_| bad())?;
    let get = |key: &str| body.get(key).filter(|v| !v.is_null());
    let path = get("path")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty());
    let path = path.ok_or_else(bad)?.to_owned();
    let favourite = get("favourite")
        .map(|f| f.as_bool().ok_or_else(bad))
        .transpose()?;
    let read = |tags: &Value| serde_json::from_value(tags.clone()).map_err(|_| bad());
    let tags = get("tags").map(read).transpose()?;
    let meta = work(move || Ok(presets.set_meta(&path, favourite, tags))).await?;
    Ok(json!({ "favourite": meta.favourite, "ok": true, "tags": meta.tags }))
}

/// On a thread of its own: a big library takes long.
async fn refresh(presets: Arc<Presets>, method: Method) -> Result<Value, Refused> {
    post(&method)?;
    let (told, done) = oneshot::channel();
    let failed = |e: String| Refused::new(StatusCode::INTERNAL_SERVER_ERROR, e);
    let scan = move || _ = told.send(presets.refresh());
    let begun = thread::Builder::new().name("presets".into()).spawn(scan);
    begun.map_err(|e| failed(e.to_string()))?;
    let n = done
        .await
        .map_err(|_| failed("Push Manager has a bug here".into()))?;
    Ok(json!({ "count": n, "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;
    use crate::tests::part::Part;
    use axum::body::Body;

    fn library() -> (Folder, Paths) {
        let t = Folder::new();
        let music = t.0.join("Ableton");
        for path in [
            "Live 12 Core Library/Devices/Instruments/Drift/Bass/Low <1>.adv",
            "Live 12 Core Library/Devices/Audio Effects/Echo/a.adv",
            "Live 12 Core Library/Racks/Drum Racks/808/Kit.adg",
            "Live 12 Core Library/Racks/Instrument Racks/Pads/Air.ADG",
            "Live 12 Core Library/Samples/One Shots/Kick/Kick.wav",
            "Live 12 Core Library/Samples/Loops/Beat.aif",
            "Live 12 Core Library/Samples/readme.txt",
            "Factory Packs/Big Pack/Presets/MIDI Effects/Arp.adv",
            "Factory Packs/Big Pack/Samples/Multisamples/C3.aiff",
            "User Library/Presets/Instruments/Wavetable/Mine.adv",
            "User Library/Presets/Instruments/Drift/Mine.adv",
            "User Library/Samples/Drums/mine.wav",
            "User Library/Samples/not a preset.adv",
            "Other/x.adv",
        ] {
            let path = music.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        std::os::unix::fs::symlink(&music, music.join("User Library/Presets/loop")).unwrap();
        let paths = Paths {
            index: t.0.join("presets.json"),
            meta: t.0.join("preset_meta.json"),
            music,
        };
        (t, paths)
    }

    fn ask(p: &Arc<Presets>, method: &str, path: &str, body: &str) -> (u16, Value, String) {
        let request = axum::http::Request::builder().method(method).uri(path);
        let answer = Part::ask(
            routes(p.clone()),
            request.body(Body::from(body.to_owned())).unwrap(),
        );
        let text = String::from_utf8(answer.body().to_vec()).unwrap();
        let json = serde_json::from_str(&text).unwrap_or_default();
        (answer.status().as_u16(), json, text)
    }

    fn names(p: &Arc<Presets>, query: &str) -> Vec<String> {
        let (_, all, _) = ask(p, "GET", &format!("/api/presets?{query}"), "");
        let list = all["presets"].as_array().unwrap();
        assert!(all["count"] == list.len() && all["total"] == 11);
        list.iter()
            .map(|e| e["name"].as_str().unwrap().into())
            .collect()
    }

    #[test]
    fn the_scan_finds_and_sorts_as_go() {
        let (_t, paths) = library();
        let p = Presets::new(paths.clone());
        assert_eq!(
            ask(&p, "POST", "/api/presets/refresh", "").1,
            json!({ "count": 11, "ok": true })
        );
        let all = [
            "a", "Kit", "Air", "Low <1>", "Mine", "Mine", "Arp", "mine.wav", "Beat.aif", "C3.aiff",
            "Kick.wav",
        ];
        assert_eq!(names(&p, ""), all);
        for (query, want) in [
            (
                "filter=Instruments",
                &["Air", "Low <1>", "Mine", "Mine"][..],
            ),
            ("filter=Drums", &["Kit", "mine.wav"]),
            ("rack=rack", &["Kit", "Air"]),
            ("rack=preset&source=Core+Library", &["a", "Low <1>"]),
            ("type=sample&subtype=One%20Shots", &["Kick.wav"]),
            ("device=Drift", &["Low <1>"]), // Presets/ is no Devices/
            ("source=Big%20Pack", &["Arp", "C3.aiff"]),
            ("q=%20MIN%20", &["Mine", "Mine", "mine.wav"]),
            ("fav=1", &[]),
            ("tag=x", &[]),
        ] {
            assert_eq!(names(&p, query), want, "{query}");
        }
        let (_, facets, _) = ask(&p, "GET", "/api/presets/facets", "");
        let want = json!({
            "categories": CATEGORIES,
            "devices": ["808", "Drift", "Echo", "Pads"],
            "devices_by_category": {
                "Audio Effects": ["Echo"], "Drums": ["808"], "Instruments": ["Drift", "Pads"],
            },
            "sample_subtypes": ["Loops", "Multisamples", "One Shots"],
            "sources": ["Core Library", "Big Pack", "User Library"],
            "tags": [],
        });
        assert_eq!(facets, want);
        // the next start has it at once
        let saved = fs::read_to_string(&paths.index).unwrap();
        assert!(
            saved.contains(r#""name":"Low \u003c1\u003e""#)
                && saved.ends_with(r#""favourite":false}]"#),
            "{saved}"
        );
        assert_eq!(*Presets::new(paths).index(), *p.index());
    }

    #[test]
    fn favourites_and_tags_stay() {
        let (_t, paths) = library();
        let p = Presets::new(paths.clone());
        p.refresh();
        let path = p.index()[0].path.clone();
        let set = |body: Value| ask(&p, "POST", "/api/presets/meta", &body.to_string());
        let done = set(json!({ "path": path, "favourite": true })).1;
        assert_eq!(done, json!({ "favourite": true, "ok": true, "tags": null }));
        let done = set(json!({ "path": path, "tags": ["Warm", "b"] })).1;
        assert_eq!(
            done,
            json!({ "favourite": true, "ok": true, "tags": ["Warm", "b"] })
        );
        for query in ["fav=true", "tag=warm", "q=ARM"] {
            assert_eq!(names(&p, query), ["a"]);
        }
        let saved = fs::read_to_string(&paths.meta).unwrap();
        assert_eq!(
            saved,
            format!(r#"{{"{path}":{{"favourite":true,"tags":["Warm","b"]}}}}"#)
        );
        assert_eq!(names(&Presets::new(paths.clone()), "fav=1"), ["a"]); // the next start
        set(json!({ "path": path, "favourite": false, "tags": [] }));
        assert_eq!(fs::read_to_string(&paths.meta).unwrap(), "{}");
        for body in ["", "{}", r#"{"path":""}"#, r#"{"path":"x","tags":"y"}"#] {
            let (status, _, text) = ask(&p, "POST", "/api/presets/meta", body);
            assert_eq!((status, &*text), (400, "path required\n"));
        }
        for path in ["meta", "refresh"] {
            let (status, _, text) = ask(&p, "GET", &format!("/api/presets/{path}"), "");
            assert_eq!((status, &*text), (405, "POST required\n"));
        }
    }
}
