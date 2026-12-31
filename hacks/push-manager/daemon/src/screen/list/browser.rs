//! Tab BROWSER: presets and samples. Our Remote Script loads them in Live.

use super::super::{Push, lock};
use super::*;
use push_draw::widgets::{ListRow, ListView, render_list};
use serde_json::json;

const ROW: i32 = 16;
const FIT: usize = ((HIGH - 13) / ROW) as usize;
const READ: Duration = Duration::from_secs(30);
/// Reads all folders of presets.
const REFRESH: Duration = Duration::from_secs(300);
const LOAD: Duration = Duration::from_secs(40);

/// Name, and the query of /api/presets.
const FILTERS: [(&str, &str); 10] = [
    ("All", ""),
    ("Instruments", "filter=Instruments&type=preset"),
    (
        "Instrument Racks",
        "filter=Instruments&type=preset&rack=rack",
    ),
    ("Audio FX", "filter=Audio%20Effects&type=preset"),
    (
        "Audio FX Racks",
        "filter=Audio%20Effects&type=preset&rack=rack",
    ),
    ("MIDI FX", "filter=MIDI%20Effects&type=preset"),
    (
        "MIDI FX Racks",
        "filter=MIDI%20Effects&type=preset&rack=rack",
    ),
    ("Drums", "filter=Drums&type=preset"),
    ("Samples", "type=sample"),
    ("Favourites", "fav=1"),
];

/// Keys in a row.
const KEYS: usize = 10;
const ALL_KEYS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const WORDS: [&str; 3] = ["SP", "DEL", "OK"];
const COUNT: usize = ALL_KEYS.len() + WORDS.len();

fn key_name(i: usize) -> &'static str {
    match ALL_KEYS.get(i..i + 1) {
        Some(letter) => letter,
        None => WORDS[i - ALL_KEYS.len()],
    }
}

#[derive(Clone, Default)]
pub struct Preset {
    pub name: String,
    pub category: String,
    pub rack: bool,
    pub sample: bool,
}

impl Preset {
    fn icon(&self) -> &'static str {
        if self.sample {
            return "Audio.png";
        }
        match (&*self.category, self.rack) {
            ("Drums", _) => "Browser_DrumRack.png",
            ("Audio Effects", true) => "Browser_AudioEffectRack.png",
            ("Audio Effects", false) => "Browser_AudioEffectPreset.png",
            ("MIDI Effects", true) => "Browser_MidiEffectRack.png",
            ("MIDI Effects", false) => "Browser_MidiEffectPreset.png",
            ("Instruments", true) => "Browser_InstrumentRack.png",
            ("Instruments", false) => "Browser_InstrumentPreset.png",
            _ => "PresetDevice.png",
        }
    }
}

#[derive(Default)]
pub struct State {
    pub presets: Vec<Preset>,
    pub cursor: Cursor,
    pub filter: usize,
    /// The keyboard is open.
    pub search: bool,
    pub query: String,
    pub key: usize,
    pub said: Said,
    /// Counts the questions: an older answer is not shown.
    pub asked: u64,
}

#[derive(Default)]
pub struct Browser(pub Arc<Mutex<State>>);

fn read(p: &Push, path: &str) -> Result<Vec<Preset>, String> {
    let all = p.get("GET", path, "", READ)?;
    let one = |v: &Value| Preset {
        name: text(v, "name"),
        category: text(v, "category"),
        rack: yes(v, "is_rack"),
        sample: v["type"] == "sample",
    };
    Ok(all["presets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(one)
        .collect())
}

impl Browser {
    pub fn new(p: &Arc<Push>) -> Arc<Browser> {
        let new = Browser::default();
        new.load(p, &mut lock(&new.0));
        Arc::new(new)
    }

    /// What fits the filter and the search.
    fn load(&self, p: &Push, s: &mut State) {
        s.asked += 1;
        let (asked, all) = (s.asked, self.0.clone());
        let path = format!(
            "/api/presets?{}&q={}",
            FILTERS[s.filter].1,
            escape(&s.query)
        );
        p.later(move |p| {
            let presets = read(p, &path);
            let mut s = lock(&all);
            let s = &mut *s;
            if s.asked != asked {
                return;
            }
            match presets {
                Ok(presets) => s.presets = presets,
                Err(e) => s.said.say(format!("Presets: {}", ascii(&e, 100))),
            }
            if s.cursor.at >= s.presets.len() {
                s.cursor.at = 0;
            }
            s.cursor.scroll = 0;
            s.cursor.step(0, s.presets.len(), FIT);
        });
    }

    fn pick(&self, p: &Push, s: &mut State) {
        let Some(preset) = s.presets.get(s.cursor.at).cloned() else {
            return;
        };
        s.said.say(format!("Loading: {}", preset.name));
        let all = self.0.clone();
        p.later(move |p| {
            let kind = if preset.sample { "sample" } else { "" };
            let body = json!({"name": preset.name, "category": preset.category, "type": kind});
            let done = load_in_live(p, body);
            let mut s = lock(&all);
            if let Err(e) = done {
                return s.said.say(format!("Load failed: {e}"));
            }
            s.said.say(format!("Sent: {}", preset.name));
            drop(s);
            sleep(Duration::from_millis(500));
            p.list_done(&preset.name);
        });
    }

    pub(super) fn refresh(&self, p: &Push, s: &mut State) {
        s.said.say("Refreshing...");
        let tab = Browser(self.0.clone());
        p.later(move |p| {
            let done = p.get("POST", "/api/presets/refresh", "", REFRESH);
            let mut s = lock(&tab.0);
            s.said.say(match done {
                Ok(v) => format!("Refreshed: {} presets", v["count"]),
                Err(e) => format!("Refresh failed: {}", ascii(&e, 100)),
            });
            tab.load(p, &mut s);
        });
    }

    fn type_key(&self, p: &Push, s: &mut State) {
        match key_name(s.key) {
            "OK" => return s.search = false,
            "DEL" if s.query.pop().is_none() => return,
            "DEL" => {}
            "SP" => s.query.push(' '),
            letter => s.query.push_str(letter),
        }
        self.load(p, s);
    }
}

/// Err: a line for the screen.
pub fn load_in_live(p: &Push, body: Value) -> Result<(), String> {
    let answer = p.get("POST", "/api/live/load", &body.to_string(), LOAD)?;
    match yes(&answer, "ok") {
        true => Ok(()),
        false => Err(text(&answer, "error")),
    }
}

fn move_key(s: &mut State, by: isize) {
    s.key = (s.key + COUNT).wrapping_add_signed(by) % COUNT;
}

impl Tab for Browser {
    fn label(&self) -> &str {
        "BROWSER"
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        let mut s = lock(&self.0);
        let s = &mut *s;
        if !s.search && matches!(cc, CC_SCREEN_BOT_3 | CC_SCREEN_BOT_4) {
            // green while held
            match value {
                127 => _ = p.midi.cc(0, cc, GREEN_LIT),
                0 => _ = p.midi.cc(0, cc, LIT),
                _ => {}
            }
        }
        if value != 127 {
            return;
        }
        if s.search {
            const DOWN: isize = KEYS as isize;
            return match cc {
                CC_DPAD_DOWN => move_key(s, DOWN),
                CC_DPAD_UP => move_key(s, -DOWN),
                CC_DPAD_RIGHT => move_key(s, 1),
                CC_DPAD_LEFT => move_key(s, -1),
                CC_JOG_PRESS | CC_DPAD_CENTER => self.type_key(p, s),
                CC_SCREEN_BOT_2 => s.search = false,
                _ => {}
            };
        }
        match cc {
            CC_DPAD_DOWN => s.cursor.step(1, s.presets.len(), FIT),
            CC_DPAD_UP => s.cursor.step(-1, s.presets.len(), FIT),
            CC_SCREEN_BOT_1 => self.pick(p, s),
            CC_SCREEN_BOT_2 => (s.search, s.key) = (true, 0),
            CC_SCREEN_BOT_3 => {
                s.filter = (s.filter + 1) % FILTERS.len();
                self.load(p, s);
            }
            CC_SCREEN_BOT_4 => self.refresh(p, s),
            _ if is_enter(cc) => self.pick(p, s),
            _ if is_back(cc) && !s.query.is_empty() => {
                s.query.clear();
                s.said.say("Search cleared");
                self.load(p, s);
            }
            _ => {}
        }
    }

    fn turn(&self, _: &Arc<Push>, value: u8) {
        let mut s = lock(&self.0);
        let s = &mut *s;
        match s.search {
            true => move_key(s, turned(value)),
            false => s.cursor.step(turned(value), s.presets.len(), FIT),
        }
    }

    fn strip(&self, _: &Push) -> Strip {
        let s = lock(&self.0);
        if s.search {
            let mut b: [Soft; 8] = Default::default();
            b[1] = Soft::plain("DONE");
            return (b, "L/R move - CTR pick".into());
        }
        let b = ["LOAD", "SEARCH", "FILTER", "REFRESH", "", "", "", ""].map(Soft::plain);
        (b, format!("{} - {}", FILTERS[s.filter].0, s.presets.len()))
    }

    fn lights(&self, _: &Push) -> [u8; 8] {
        match lock(&self.0).search {
            true => [0, GREEN_LIT, 0, 0, 0, 0, 0, 0],
            false => [LIT, LIT, LIT, LIT, 0, 0, 0, 0],
        }
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        let s = lock(&self.0);
        let (count, query) = (s.presets.len(), &s.query);
        if s.search {
            return keyboard(c, query, count, s.key);
        }
        let name = FILTERS[s.filter].0;
        let crumb = match query.is_empty() {
            true => format!("[{name}]  {count} items"),
            false => format!("[{name}]  q=\"{query}\"  {count}"),
        };
        let t = &Theme::DEFAULT;
        // there can be 10000, and 7 are on the screen
        let seen = s.cursor.scroll..s.cursor.scroll + FIT + 1;
        let icons: Vec<_> = seen
            .clone()
            .map(|i| p.icon(s.presets.get(i)?.icon()))
            .collect();
        let names: Vec<_> = seen
            .clone()
            .map(|i| {
                s.presets
                    .get(i)
                    .map_or("".into(), |e| truncate(&e.name, 108))
            })
            .collect();
        let row = |i: usize| match i.checked_sub(seen.start).filter(|n| *n < names.len()) {
            None => ListRow::default(),
            Some(n) => ListRow {
                icon: icons[n].as_deref(),
                text: &names[n],
                bg: t.black,
                text_col: t.white,
            },
        };
        let view = ListView {
            rows: &(0..count).map(row).collect::<Vec<_>>(),
            cursor: s.cursor.at as i32,
            scroll: s.cursor.scroll as i32,
            breadcrumb: &crumb,
            status: s.said.text(),
            empty_text: "(no items - press REFRESH)",
        };
        render_list(c, t, &view, TOP, W, ROW, BOTTOM);
    }
}

fn keyboard(c: &mut Canvas, query: &str, count: usize, at: usize) {
    const HEAD: i32 = 16;
    c.fill(0, TOP, W, HEAD, color(20, 20, 20));
    let head = format!("Search: {query}_   ({count})");
    draw(c, 4, TOP + HEAD - 3, &truncate(&head, 130), WHITE);
    let top = TOP + HEAD + 2;
    let (wide, high) = (
        W / KEYS as i32,
        (BOTTOM - top) / COUNT.div_ceil(KEYS) as i32,
    );
    for i in 0..COUNT {
        let (x, y) = ((i % KEYS) as i32 * wide, top + (i / KEYS) as i32 * high);
        let ground = if i == at { SELECT } else { DARK };
        c.fill(x + 1, y + 1, wide - 2, high - 2, ground);
        let key = key_name(i);
        draw(
            c,
            x + (wide - width(key)) / 2,
            y + (high + 10) / 2,
            key,
            WHITE,
        );
    }
}
