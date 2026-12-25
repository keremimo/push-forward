//! Asks GitHub whether a newer release exists. It only looks, nothing here installs. Of the newest
//! release the manifest and its signatures are fetched and checked at once, so only what is signed
//! (`sign`) and fits is offered. A check is one small request a day, with an ETag. The state lives in
//! one file, so a restart does not ask again.

use super::sign::{self, MANIFEST, NOT_SIGNED, OLDER};
use super::swap::{Manifest, files_fit};
use super::{Machine, NEEDS_INSTALLER, NO_ADDRESS, NO_LAYOUT, Setup};
use crate::clock;
use crate::folders::go_text;
use crate::https::{Answer, Client};
use crate::semver::Version;
use crate::{log, whole};
use serde_json::{Value, json};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const EVERY: Duration = Duration::from_secs(24 * 3600);
const FIRST_PAUSE: Duration = Duration::from_secs(3600);
/// Between two checks by hand.
const GAP: Duration = Duration::from_secs(60);
/// Of one request.
const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
const LIST: u64 = 4 << 20;
const MANIFEST_MOST: u64 = 1 << 20;
/// The screen asks for the layout each frame.
const LAYOUT_KEEP: Duration = Duration::from_secs(2);

pub const NOT_CHECKED: &str = "This release was not checked yet";
pub const NOT_DUE: &str = "update: next check not due yet";
pub const TOO_SOON: &str = "update: checked less than a minute ago";

/// One file of a release.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: i64,
}

/// One usable release: not a draft, and its tag is a version.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub tag: String,
    /// The tag without "v".
    pub version: String,
    pub prerelease: bool,
    /// Its page.
    pub url: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&str> {
        let found = self.assets.iter().find(|a| a.name == name);
        found.map(|a| a.url.as_str())
    }
}

/// On the newest release. For the bar and the page only: an install checks again, because user
/// ableton can write this file.
#[derive(Clone, Debug, Default, PartialEq)]
struct Verdict {
    version: String,
    /// Version of the program that looked. Another one may take what this one refused.
    installed: String,
    /// Number of the key that signed it.
    key: String,
    /// Why it is not offered, or empty.
    refused: String,
    /// Number it needs. Compared each time we show it: install.sh --repair changes ours.
    layout: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    last_check: Option<SystemTime>,
    last_try: Option<SystemTime>,
    next_check: Option<SystemTime>,
    etag: String,
    failures: i64,
    last_error: String,
    dismissed: String,
    releases: Vec<Release>,
    /// Newest version with a good signature that was ever here. Older is refused.
    highest: String,
    verdict: Verdict,
}

/// Reads as Go: a field that is missing or null is empty. One of another kind: None, for all.
struct Fields<'a>(&'a Value);

impl Fields<'_> {
    fn get<T: Default>(&self, key: &str, read: impl Fn(&Value) -> Option<T>) -> Option<T> {
        match &self.0[key] {
            Value::Null => Some(T::default()),
            value => read(value),
        }
    }

    fn text(&self, key: &str) -> Option<String> {
        self.get(key, |v| v.as_str().map(Into::into))
    }

    fn number(&self, key: &str) -> Option<i64> {
        self.get(key, Value::as_i64)
    }

    fn yes(&self, key: &str) -> Option<bool> {
        self.get(key, Value::as_bool)
    }

    fn time(&self, key: &str) -> Option<Option<SystemTime>> {
        self.get(key, |v| match v.as_str()? {
            clock::NEVER => Some(None),
            text => clock::read(text).map(Some),
        })
    }

    fn list<T>(&self, key: &str, read: impl Fn(Fields) -> Option<T>) -> Option<Vec<T>> {
        self.get(key, |v| {
            v.as_array()?.iter().map(|v| read(Fields(v))).collect()
        })
    }
}

impl State {
    fn read(text: &[u8]) -> Option<State> {
        let all: Value = serde_json::from_slice(text).ok()?;
        let all = Fields(all.as_object().map(|_| &all)?);
        let verdict = Fields(&all.0["verdict"]);
        Some(State {
            last_check: all.time("last_check")?,
            last_try: all.time("last_try")?,
            next_check: all.time("next_check")?,
            etag: all.text("etag")?,
            failures: all.number("failures")?,
            last_error: all.text("last_error")?,
            dismissed: all.text("dismissed")?,
            releases: all.list("releases", |r| {
                Some(Release {
                    tag: r.text("tag")?,
                    version: r.text("version")?,
                    prerelease: r.yes("prerelease")?,
                    url: r.text("url")?,
                    assets: r.list("assets", |a| {
                        Some(Asset {
                            name: a.text("name")?,
                            url: a.text("url")?,
                            size: a.number("size")?,
                        })
                    })?,
                })
            })?,
            highest: all.text("highest")?,
            verdict: Verdict {
                version: verdict.text("version")?,
                installed: verdict.text("installed")?,
                key: verdict.text("key")?,
                refused: verdict.text("refused")?,
                layout: verdict.number("layout")?,
            },
        })
    }

    fn text(&self) -> String {
        let time = |at: Option<SystemTime>| at.map_or(clock::NEVER.into(), clock::write);
        let releases = self.releases.iter().map(|r| {
            let assets = r.assets.iter();
            let assets = assets.map(|a| json!({ "name": a.name, "url": a.url, "size": a.size }));
            json!({
                "tag": r.tag,
                "version": r.version,
                "prerelease": r.prerelease,
                "url": r.url,
                "assets": assets.collect::<Value>(),
            })
        });
        let v = &self.verdict;
        let all = json!({
            "last_check": time(self.last_check),
            "last_try": time(self.last_try),
            "next_check": time(self.next_check),
            "etag": self.etag,
            "failures": self.failures,
            "last_error": self.last_error,
            "dismissed": self.dismissed,
            "releases": releases.collect::<Value>(),
            "format": 1,
            "highest": self.highest,
            "verdict": {
                "version": v.version,
                "installed": v.installed,
                "key": v.key,
                "refused": v.refused,
                "layout": v.layout,
            },
        });
        go_text(&all, 2)
    }
}

/// For the screen and the web page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// This build has no address: nothing below.
    pub no_address: bool,
    /// Newest release by the pre-release switch.
    pub latest: Option<Release>,
    /// It is newer than what runs, signed, and fits.
    pub available: bool,
    /// It is newer, but not offered: why.
    pub refused: String,
    /// Only install.sh can bring it: the bar shows all the same, and says so.
    pub needs_installer: bool,
    pub dismissed: String,
    pub last_check: Option<SystemTime>,
    pub next_check: Option<SystemTime>,
    pub last_error: String,
}

impl Status {
    /// Shows the bar: an update exists, maybe one for the installer only, and the user has not
    /// dismissed that version.
    pub fn visible(&self) -> bool {
        let latest = self.latest.as_ref();
        (self.available || self.needs_installer)
            && latest.is_some_and(|latest| latest.version != self.dismissed)
    }
}

pub struct Checker {
    setup: Arc<Setup>,
    client: Client,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    state: State,
    last_log: String,
    layout: Option<(SystemTime, i64)>,
}

/// Why a release may not go in.
#[derive(Debug, PartialEq)]
pub enum No {
    /// No good answer from the server. Can be better later.
    Down(String),
    Refused(String),
}

impl No {
    pub fn text(self) -> String {
        match self {
            No::Down(text) | No::Refused(text) => text,
        }
    }

    fn with(self, name: &str) -> No {
        match self {
            No::Down(text) => No::Down(format!("{name}: {text}")),
            No::Refused(text) => No::Refused(format!("{name}: {text}")),
        }
    }
}

struct News {
    /// None: the list is the one we have.
    list: Option<(Vec<Release>, String)>,
}

struct Failed {
    text: String,
    /// The server says when.
    again: Option<SystemTime>,
}

impl From<String> for Failed {
    fn from(text: String) -> Failed {
        Failed { text, again: None }
    }
}

impl Checker {
    pub fn new(setup: Arc<Setup>) -> Checker {
        let mut inner = Inner::default();
        // no address: the file is from another build, its releases are not ours
        if !setup.url.is_empty() {
            let read = whole::read(&setup.state, 16 << 20).ok();
            inner.state = read.and_then(|t| State::read(&t)).unwrap_or_default();
        }
        Checker {
            client: Client::new(format!("{}/{}", setup.slug, setup.installed)),
            setup,
            inner: Mutex::new(inner),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn machine(&self) -> &dyn Machine {
        &*self.setup.machine
    }

    /// Never makes a request.
    pub fn status(&self) -> Status {
        let mut inner = self.lock();
        let latest = self.pick(&inner.state.releases).cloned();
        let offer = self.offer(&mut inner, latest.as_ref());
        let refused = offer.err().unwrap_or_default();
        let state = &inner.state;
        Status {
            no_address: self.setup.url.is_empty(),
            available: latest.as_ref().is_some_and(|r| self.newer(&r.version))
                && refused.is_empty(),
            needs_installer: refused == NEEDS_INSTALLER,
            latest,
            refused,
            dismissed: state.dismissed.clone(),
            last_check: state.last_check,
            next_check: state.next_check,
            last_error: state.last_error.clone(),
        }
    }

    /// The newest by the pre-release switch. Newest first in the list.
    fn pick<'a>(&self, releases: &'a [Release]) -> Option<&'a Release> {
        let all = self.setup.settings.get().prerelease;
        releases.iter().find(|r| !r.prerelease || all)
    }

    fn newer(&self, version: &str) -> bool {
        match (
            Version::parse(&self.setup.installed),
            Version::parse(version),
        ) {
            (Ok(ours), Ok(version)) => version > ours,
            _ => false,
        }
    }

    /// May the bar show it? Err: why not, and it is newer. Ok too when there is nothing newer.
    fn offer(&self, inner: &mut Inner, release: Option<&Release>) -> Result<(), String> {
        let Some(release) = release.filter(|r| self.newer(&r.version)) else {
            return Ok(());
        };
        let v = inner.state.verdict.clone();
        if v.version != release.version || v.installed != self.setup.installed {
            return Err(NOT_CHECKED.into());
        }
        if v.key.is_empty() && !v.refused.is_empty() {
            return Err(v.refused); // no good signature
        }
        if !self.knows(&v.key) || v.layout < 1 {
            return Err(NOT_CHECKED.into());
        }
        if v.layout > self.layout(inner) {
            return Err(NEEDS_INSTALLER.into());
        }
        match v.refused.is_empty() {
            true => Ok(()),
            false => Err(v.refused),
        }
    }

    /// Of a key of this build? An older build may have had others.
    fn knows(&self, number: &str) -> bool {
        self.setup.keys.iter().any(|key| key.number == number)
    }

    /// For what we show. An install reads the scripts again.
    fn layout(&self, inner: &mut Inner) -> i64 {
        let now = self.machine().now();
        let fresh = |at: SystemTime| now.duration_since(at).is_ok_and(|age| age < LAYOUT_KEEP);
        match inner.layout {
            Some((at, layout)) if fresh(at) => layout,
            _ => {
                let layout = self.machine().layout();
                inner.layout = Some((now, layout));
                layout
            }
        }
    }

    /// Hides the bar for this version. A newer release shows it again.
    pub fn dismiss(&self, version: &str) {
        if self.setup.url.is_empty() {
            return;
        }
        let mut inner = self.lock();
        inner.state.dismissed = version.into();
        self.save(&mut inner);
    }

    /// Asks GitHub. `force` is a check by hand: it skips the schedule, but not the minute between two.
    /// Else `NOT_DUE` before the next time, but looks at once at a newest release without a verdict
    /// (pre-release switch). A failed request is noted, and comes again later and later. A refused
    /// release is no failure: see `Status::refused`.
    pub fn check(&self, force: bool) -> Result<(), String> {
        if self.setup.url.is_empty() {
            return Err(NO_ADDRESS.into());
        }
        let now = self.machine().now();
        let (etag, known, last) = {
            let mut inner = self.lock();
            if force {
                let soon = |at: SystemTime| match now.duration_since(at) {
                    Ok(gone) => gone < GAP,
                    Err(_) => true, // the clock went back
                };
                if inner.state.last_try.is_some_and(soon) {
                    return Err(TOO_SOON.into());
                }
            } else if inner.state.next_check.is_some_and(|next| now < next) {
                let release = self.pick(&inner.state.releases).cloned();
                let new = self.offer(&mut inner, release.as_ref()) == Err(NOT_CHECKED.into());
                if !new || inner.state.failures > 0 {
                    return Err(NOT_DUE.into());
                }
            }
            inner.state.last_try = Some(now);
            let state = &inner.state;
            (
                state.etag.clone(),
                state.releases.clone(),
                state.verdict.clone(),
            )
        };

        let done = self.fetch(&etag).and_then(|news| {
            let (list, etag, last) = match news.list {
                Some((list, etag)) => (list, etag, Verdict::default()),
                None => (known, etag, last),
            };
            let verdict = self.judge(self.pick(&list), last)?;
            Ok((list, etag, verdict))
        });

        let mut inner = self.lock();
        let state = &mut inner.state;
        let words = match done {
            Err(e) => {
                state.failures = state.failures.max(0).saturating_add(1);
                let pause = match state.failures {
                    n @ 1..=6 => (FIRST_PAUSE * (1 << (n - 1))).min(EVERY),
                    _ => EVERY,
                };
                state.next_check = Some((now + pause).max(e.again.unwrap_or(now)));
                state.last_error = e.text.clone();
                self.save(&mut inner);
                self.log(&mut inner, format!("update check failed: {}", e.text));
                return Err(e.text);
            }
            Ok((list, etag, verdict)) => {
                let again = !state.last_error.is_empty();
                state.failures = 0;
                state.last_error.clear();
                state.last_check = Some(now);
                state.next_check = Some(now + EVERY);
                (state.releases, state.etag, state.verdict) = (list, etag, verdict);
                let v = &state.verdict;
                let refused = format!("release {} refused: {}", v.version, v.refused);
                [
                    again.then(|| "update check works again".into()),
                    (!v.refused.is_empty()).then_some(refused),
                ]
            }
        };
        for text in words.into_iter().flatten() {
            self.log(&mut inner, text);
        }
        self.save(&mut inner);
        Ok(())
    }

    /// `last`: verdict on the same list, a good one stays. Err: not reachable, so no verdict.
    fn judge(&self, release: Option<&Release>, last: Verdict) -> Result<Verdict, String> {
        let Some(release) = release.filter(|r| self.newer(&r.version)) else {
            return Ok(Verdict::default());
        };
        let installed = &self.setup.installed;
        if last.version == release.version
            && last.installed == *installed
            && last.refused.is_empty()
            && last.layout > 0
            && self.knows(&last.key)
        {
            return Ok(last);
        }
        let mut verdict = Verdict {
            version: release.version.clone(),
            installed: installed.clone(),
            ..Verdict::default()
        };
        let looked = self.look(release).and_then(|(manifest, key)| {
            if manifest.layout < 1 {
                return Err(No::Refused(NO_LAYOUT.into()));
            }
            (verdict.key, verdict.layout) = (key, manifest.layout); // ours: `offer`
            files_fit(&manifest, &self.setup.targets, self.setup.script.is_some())
                .map_err(No::Refused)
        });
        match looked {
            Err(No::Down(text)) => return Err(text),
            Err(No::Refused(text)) => verdict.refused = text,
            Ok(()) => {}
        }
        Ok(verdict)
    }

    /// The manifest of a release, only if a key of this build signed it, it is for the version that the
    /// list says, and it is not older than the newest signed one seen here. The one way to a manifest,
    /// for an install too.
    pub fn vet(&self, release: &Release) -> Result<Manifest, No> {
        self.look(release).map(|(manifest, _)| manifest)
    }

    fn look(&self, release: &Release) -> Result<(Manifest, String), No> {
        let refused = |text: String| Err(No::Refused(text));
        if self.setup.url.is_empty() {
            return refused(NO_ADDRESS.into());
        }
        let mut signatures = Vec::new();
        let mut not_signed = No::Refused(NOT_SIGNED.into());
        for key in &self.setup.keys {
            let name = key.asset();
            let Some(url) = release.asset(&name) else {
                continue;
            };
            match self.get(url, sign::MOST) {
                Ok(file) => signatures.push(file),
                Err(e) => not_signed = e.with(&name), // another signature can still be good
            }
        }
        if signatures.is_empty() {
            return Err(not_signed);
        }
        let Some(url) = release.asset(MANIFEST) else {
            return refused(format!("release has no {MANIFEST}"));
        };
        let text = self
            .get(url, MANIFEST_MOST)
            .map_err(|e| e.with("manifest"))?;
        let Some(key) = sign::verify(&text, &signatures, &self.setup.keys) else {
            return Err(not_signed);
        };

        // signed. From here on we can believe what it says
        let manifest = |e: String| No::Refused(format!("manifest: {e}"));
        let m = Manifest::read(&text).map_err(manifest)?;
        let version = Version::parse(&m.version).map_err(manifest)?;
        let ours = &self.setup.installed;
        if sign::is_bench(&version.to_string()) != sign::is_bench(ours) {
            let why = "only one of them is a bench build";
            return refused(format!("{version} does not go over {ours}: {why}"));
        }
        let older = self.seen(&version);
        if Version::parse(&release.version).as_ref() != Ok(&version) {
            return refused(format!(
                "manifest is for {:?}, not {}",
                m.version, release.version
            ));
        }
        if older {
            return refused(OLDER.into());
        }
        if !self.newer(&m.version) {
            return refused(format!("{} is not newer than {ours}", m.version));
        }
        Ok((m, key))
    }

    /// Keeps the newest signed version. true: this one is older than it. Missing or damaged number:
    /// only the installed version counts.
    fn seen(&self, version: &Version) -> bool {
        let mut inner = self.lock();
        if let Ok(highest) = Version::parse(&inner.state.highest)
            && *version <= highest
        {
            return *version < highest;
        }
        inner.state.highest = version.to_string();
        self.save(&mut inner);
        false
    }

    fn get(&self, url: &str, most: u64) -> Result<Vec<u8>, No> {
        self.setup.allows(url).map_err(No::Refused)?;
        let answer = self.client.get(url, &[], LIMIT).map_err(No::Down)?;
        if answer.status != 200 {
            return Err(No::Down(format!("answered {}", answer.status)));
        }
        answer.all(most).map_err(|e| match e.kind() {
            io::ErrorKind::FileTooLarge => No::Refused(e.to_string()),
            _ => No::Down(e.to_string()),
        })
    }

    /// The archive of a release, for `apply`.
    pub fn open(&self, url: &str, limit: Duration) -> Result<Answer, String> {
        self.setup.allows(url)?;
        let answer = self.client.get(url, &[], limit)?;
        match answer.status.as_u16() {
            200 => Ok(answer),
            _ => Err(format!("answered {}", answer.status)),
        }
    }

    fn fetch(&self, etag: &str) -> Result<News, Failed> {
        let mut headers = vec![("Accept", "application/vnd.github+json")];
        if !etag.is_empty() {
            headers.push(("If-None-Match", etag));
        }
        let answer = self.client.get(&self.setup.url, &headers, LIMIT)?;
        let header = |name: &str| {
            let value = answer.headers.get(name).and_then(|v| v.to_str().ok());
            value.unwrap_or_default().to_owned()
        };
        match answer.status.as_u16() {
            200 => {}
            304 => return Ok(News { list: None }),
            status => {
                let full = [403, 429].contains(&status) && header("X-Ratelimit-Remaining") == "0";
                let reset = header("X-Ratelimit-Reset").parse().ok().filter(|_| full);
                return Err(Failed {
                    text: format!("github answered {}", answer.status),
                    again: reset.and_then(|n| UNIX_EPOCH.checked_add(Duration::from_secs(n))),
                });
            }
        }
        let etag = header("ETag");
        let text = answer.all(LIST).map_err(|e| e.to_string())?;
        let bad = |why: String| format!("bad release list: {why}");
        let all: Value = serde_json::from_slice(&text).map_err(|e| bad(e.to_string()))?;
        let list = releases(&all).ok_or_else(|| bad("a field is of another kind".into()))?;
        Ok(News {
            list: Some((list, etag)),
        })
    }

    /// Only when it differs from the last one: a long time without a network does not fill the log.
    fn log(&self, inner: &mut Inner, text: String) {
        if text != inner.last_log {
            log::line(&text);
            inner.last_log = text;
        }
    }

    /// Trouble only goes to the log: we still work from memory.
    fn save(&self, inner: &mut Inner) {
        if let Err(e) = whole::write(&self.setup.state, inner.state.text().as_bytes()) {
            self.log(inner, format!("update state not saved: {e}"));
        }
    }
}

/// Without drafts, and tags that are no version. Newest first.
fn releases(all: &Value) -> Option<Vec<Release>> {
    let mut list = Vec::new();
    // null: an empty list, as Go
    for one in all
        .as_array()
        .map_or(all.is_null().then_some(&[][..]), |a| Some(a))?
    {
        let one = Fields(one);
        let assets = one.list("assets", |a| {
            Some(Asset {
                name: a.text("name")?,
                url: a.text("browser_download_url")?,
                size: a.number("size")?,
            })
        })?;
        let (tag, url) = (one.text("tag_name")?, one.text("html_url")?);
        let (prerelease, draft) = (one.yes("prerelease")?, one.yes("draft")?);
        let Ok(version) = Version::parse(&tag) else {
            continue;
        };
        if !draft {
            let release = Release {
                version: version.to_string(),
                prerelease: prerelease || version.is_prerelease(),
                tag,
                url,
                assets,
            };
            list.push((version, release));
        }
    }
    list.sort_by(|a, b| b.0.cmp(&a.0));
    Some(list.into_iter().map(|(_, release)| release).collect())
}

#[cfg(test)]
#[path = "tests/check.rs"]
pub mod tests;
