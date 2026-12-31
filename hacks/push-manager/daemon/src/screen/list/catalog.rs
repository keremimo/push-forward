//! Tab CATALOG: install, update, remove and switch hacks. The hack push-catalog does the work.

use super::super::{Push, ask, lock};
use super::*;
use push_draw::widgets::{ListRow, ListView, draw_meter, render_list};
use std::collections::HashMap;

const ROW: i32 = 18;
const FIT: usize = 6;
const READ: Duration = Duration::from_secs(5);
/// Large hacks over Wi-Fi.
const WORK: Duration = Duration::from_secs(30 * 60);
/// While the tab is open.
const AGAIN: Duration = Duration::from_secs(10);
const PROGRESS: Duration = Duration::from_millis(500);

const LOADING: &str = "loading...";
const OFFLINE: &str = "catalog daemon offline?";
const NO_LIST: &str = "catalog unavailable - set registry URL";

#[derive(Clone, Default)]
pub struct Hack {
    pub id: String,
    pub name: String,
    pub version: String,
    pub installed_version: String,
    pub update: bool,
    pub author: String,
    pub repo: String,
}

impl Hack {
    /// Who made it, and where it comes from.
    fn origin(&self) -> String {
        let owner = self.repo.split('/').next().unwrap_or("");
        let named = !self.author.is_empty() && self.author != owner;
        match (self.repo.is_empty(), named) {
            (false, false) => self.repo.clone(),
            (false, true) => format!("{} - by {}", self.repo, self.author),
            (true, _) if !self.author.is_empty() => format!("by {}", self.author),
            _ => "Catalog".into(),
        }
    }
}

#[derive(Default)]
pub struct State {
    pub hacks: Vec<Hack>,
    /// Installed ones, and if they are on.
    pub installed: HashMap<String, bool>,
    pub cursor: Cursor,
    pub status: String,
    pub busy: bool,
    pub read: Option<Instant>,
    /// "installing x"
    pub acting: String,
    /// Bytes, and of how many.
    pub done: (i64, i64),
    pub looked: Option<Instant>,
    /// "Remove" wants a second press.
    pub question: Question,
}

#[derive(Default)]
pub struct Catalog(pub Arc<Mutex<State>>);

fn read(p: &Push, path: &str) -> Option<Value> {
    let (_, body) = ask::local(p.at.catalog, "GET", path, b"", READ).ok()?;
    serde_json::from_slice(&body).ok()
}

fn refresh(p: &Push, tab: &Mutex<State>) {
    let all = read(p, "/api/catalog").and_then(|v| match v {
        Value::Array(all) => Some(all),
        Value::Null => Some(Vec::new()),
        _ => None,
    });
    let installed = read(p, "/api/installed");
    let mut s = lock(tab);
    s.read = Some(Instant::now());
    let Some(all) = all else {
        // it answers, so only its list is not there
        s.status = if installed.is_some() {
            NO_LIST
        } else {
            OFFLINE
        }
        .into();
        return;
    };
    let hack = |v: &Value| Hack {
        id: text(v, "id"),
        name: text(v, "name"),
        version: text(v, "version"),
        installed_version: text(v, "installed_version"),
        update: yes(v, "update_available"),
        author: text(v, "author"),
        repo: text(v, "github_repo"),
    };
    s.replace(all.iter().map(hack).collect());
    let installed = installed.unwrap_or_default();
    let installed = installed.as_array().into_iter().flatten();
    s.installed = installed
        .map(|v| (text(v, "id"), yes(v, "enabled")))
        .collect();
    if matches!(&*s.status, LOADING | OFFLINE | NO_LIST) {
        s.status.clear();
    }
}

fn progress(p: &Push, tab: &Mutex<State>) {
    let Some(v) = read(p, "/api/progress") else {
        return;
    };
    let f = super::super::http::Fields::of(v);
    let number = |key| f.as_ref().and_then(|f| f.int(key).ok()).unwrap_or(0);
    let (done, total) = (number("done"), number("total"));
    let mut s = lock(tab);
    if s.busy && total > 0 {
        s.done = (done, total);
        s.status = format!("{}: {} / {} MB", s.acting, done >> 20, total >> 20);
    }
}

/// Err: why not, for the screen.
fn act(p: &Push, verb: &str, id: &str) -> Result<(), String> {
    let failed = || format!("{verb} FAILED: {id}");
    let path = format!("/api/{verb}?id={}", escape(id));
    let (status, body) =
        ask::local(p.at.catalog, "POST", &path, b"", WORK).map_err(|_| failed())?;
    if status != 200 {
        let text = String::from_utf8_lossy(&body[..body.len().min(1024)]).into_owned();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        return Err(if text.is_empty() {
            failed()
        } else {
            ascii(&text, 120)
        });
    }
    let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
    yes(&answer, "ok").then_some(()).ok_or_else(failed)
}

/// What can be done with the hack under the cursor.
#[derive(Default)]
struct Can {
    install: bool,
    update: bool,
    /// Installed: on or off.
    on: Option<bool>,
}

impl State {
    /// A new list. The question was about one add-on: never about another one that is in its place now.
    pub fn replace(&mut self, hacks: Vec<Hack>) {
        let id = |s: &State| s.hacks.get(s.cursor.at).map(|h| h.id.clone());
        let before = id(self);
        self.hacks = hacks;
        if self.cursor.at >= self.hacks.len() {
            self.cursor = Cursor::default();
        }
        if id(self) != before {
            self.question.close();
        }
    }

    fn can(&self) -> Can {
        let Some(hack) = self.hacks.get(self.cursor.at) else {
            return Can::default();
        };
        let on = self.installed.get(&hack.id).copied();
        let update = on.is_some() && hack.update;
        Can {
            install: on.is_none() || update,
            update,
            on,
        }
    }
}

impl Catalog {
    pub fn new(p: &Arc<Push>) -> Arc<Catalog> {
        let new = Catalog::default();
        lock(&new.0).status = LOADING.into();
        let tab = new.0.clone();
        p.later(move |p| refresh(p, &tab));
        Arc::new(new)
    }

    fn start(&self, p: &Push, s: &mut State, verb: &'static str) {
        let id = s
            .hacks
            .get(s.cursor.at)
            .map(|h| h.id.clone())
            .unwrap_or_default();
        if s.busy || id.is_empty() {
            return;
        }
        s.busy = true;
        s.acting = format!("{}ing {id}", verb.strip_suffix('e').unwrap_or(verb));
        s.status = format!("{}...", s.acting);
        s.done = (0, 0);
        let tab = self.0.clone();
        p.later(move |p| {
            let done = act(p, verb, &id);
            {
                let mut s = lock(&tab);
                s.busy = false;
                s.status = match &done {
                    Ok(()) => format!("{verb} ok: {id}"),
                    Err(why) => why.clone(),
                };
            }
            refresh(p, &tab);
            if done.is_ok() {
                p.list_reload(); // its own tab comes or goes
            }
        });
    }
}

impl Tab for Catalog {
    fn label(&self) -> &str {
        "CATALOG"
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        if value != 127 {
            return;
        }
        let mut s = lock(&self.0);
        let s = &mut *s;
        let can = s.can();
        match (cc, can.on) {
            (CC_DPAD_DOWN, _) => s.cursor.step(1, s.hacks.len(), FIT),
            (CC_DPAD_UP, _) => s.cursor.step(-1, s.hacks.len(), FIT),
            (CC_SCREEN_BOT_2, Some(_)) => {
                if !s.busy && s.question.press() {
                    self.start(p, s, "remove");
                }
            }
            (CC_SCREEN_BOT_3, Some(true)) => self.start(p, s, "disable"),
            (CC_SCREEN_BOT_3, Some(false)) => self.start(p, s, "enable"),
            _ if (is_enter(cc) || cc == CC_SCREEN_BOT_1) && can.install => {
                self.start(p, s, "install");
            }
            _ => {}
        }
    }

    fn turn(&self, _: &Arc<Push>, value: u8) {
        let mut s = lock(&self.0);
        let rows = s.hacks.len();
        s.cursor.step(turned(value), rows, FIT);
    }

    fn question(&self) -> u8 {
        CC_SCREEN_BOT_2
    }

    fn no_question(&self) {
        lock(&self.0).question.close();
    }

    fn strip(&self, _: &Push) -> Strip {
        let s = lock(&self.0);
        let can = s.can();
        let mut b: [Soft; 8] = Default::default();
        let look = if can.install { Look::On } else { Look::Neutral };
        b[0] = Soft::new(if can.update { "Update" } else { "Install" }, look);
        let asks = s.question.open();
        b[1] = match asks {
            true => Soft::new("CONFIRM?", Look::Confirm),
            false => Soft::new("Remove", can.on.map_or(Look::Neutral, |_| Look::Off)),
        };
        b[2] = match can.on {
            None => Soft::plain("Enable"),
            Some(false) => Soft::new("Enable", Look::On),
            Some(true) => Soft::new("Disable", Look::Off),
        };
        let hint = match s.hacks.get(s.cursor.at) {
            Some(hack) if asks => format!("press again to remove {}", ascii(&hack.name, 40)),
            _ if s.busy => "working...".into(),
            _ => "jog / up-down move, press to install".into(),
        };
        (b, hint)
    }

    fn lights(&self, _: &Push) -> [u8; 8] {
        let s = lock(&self.0);
        let can = s.can();
        let install = if can.install { GREEN_LIT } else { 0 };
        let (remove, switch) = match can.on {
            None => (0, 0),
            Some(true) => (LIT, LIT),
            Some(false) => (LIT, GREEN_LIT),
        };
        let remove = if s.question.open() { GREEN_LIT } else { remove };
        [install, remove, switch, 0, 0, 0, 0, 0]
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        let mut s = lock(&self.0);
        let now = Some(Instant::now());
        if !s.busy && s.read.is_none_or(|t| t.elapsed() > AGAIN) {
            s.read = now;
            let tab = self.0.clone();
            p.later(move |p| refresh(p, &tab));
        }
        if s.busy && s.looked.is_none_or(|t| t.elapsed() > PROGRESS) {
            s.looked = now;
            let tab = self.0.clone();
            p.later(move |p| progress(p, &tab));
        }
        let t = &Theme::DEFAULT;
        let row = |h: &Hack| {
            let mut text = format!("{}  v{}", h.name, h.version);
            let ink = match s.installed.get(&h.id) {
                None => t.white,
                Some(on) => {
                    let ink = if h.update {
                        text += &format!("  [update: v{}]", h.installed_version);
                        t.accent
                    } else {
                        text += "  [installed]";
                        t.on_color
                    };
                    if !on {
                        text += " [disabled]";
                    }
                    if *on { ink } else { t.white }
                }
            };
            (text, ink)
        };
        let rows: Vec<_> = s.hacks.iter().map(row).collect();
        let rows = rows.iter().map(|(text, text_col)| ListRow {
            text,
            text_col: *text_col,
            ..Default::default()
        });
        let crumb = match s.hacks.get(s.cursor.at) {
            Some(hack) => hack.origin(),
            None => format!("Catalog - {} add-ons", s.hacks.len()),
        };
        let view = ListView {
            rows: &rows.collect::<Vec<_>>(),
            cursor: s.cursor.at as i32,
            scroll: s.cursor.scroll as i32,
            breadcrumb: &crumb,
            status: &s.status,
            empty_text: "No add-ons - is the push-catalog daemon running?",
        };
        render_list(c, t, &view, TOP, W, ROW, BOTTOM);
        let (done, total) = s.done;
        if s.busy && total > 0 {
            let part = done as f64 / total as f64;
            draw_meter(
                c,
                W / 2,
                TOP + 3,
                W / 2 - 8,
                7,
                part,
                t.on_color,
                t.crumb_bg,
            );
        }
    }
}
