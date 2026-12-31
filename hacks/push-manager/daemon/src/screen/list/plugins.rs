//! Tab PLUGINS: what Live has scanned, in folders, and the presets of each. Push's own browser does not
//! show them. Button 8 switches the VST3 scan of Live.

use super::super::surface_http::ascii as only_ascii;
use super::super::{Push, lock};
use super::browser::load_in_live;
use super::*;
use push_draw::widgets::{ListRow, ListView, render_list};
use serde_json::json;

const ROW: i32 = 18;
const FIT: usize = 6;
const READ: Duration = Duration::from_secs(40);
/// Live can restart meanwhile.
const SWITCH: Duration = Duration::from_secs(120);
/// While the tab is open.
const AGAIN: Duration = Duration::from_secs(10);

const LOADING: &str = "loading...";
const OFFLINE: &str = "PushHack offline or too old?";
const RESTART: &str = "Restarting Live...";

#[derive(Clone, Default)]
pub struct Node {
    pub name: String,
    pub folders: Vec<Node>,
    pub plugins: Vec<Plugin>,
}

#[derive(Clone, Default)]
pub struct Plugin {
    pub vendor: String,
    pub name: String,
    pub presets: Vec<String>,
}

fn list<T>(v: &Value, key: &str, f: impl Fn(&Value) -> T) -> Vec<T> {
    v[key].as_array().into_iter().flatten().map(f).collect()
}

impl Node {
    pub fn read(v: &Value) -> Node {
        Node {
            name: text(v, "name"),
            folders: list(v, "folders", Node::read),
            plugins: list(v, "plugins", |v| Plugin {
                vendor: text(v, "vendor"),
                name: text(v, "name"),
                presets: list(v, "presets", |v| v.as_str().unwrap_or("").into()),
            }),
        }
    }

    fn count(&self) -> usize {
        self.plugins.len() + self.folders.iter().map(Node::count).sum::<usize>()
    }

    fn find(&self, path: &[String]) -> Option<&Node> {
        path.iter()
            .try_fold(self, |at, name| at.folders.iter().find(|f| f.name == *name))
    }
}

#[derive(Default)]
pub struct State {
    pub root: Option<Node>,
    /// Names of the open folders, and the cursor in the one before each.
    pub trail: Vec<String>,
    pub before: Vec<Cursor>,
    /// The file with the folders is wrong.
    pub note: String,
    /// Presets of this plugin are open, and the cursor in the folder.
    pub inside: Option<(usize, Cursor)>,
    pub cursor: Cursor,
    pub status: String,
    pub busy: bool,
    pub read: Option<Instant>,
    /// Scan of Live: "on", "off", or nobody knows.
    pub scan: String,
    pub scan_busy: bool,
    /// Counts the presses: an older answer does not count.
    pub presses: u64,
    pub question: Question,
}

#[derive(Default)]
pub struct Plugins(pub Arc<Mutex<State>>);

/// "Plugins / A / B", cut at the start.
fn crumb(trail: &[String]) -> String {
    const MOST: usize = 60;
    let mut s = String::from("Plugins");
    for name in trail {
        s = s + " / " + &only_ascii(name);
    }
    match s.len() {
        0..=MOST => s,
        n => format!("...{}", &s[n - (MOST - 3)..]),
    }
}

impl State {
    /// The open folder. None: not read yet, or it is gone.
    fn folder(&self) -> Option<&Node> {
        self.root.as_ref()?.find(&self.trail)
    }

    fn rows(&self) -> usize {
        let Some(folder) = self.folder() else {
            return 0;
        };
        match self.inside {
            Some((i, _)) => folder.plugins.get(i).map_or(0, |p| p.presets.len() + 1),
            None => folder.folders.len() + folder.plugins.len(),
        }
    }

    fn step(&mut self, by: isize) {
        self.cursor.step(by, self.rows(), FIT);
    }

    fn deep(&self) -> bool {
        self.inside.is_some() || !self.trail.is_empty()
    }

    fn back(&mut self) {
        if let Some((_, cursor)) = self.inside.take() {
            self.cursor = cursor;
        } else if self.trail.pop().is_some() {
            self.cursor = self.before.pop().unwrap_or_default();
        }
    }

    /// Opens what is under the cursor. Some: load this plugin, with this preset.
    fn enter(&mut self, now: bool) -> Option<(String, String)> {
        let at = self.cursor.at;
        let folder = self.folder()?;
        if let Some((i, _)) = self.inside {
            let plugin = folder.plugins.get(i)?;
            let preset = at.checked_sub(1).and_then(|n| plugin.presets.get(n));
            return Some((plugin.name.clone(), preset.cloned().unwrap_or_default()));
        }
        if let Some(open) = folder.folders.get(at) {
            let name = open.name.clone();
            self.trail.push(name);
            self.before.push(std::mem::take(&mut self.cursor));
            return None;
        }
        let i = at - folder.folders.len();
        let plugin = folder.plugins.get(i)?;
        if now || plugin.presets.is_empty() {
            return Some((plugin.name.clone(), String::new()));
        }
        self.inside = Some((i, std::mem::take(&mut self.cursor)));
        None
    }

    fn new_tree(&mut self, root: Node) {
        self.root = Some(root);
        let plugins = self.folder().map(|f| f.plugins.len());
        if plugins.is_none() {
            // the open folder is gone
            self.trail.clear();
            self.before.clear();
            self.inside = None;
            self.cursor = Cursor::default();
        }
        self.inside = self.inside.filter(|(i, _)| *i < plugins.unwrap_or(0));
        if self.cursor.at >= self.rows() {
            self.cursor = Cursor::default();
        }
        if matches!(&*self.status, LOADING | OFFLINE) {
            self.status.clear();
        }
    }
}

fn refresh(p: &Push, tab: &Mutex<State>) {
    let tree = p.get("GET", "/api/live/plugin-tree", "", READ);
    {
        let mut s = lock(tab);
        s.read = Some(Instant::now());
        match tree {
            Ok(v) if yes(&v, "ok") => {
                s.note = text(&v, "note");
                s.new_tree(Node::read(&v["tree"]));
            }
            _ => s.status = OFFLINE.into(),
        }
    }
    let presses = lock(tab).presses;
    let scan = p.get("GET", "/api/vst3", "", READ).unwrap_or_default();
    let mut s = lock(tab);
    if s.presses != presses {
        return;
    }
    s.scan = text(&scan, "state");
    s.scan_busy = yes(&scan, "busy");
    if !s.scan_busy && s.status == RESTART {
        s.status = only_ascii(&text(&scan, "error")); // why it did not work, or nothing
    }
}

impl Plugins {
    pub fn new(p: &Arc<Push>) -> Arc<Plugins> {
        let new = Plugins::default();
        lock(&new.0).status = LOADING.into();
        new.refresh(p);
        Arc::new(new)
    }

    fn refresh(&self, p: &Push) {
        let tab = self.0.clone();
        p.later(move |p| refresh(p, &tab));
    }

    fn load(&self, p: &Push, s: &mut State, (plugin, preset): (String, String)) {
        if s.busy {
            return;
        }
        s.busy = true;
        let label = match preset.is_empty() {
            true => plugin.clone(),
            false => format!("{plugin} / {preset}"),
        };
        s.status = format!("loading {label}...");
        let tab = self.0.clone();
        p.later(move |p| {
            let body = json!({"name": plugin, "type": "plugin", "preset": preset});
            let done = load_in_live(p, body);
            let mut s = lock(&tab);
            s.busy = false;
            if done.is_err() {
                s.status = format!("load FAILED: {label}");
                return;
            }
            s.status = format!("sent: {label}");
            drop(s);
            sleep(Duration::from_millis(500));
            p.list_done(&label);
        });
    }

    /// The first press asks. The second one restarts Live.
    fn switch(&self, p: &Push, s: &mut State) {
        if s.scan_busy || !matches!(&*s.scan, "on" | "off") || !s.question.press() {
            return;
        }
        s.scan_busy = true;
        s.presses += 1;
        s.status = RESTART.into();
        let (tab, on) = (self.0.clone(), s.scan != "on");
        p.later(move |p| {
            let body = json!({ "enabled": on }).to_string();
            let done = p.get("POST", "/api/vst3", &body, SWITCH);
            let mut s = lock(&tab);
            s.presses += 1;
            let status = match done {
                Ok(v) if yes(&v, "restarting") => return,
                Ok(_) => String::new(),
                // a refusal is text, or JSON with the text
                Err(e) => match serde_json::from_str::<Value>(&e).map(|v| text(&v, "error")) {
                    Ok(text) if !text.is_empty() => text,
                    _ => e,
                },
            };
            s.scan_busy = false;
            s.status = only_ascii(&status);
        });
    }
}

impl Tab for Plugins {
    fn label(&self) -> &str {
        "PLUGINS"
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        if value != 127 {
            return;
        }
        let mut s = lock(&self.0);
        let s = &mut *s;
        if cc == CC_SCREEN_BOT_8 {
            return self.switch(p, s);
        }
        s.question.close();
        let load = match cc {
            CC_DPAD_DOWN => return s.step(1),
            CC_DPAD_UP => return s.step(-1),
            CC_SCREEN_BOT_1 => s.enter(true),
            CC_SCREEN_BOT_3 => return self.refresh(p),
            _ if is_enter(cc) => s.enter(false),
            _ if is_back(cc) || cc == CC_SCREEN_BOT_2 => return s.back(),
            _ => None,
        };
        if let Some(load) = load {
            self.load(p, s, load);
        }
    }

    fn turn(&self, _: &Arc<Push>, value: u8) {
        let mut s = lock(&self.0);
        s.question.close();
        s.step(turned(value));
    }

    fn question(&self) -> u8 {
        CC_SCREEN_BOT_8
    }

    fn has_button_8(&self) -> bool {
        true // the VST3 switch
    }

    fn no_question(&self) {
        lock(&self.0).question.close();
    }

    fn strip(&self, _: &Push) -> Strip {
        let s = lock(&self.0);
        let mut b: [Soft; 8] = Default::default();
        b[0] = Soft::new("Load", Look::On);
        b[1] = Soft::new("Back", if s.deep() { Look::On } else { Look::Neutral });
        b[2] = Soft::plain("Refresh");
        b[7] = match &*s.scan {
            _ if s.scan_busy => Soft::plain("..."),
            _ if s.question.open() => Soft::new("CONFIRM?", Look::Confirm),
            "on" => Soft::new("VST3 ON", Look::On),
            "off" => Soft::new("VST3 OFF", Look::Off),
            _ => Soft::default(),
        };
        let hint = if s.question.open() {
            "Live restarts"
        } else if s.busy {
            "working..."
        } else if s.inside.is_some() {
            "press to load, left to go back"
        } else {
            "jog / up-down move, press to open"
        };
        (b, hint.into())
    }

    fn lights(&self, _: &Push) -> [u8; 8] {
        let s = lock(&self.0);
        let scan = match &*s.scan {
            _ if s.question.open() => GREEN_LIT,
            "on" | "off" => LIT,
            _ => 0,
        };
        let back = if s.deep() { LIT } else { 0 };
        [GREEN_LIT, back, LIT, 0, 0, 0, 0, scan]
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        let mut s = lock(&self.0);
        if !s.busy && s.read.is_none_or(|t| t.elapsed() > AGAIN) {
            s.read = Some(Instant::now());
            self.refresh(p);
        }
        let mut title = crumb(&s.trail);
        // icon, text
        let mut rows: Vec<(Option<&'static str>, String)> = Vec::new();
        let folder = s.folder();
        let open = folder.and_then(|f| f.plugins.get(s.inside?.0));
        if let Some(plugin) = open {
            rows.push((None, "(default patch)".into()));
            rows.extend(plugin.presets.iter().map(|name| (None, name.clone())));
            title = match plugin.vendor.is_empty() {
                true => plugin.name.clone(),
                false => format!("{} - {}", plugin.vendor, plugin.name),
            };
        } else if let Some(folder) = folder {
            rows.extend(folder.folders.iter().map(|f| {
                let text = format!("{}  {}", only_ascii(&f.name), f.count());
                (Some("Sidebar_Folder.png"), text)
            }));
            rows.extend(folder.plugins.iter().map(|plugin| {
                let text = match plugin.presets.len() {
                    0 => plugin.name.clone(),
                    n => format!("{}  ({n} presets)", plugin.name),
                };
                (Some("Browser_VST3Effect.png"), text)
            }));
        }
        let t = &Theme::DEFAULT;
        let icons: Vec<_> = rows.iter().map(|(icon, _)| p.icon((*icon)?)).collect();
        let rows = rows.iter().zip(&icons).map(|((_, text), icon)| ListRow {
            icon: icon.as_deref(),
            text,
            text_col: t.white,
            ..Default::default()
        });
        let view = ListView {
            rows: &rows.collect::<Vec<_>>(),
            cursor: s.cursor.at as i32,
            scroll: s.cursor.scroll as i32,
            breadcrumb: &title,
            status: if s.status.is_empty() {
                &s.note
            } else {
                &s.status
            },
            empty_text: "No plugins - turn on VST3 scanning",
        };
        render_list(c, t, &view, TOP, W, ROW, BOTTOM);
        if s.question.open() {
            ask(c, s.scan == "on");
        }
    }
}

fn ask(c: &mut Canvas, on: bool) {
    c.fill(0, TOP, W, HIGH, BLACK);
    c.fill(0, TOP, W, 2, RED);
    let mut lines = vec![
        match on {
            true => "Turn VST3 scanning off?",
            false => "Turn VST3 scanning on?",
        },
        "Live restarts. If your Set has changes, it asks if it should save them.",
        "The screen and MIDI are back in about 30 s.",
    ];
    if on {
        lines.push("Presets of VST3 plugins stop loading until scanning is on.");
    }
    lines.extend([
        "",
        "Press button 8 again to confirm. Any other key cancels.",
    ]);
    for (i, line) in lines.iter().enumerate() {
        let ink = if i == 0 { RED } else { WHITE };
        draw(c, 16, TOP + 20 + i as i32 * 17, line, ink);
    }
}
