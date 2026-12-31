//! Tab FILES: folders and drives. Copy, paste, delete, eject.

use super::super::{Push, lock, log};
use super::*;
use push_draw::widgets::{ListRow, ListView, render_list};
use serde_json::json;

const ROW: i32 = 16;
/// As Go: one more than fits below the line with the path.
const FIT: usize = (HIGH / ROW) as usize;
/// Letters of the path.
const CRUMB: usize = 50;
/// Reading a folder.
const READ: Duration = Duration::from_secs(20);
/// Copying or deleting a lot.
const WORK: Duration = Duration::from_secs(3600);

#[derive(Clone, Default, Debug)]
pub struct File {
    pub name: String,
    pub path: String,
    pub folder: bool,
    pub drive: bool,
}

impl File {
    fn icon(&self) -> Option<&'static str> {
        let name = self.name.to_lowercase();
        if self.drive {
            return Some("Sidebar_Computer.png");
        }
        if self.folder {
            let project = name.ends_with(" project") || name.ends_with(" project files");
            return Some(match project {
                true => "Sidebar_CurrentProject.png",
                false => "Sidebar_Folder.png",
            });
        }
        match name.rsplit_once('.')?.1 {
            "als" => Some("Set.png"),
            "asd" => Some("DefaultSet.png"),
            "wav" | "aif" | "aiff" | "flac" | "mp3" | "ogg" | "m4a" | "opus" | "aac" => {
                Some("Audio.png")
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct State {
    /// Open folders. None: the drives and libraries.
    pub stack: Vec<String>,
    pub files: Vec<File>,
    pub cursor: Cursor,
    /// Path of what was copied.
    pub copied: String,
    pub said: Said,
    /// The second press on DELETE deletes.
    pub delete: bool,
    /// Counts the folders that we asked for: an older answer is not shown.
    pub asked: u64,
    /// `files` are still those of the folder before.
    pub waits: bool,
}

#[derive(Default)]
pub struct Files(pub Arc<Mutex<State>>);

impl State {
    fn file(&self) -> Option<&File> {
        self.files.get(self.cursor.at).filter(|_| !self.waits)
    }

    fn on_drive(&self) -> bool {
        self.stack.is_empty() && self.files.get(self.cursor.at).is_some_and(|f| f.drive)
    }

    fn step(&mut self, by: isize) {
        self.delete = false;
        self.cursor.step(by, self.files.len(), FIT);
    }

    /// The end of a long path says more than its start.
    pub(super) fn crumb(&self) -> String {
        let Some(path) = self.stack.last() else {
            return "/ roots".into();
        };
        let path = ascii(path, usize::MAX);
        match path.len() {
            0..=CRUMB => path,
            n => format!("...{}", &path[n + 3 - CRUMB..]),
        }
    }
}

fn read(p: &Push, folder: Option<&String>) -> Result<Vec<File>, String> {
    let path = match folder {
        None => "/api/roots".into(),
        Some(folder) => format!("/api/list?path={}", escape(folder)),
    };
    let all = p.get("GET", &path, "", READ)?;
    let one = |v: &Value| {
        let (name, path) = (text(v, "name"), text(v, "path"));
        let drive = yes(v, "removable");
        let name = match (folder, &*path) {
            (Some(_), _) => name,
            (None, _) if drive => name,
            (None, "/data/Music" | "/data/Music/Ableton") => "Ableton Library".into(),
            (None, path) => path.into(),
        };
        File {
            name,
            folder: folder.is_none() || yes(v, "is_dir"),
            drive,
            path,
        }
    };
    Ok(all.as_array().into_iter().flatten().map(one).collect())
}

impl Files {
    pub fn new(p: &Arc<Push>) -> Arc<Files> {
        let new = Files::default();
        new.load(p, &mut lock(&new.0));
        Arc::new(new)
    }

    /// The folder that is open now.
    fn load(&self, p: &Push, s: &mut State) {
        s.asked += 1;
        s.waits = true;
        let (asked, folder, all) = (s.asked, s.stack.last().cloned(), self.0.clone());
        p.later(move |p| {
            let files = read(p, folder.as_ref());
            let mut s = lock(&all);
            if s.asked != asked {
                return;
            }
            s.waits = false;
            s.cursor = Cursor::default();
            s.files = files.unwrap_or_else(|e| {
                log!("list: read {folder:?}: {e}");
                Vec::new()
            });
        });
    }

    /// Asks a route that changes files, and reads the folder again if it is still open.
    fn change(&self, p: &Push, s: &State, ask: (&'static str, String, String), what: What) {
        let (tab, open) = (Files(self.0.clone()), s.stack.last().cloned());
        p.later(move |p| {
            let done = p.get(ask.0, &ask.1, &ask.2, WORK);
            let mut s = lock(&tab.0);
            match done {
                Err(e) => return s.said.say(format!("{}: {e}", what.failed)),
                Ok(_) => s.said.say(what.done),
            }
            if what.empties {
                s.copied.clear();
            }
            if s.stack.last() == open.as_ref() {
                tab.load(p, &mut s);
            }
        });
    }

    fn paste(&self, p: &Push, s: &mut State) {
        if s.copied.is_empty() {
            return s.said.say("Nothing to paste");
        }
        let Some(folder) = s.stack.last() else {
            return s.said.say("Navigate into a folder first");
        };
        let name = s.copied.rsplit('/').next().unwrap_or("");
        let body = json!({"src": s.copied, "dst": format!("{folder}/{name}")});
        s.said.say("Copying...");
        let what = What {
            failed: "Copy error",
            done: "Pasted!".into(),
            empties: true,
        };
        self.change(p, s, ("POST", "/api/copy".into(), body.to_string()), what);
    }

    fn delete(&self, p: &Push, s: &mut State) {
        let Some(file) = s.file() else { return };
        if !s.delete {
            let text = format!(
                "Delete \"{}\"? Press DELETE again",
                truncate(&file.name, 30)
            );
            s.delete = true;
            return s.said.say(text);
        }
        let path = format!("/api/delete?recursive=true&path={}", escape(&file.path));
        s.delete = false;
        s.said.say("Deleting...");
        let what = What {
            failed: "Delete error",
            done: "Deleted!".into(),
            empties: false,
        };
        self.change(p, s, ("DELETE", path, String::new()), what);
    }

    fn eject(&self, p: &Push, s: &mut State) {
        let Some(file) = s.file().filter(|_| s.stack.is_empty()) else {
            return;
        };
        if !file.drive {
            return s.said.say("Not a USB drive");
        }
        let path = format!("/api/unmount?path={}", escape(&file.path));
        let what = What {
            failed: "Eject failed",
            done: format!("Ejected: {}", file.name),
            empties: false,
        };
        self.change(p, s, ("POST", path, String::new()), what);
    }
}

/// Lines for the screen.
struct What {
    failed: &'static str,
    done: String,
    /// Nothing more to paste then.
    empties: bool,
}

impl Tab for Files {
    fn label(&self) -> &str {
        "FILES"
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        if value != 127 {
            return;
        }
        let mut s = lock(&self.0);
        let s = &mut *s;
        match cc {
            CC_DPAD_DOWN => s.step(1),
            CC_DPAD_UP => s.step(-1),
            CC_SCREEN_BOT_1 => {
                if let Some(File { name, path, .. }) = s.file().cloned() {
                    (s.copied, s.delete) = (path, false);
                    s.said.say(format!("Copied: {name}"));
                }
            }
            CC_SCREEN_BOT_2 => self.paste(p, s),
            CC_SCREEN_BOT_3 => self.delete(p, s),
            CC_SCREEN_BOT_4 => self.eject(p, s),
            _ if is_enter(cc) => {
                s.delete = false;
                if let Some(f) = s.file().filter(|f| f.folder) {
                    let path = f.path.clone();
                    s.stack.push(path);
                    self.load(p, s);
                }
            }
            _ if is_back(cc) => {
                s.delete = false;
                if s.stack.pop().is_some() {
                    self.load(p, s);
                }
            }
            _ => {}
        }
    }

    fn turn(&self, _: &Arc<Push>, value: u8) {
        lock(&self.0).step(turned(value));
    }

    fn strip(&self, _: &Push) -> Strip {
        let s = lock(&self.0);
        let mut b: [Soft; 8] = Default::default();
        b[0] = Soft::plain("COPY");
        if !s.copied.is_empty() {
            b[1] = Soft::plain("PASTE");
        }
        b[2] = match s.delete {
            true => Soft::new("CONFIRM?", Look::Confirm),
            false => Soft::new("DELETE", Look::Off),
        };
        if s.on_drive() {
            b[3] = Soft::plain("EJECT");
        }
        (b, String::new())
    }

    fn lights(&self, _: &Push) -> [u8; 8] {
        let s = lock(&self.0);
        let on = |on: bool| if on { LIT } else { 0 };
        [
            LIT,
            on(!s.copied.is_empty()),
            RED_LIT,
            on(s.on_drive()),
            0,
            0,
            0,
            0,
        ]
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        let s = lock(&self.0);
        let t = &Theme::DEFAULT;
        let icons: Vec<_> = s.files.iter().map(|f| p.icon(f.icon()?)).collect();
        let names: Vec<_> = s.files.iter().map(|f| truncate(&f.name, 110)).collect();
        let rows = s
            .files
            .iter()
            .zip(&names)
            .zip(&icons)
            .map(|((f, name), icon)| ListRow {
                icon: icon.as_deref(),
                text: name,
                bg: t.black,
                text_col: if f.folder { t.dir_color } else { t.white },
            });
        let crumb = s.crumb();
        let view = ListView {
            rows: &rows.collect::<Vec<_>>(),
            cursor: s.cursor.at as i32,
            scroll: s.cursor.scroll as i32,
            breadcrumb: &truncate(&crumb, 100),
            status: s.said.text(),
            empty_text: "(empty)",
        };
        render_list(c, t, &view, TOP, W, ROW, BOTTOM);
    }
}
