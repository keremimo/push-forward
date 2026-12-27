//! Tab of another hack. It gives us a title, rows and names of buttons as JSON, and gets each press as
//! {"cc", "value"}. All else is its own: cursor, pages, what a button does.

use super::super::{Push, ask, lock};
use super::*;
use push_draw::widgets::{ListRow, ListView, render_list};
use serde_json::json;
use std::collections::VecDeque;

const ROW: i32 = 18;
const FIT: i64 = 6;
const LIMIT: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_millis(300);

#[derive(Clone, Default)]
pub struct View {
    pub title: String,
    /// Shown instead of the title.
    pub status: String,
    pub rows: Vec<String>,
    pub cursor: i64,
    pub buttons: Vec<String>,
    pub hint: String,
}

impl View {
    /// None: it is something else.
    fn read(body: &[u8]) -> Option<View> {
        let f = super::super::http::Fields::read(body)?;
        let text = |v: &Value| match v {
            Value::Null => Some(String::new()),
            v => v.as_str().map(String::from),
        };
        let read = || {
            Ok::<_, super::super::http::Type>(View {
                title: f.text("title")?,
                status: f.text("status")?,
                rows: f.list("rows", text)?,
                cursor: f.int("cursor")?,
                buttons: f.list("buttons", text)?,
                hint: f.text("hint")?,
            })
        };
        read().ok()
    }
}

#[derive(Default)]
pub struct State {
    pub view: View,
    pub scroll: i64,
    pub error: String,
    pub read: Option<Instant>,
    /// Presses that it does not have yet, in their order.
    pub presses: VecDeque<(u8, u8)>,
    pub sends: bool,
}

pub struct Remote {
    pub label: String,
    pub port: u16,
    pub path: String,
    pub state: Arc<Mutex<State>>,
}

fn refresh(port: u16, path: &str, tab: &Mutex<State>) {
    let answer = ask::local(port, "GET", path, b"", LIMIT);
    let view = answer.ok().and_then(|(_, body)| View::read(&body));
    let mut s = lock(tab);
    s.read = Some(Instant::now());
    let Some(view) = view else {
        s.error = "add-on not responding - is it running?".into();
        return;
    };
    s.error.clear();
    s.scroll = s
        .scroll
        .min(view.cursor)
        .max(view.cursor.saturating_sub(FIT - 1))
        .max(0);
    s.view = view;
}

impl Remote {
    pub fn new(p: &Arc<Push>, label: String, port: i64, path: &str) -> Arc<Remote> {
        let new = Remote {
            label,
            port: u16::try_from(port).unwrap_or(0),
            path: if path.is_empty() { "/" } else { path }.into(),
            state: Arc::default(),
        };
        {
            let mut s = lock(&new.state);
            s.error = "connecting...".into();
            s.read = Some(Instant::now());
        }
        new.refresh(p);
        Arc::new(new)
    }

    fn refresh(&self, p: &Push) {
        let (tab, port, path) = (self.state.clone(), self.port, self.path.clone());
        p.later(move |_| refresh(port, &path, &tab));
    }

    /// One after the other. Then it is asked at once what it shows now.
    fn send(&self, p: &Push, cc: u8, value: u8) {
        let mut s = lock(&self.state);
        if s.presses.len() < 256 {
            s.presses.push_back((cc, value));
        }
        if std::mem::replace(&mut s.sends, true) {
            return;
        }
        let (tab, port, path) = (self.state.clone(), self.port, self.path.clone());
        p.later(move |_| {
            loop {
                let next = {
                    let mut s = lock(&tab);
                    let next = s.presses.pop_front();
                    s.sends = next.is_some();
                    next
                };
                let Some((cc, value)) = next else {
                    return;
                };
                let body = json!({"cc": cc, "value": value}).to_string();
                let _ = ask::local(port, "POST", &path, body.as_bytes(), LIMIT);
                if lock(&tab).presses.is_empty() {
                    refresh(port, &path, &tab);
                }
            }
        });
    }
}

impl Tab for Remote {
    fn label(&self) -> &str {
        &self.label
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        self.send(p, cc, value);
    }

    fn turn(&self, p: &Arc<Push>, value: u8) {
        self.send(p, CC_JOG_WHEEL, value);
    }

    fn strip(&self, _: &Push) -> Strip {
        let s = lock(&self.state);
        let mut b: [Soft; 8] = Default::default();
        for (b, label) in b.iter_mut().zip(&s.view.buttons) {
            let look = if label.is_empty() {
                Look::Neutral
            } else {
                Look::On
            };
            *b = Soft::new(label, look);
        }
        (b, s.view.hint.clone())
    }

    fn lights(&self, _: &Push) -> [u8; 8] {
        let s = lock(&self.state);
        let label = |i: usize| s.view.buttons.get(i).is_some_and(|l| !l.is_empty());
        std::array::from_fn(|i| if label(i) { LIT } else { 0 })
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        let mut s = lock(&self.state);
        if s.read.is_none_or(|t| t.elapsed() > AGAIN) {
            s.read = Some(Instant::now());
            self.refresh(p);
        }
        let t = &Theme::DEFAULT;
        let v = &s.view;
        let rows = v.rows.iter().map(|text| ListRow {
            text,
            text_col: t.white,
            ..Default::default()
        });
        let view = ListView {
            rows: &rows.collect::<Vec<_>>(),
            cursor: v.cursor as i32,
            scroll: s.scroll as i32,
            breadcrumb: &v.title,
            status: if s.error.is_empty() {
                &v.status
            } else {
                &s.error
            },
            empty_text: "Nothing to show",
        };
        render_list(c, t, &view, TOP, W, ROW, BOTTOM);
    }
}
