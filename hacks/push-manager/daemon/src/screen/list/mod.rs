//! Our list on the screen of the Push ("Shadow UI"): tabs above, their content, what the buttons below the
//! screen do. As Go's ui_shadow.go: same pixels, same buttons, same colours.
//!
//! It draws 30 times a second while it is open. Closed, it has no thread. Tabs never wait for a disk or
//! the network: they ask on another thread, and draw what they know.

mod browser;
mod catalog;
mod files;
mod icons;
mod midi;
mod plugins;
pub(super) mod presets;
mod remote;
mod system;
#[cfg(test)]
pub mod tests;
mod update;

use super::config::TAB_COLOR;
use super::home::upper;
use super::lights::Light;
use super::tabs::{Kind, Own};
use super::{LIVE, OURS, Push, lock, log, tabs};
use crate::brand::NAME;
use push_draw::text::{draw, truncate, width};
use push_draw::widgets::{SoftButton, SoftButtonState as Look, Theme, draw_bot_strip};
use push_draw::{Canvas, FRAME_H, FRAME_W, Rgba};
use push_midi::buttons::*;
use serde_json::Value;
use std::fmt::Write;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

const W: i32 = FRAME_W as i32;
/// Between the two strips.
const TOP: i32 = 18;
const BOTTOM: i32 = FRAME_H as i32 - 18;
const HIGH: i32 = BOTTOM - TOP;
/// Below one button.
const COL: i32 = W / 8;

const BLACK: Rgba = color(0, 0, 0);
const WHITE: Rgba = color(255, 255, 255);
const GRAY: Rgba = color(120, 120, 120);
const DARK: Rgba = color(30, 30, 30);
const SELECT: Rgba = color(0, 90, 200);
const RED: Rgba = color(200, 40, 40);

/// Lights of the buttons below the screen.
const LIT: u8 = 122;
const GREEN_LIT: u8 = 11;
const RED_LIT: u8 = 1;

/// 30 pictures a second.
const PACE: Duration = Duration::from_millis(33);
/// A question on the screen waits so long for the second press.
const QUESTION: Duration = Duration::from_secs(8);
/// A line about what was done.
const SAID: Duration = Duration::from_secs(3);

const fn color(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

/// What a button below the screen does.
#[derive(Clone, Default, PartialEq, Debug)]
struct Soft {
    label: String,
    state: Look,
    color: Rgba,
}

impl Soft {
    fn new(label: &str, state: Look) -> Soft {
        Soft {
            label: label.into(),
            state,
            color: Rgba::default(),
        }
    }

    fn plain(label: &str) -> Soft {
        Soft::new(label, Look::Neutral)
    }
}

/// The eight, and a hint beside them.
type Strip = ([Soft; 8], String);

/// One tab.
trait Tab: Send + Sync {
    fn label(&self) -> &str;
    fn draw(&self, p: &Arc<Push>, c: &mut Canvas);
    fn key(&self, p: &Arc<Push>, cc: u8, value: u8);
    /// The big wheel.
    fn turn(&self, p: &Arc<Push>, value: u8);
    fn strip(&self, p: &Push) -> Strip;
    /// Of the eight.
    fn lights(&self, p: &Push) -> [u8; 8];
    /// Its button above the screen was pressed. `again`: it was open already.
    fn opened(&self, _again: bool) {}
    /// The list closes.
    fn closed(&self, _: &Push) {}
    /// While it is in front, Live has the pads: the player hears what it does.
    fn leaves_pads(&self) -> bool {
        false
    }
    /// The last button is its own. An update is offered in the other tabs then.
    fn has_button_8(&self) -> bool {
        false
    }
    /// Button with a question that wants a second press. 0: none.
    fn question(&self) -> u8 {
        0
    }
    fn no_question(&self) {}
}

#[derive(Default)]
pub struct List {
    now: Mutex<Now>,
    update: update::Update,
    icons: icons::Icons,
    /// Lights that we sent. None: send all.
    lit: Mutex<Option<[u8; 8]>>,
}

#[derive(Default)]
struct Now {
    active: bool,
    /// Counts the starts: the thread of an older one ends.
    number: u64,
    /// With what it was made from: a tab that is still the same stays, with its cursor.
    tabs: Vec<(String, Arc<dyn Tab>)>,
    at: usize,
}

impl Now {
    fn front(&self) -> Option<&Arc<dyn Tab>> {
        self.tabs.get(self.at).map(|(_, t)| t)
    }
}

impl List {
    pub fn active(&self) -> bool {
        lock(&self.now).active
    }

    /// Of one tab, or of none: tests.
    #[cfg(test)]
    fn put(&self, tabs: Vec<Arc<dyn Tab>>, at: usize) {
        let mut now = lock(&self.now);
        now.tabs = tabs.into_iter().map(|t| (String::new(), t)).collect();
        now.at = at;
    }

    /// Ends every open question, but not the one that button `cc` answers. 0: all.
    fn no_questions(&self, cc: u8) {
        let (tabs, at) = {
            let now = lock(&self.now);
            (now.tabs.clone(), now.at)
        };
        for (i, (_, tab)) in tabs.iter().enumerate() {
            let button = tab.question();
            if button != 0 && !(i == at && cc == button) {
                tab.no_question();
            }
        }
    }

    pub fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        let taken = p.update_key(cc, value);
        if value != 0 {
            self.no_questions(if taken { 0 } else { cc });
        }
        if taken {
            return;
        }
        let mut now = lock(&self.now);
        if !now.active {
            return;
        }
        let top = usize::from(cc.wrapping_sub(CC_SCREEN_TOP_1));
        if value == 127 && top < tabs::MOST {
            let Some((_, tab)) = now.tabs.get(top).cloned() else {
                return;
            };
            let again = std::mem::replace(&mut now.at, top) == top;
            drop(now);
            tab.opened(again);
            p.light_tab(top);
            p.list_pads();
            return;
        }
        let Some(tab) = now.front().cloned() else {
            return;
        };
        drop(now);
        match cc {
            CC_JOG_WHEEL => tab.turn(p, value),
            _ => tab.key(p, cc, value),
        }
    }
}

fn is_enter(cc: u8) -> bool {
    matches!(cc, CC_JOG_PRESS | CC_DPAD_CENTER | CC_DPAD_RIGHT)
}

fn is_back(cc: u8) -> bool {
    matches!(cc, CC_JOG_CLICK_LEFT | CC_DPAD_LEFT)
}

/// Rows that a turn of the wheel moves.
fn turned(value: u8) -> isize {
    match value {
        127 => -1,
        1 => 1,
        _ => 0,
    }
}

/// Place in a list, and its first row on the screen.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Cursor {
    at: usize,
    scroll: usize,
}

impl Cursor {
    fn step(&mut self, by: isize, rows: usize, fit: usize) {
        if rows == 0 {
            return;
        }
        self.at = self.at.saturating_add_signed(by).min(rows - 1);
        self.scroll = self
            .scroll
            .min(self.at)
            .max((self.at + 1).saturating_sub(fit));
    }
}

/// A line for a moment.
#[derive(Default)]
struct Said(Option<(String, Instant)>);

impl Said {
    fn say(&mut self, text: impl Into<String>) {
        self.0 = Some((text.into(), Instant::now()));
    }

    fn text(&self) -> &str {
        let fresh = self.0.as_ref().filter(|(_, t)| t.elapsed() < SAID);
        fresh.map_or("", |(text, _)| text)
    }
}

/// Two presses of one button.
#[derive(Default)]
struct Question(Option<Instant>);

impl Question {
    /// true: this is the second one.
    fn press(&mut self) -> bool {
        let yes = self.open();
        self.0 = (!yes).then(Instant::now);
        yes
    }

    fn open(&self) -> bool {
        self.0.is_some_and(|t| t.elapsed() < QUESTION)
    }

    fn close(&mut self) {
        self.0 = None;
    }
}

/// Not ASCII: "?". At most `n` letters.
pub(super) fn ascii(s: &str, n: usize) -> String {
    let all: String = s
        .chars()
        .map(|c| if (' '..='~').contains(&c) { c } else { '?' })
        .collect();
    truncate(&all, n).into_owned()
}

/// For a value in an address.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b.into());
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Text in JSON. "": not there.
fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").into()
}

fn yes(v: &Value, key: &str) -> bool {
    v[key].as_bool().unwrap_or(false)
}

impl Push {
    /// JSON of one of our own routes. Err: a line for the screen.
    pub(super) fn get(
        &self,
        method: &str,
        path: &str,
        body: &str,
        limit: Duration,
    ) -> Result<Value, String> {
        let (status, body) = self
            .ask
            .ask(method, path, body.as_bytes(), limit)
            .map_err(|e| e.to_string())?;
        if status != 200 {
            let text = String::from_utf8_lossy(&body);
            return Err(text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        serde_json::from_slice(&body).map_err(|e| e.to_string())
    }

    fn light_tab(&self, i: usize) {
        let light = Light::new("exclusive", TAB_COLOR, "shadow-tabs");
        self.exclusive(CC_SCREEN_TOP_1 + i as u8, &light);
    }

    /// Pressing its button again keeps a tab lit.
    fn tab_lights(&self, tabs: usize) {
        let mut config = lock(&self.lights.config);
        for i in 0..tabs::MOST {
            let cc = CC_SCREEN_TOP_1 + i as u8;
            if i < tabs {
                config.insert(cc, Light::new("exclusive", TAB_COLOR, "shadow-tabs"));
            } else {
                config.remove(&cc);
            }
        }
        config.insert(CC_SETTINGS, Light::new("exclusive", 127, "settings-anchor"));
    }

    fn make_tabs(self: &Arc<Self>, now: &mut Now, entries: Vec<tabs::Entry>) {
        let mut old = std::mem::take(&mut now.tabs);
        for e in entries {
            // a hack that was installed again has another port
            let key = format!("{}:{}:{}", e.id, e.port, e.label);
            let tab = match old.iter().position(|(k, _)| *k == key) {
                Some(i) => old.swap_remove(i).1,
                None => match e.kind {
                    Kind::Own(own) => self.own_tab(own),
                    Kind::Hack(path) => remote::Remote::new(self, e.label, e.port, &path),
                    Kind::None => continue,
                },
            };
            now.tabs.push((key, tab));
        }
        if now.at >= now.tabs.len() {
            now.at = 0;
        }
    }

    fn own_tab(self: &Arc<Self>, own: Own) -> Arc<dyn Tab> {
        match own {
            Own::Files => files::Files::new(self),
            Own::System => Arc::new(system::System::default()),
            Own::Midi => Arc::new(midi::Midi::default()),
            Own::Browser => browser::Browser::new(self),
            Own::Plugins => plugins::Plugins::new(self),
            Own::Presets => Arc::new(presets::Presets::default()),
            Own::Catalog => catalog::Catalog::new(self),
        }
    }

    /// Nothing if it is open, or another program has the screen.
    pub(super) fn list_start(self: &Arc<Self>) {
        if self.direct() {
            return;
        }
        let entries = self.tabs();
        let mut now = lock(&self.list.now);
        if now.active {
            return;
        }
        self.make_tabs(&mut now, entries);
        now.at = 0;
        now.active = true;
        now.number += 1;
        let (number, tabs) = (now.number, now.tabs.len());
        drop(now);
        if let Err(e) = self.set_mode(OURS) {
            log!("list: take the screen: {e}");
        }
        self.tab_lights(tabs);
        *lock(&self.list.lit) = None;
        if tabs > 0 {
            self.light_tab(0);
        }
        self.list_pads();
        self.spawn("list", move |p| p.draw_list(number));
        log!("list: open, {tabs} tabs");
    }

    pub(super) fn list_stop(&self) {
        let tabs = {
            let mut now = lock(&self.list.now);
            if !now.active {
                return;
            }
            now.active = false;
            self.let_pads(&now, false);
            now.tabs.clone()
        };
        for (_, tab) in &tabs {
            tab.closed(self);
        }
        if let Err(e) = self.set_mode(LIVE) {
            log!("list: give the screen back: {e}");
        }
        let tops = CC_SCREEN_TOP_1..=CC_SCREEN_TOP_8;
        {
            let mut config = lock(&self.lights.config);
            for cc in tops.clone().chain([CC_SETTINGS]) {
                config.remove(&cc);
            }
        }
        for cc in tops.chain(CC_SCREEN_BOT_1..=CC_SCREEN_BOT_8) {
            let _ = self.midi.cc(0, cc, 0);
        }
        self.list.no_questions(0);
        if !self.intercept() {
            self.lights_taken(); // some went dark just now
            self.me().restore_soon();
        }
        log!("list: closed");
    }

    /// The tabs may be others now: the web page, or the catalog.
    pub(super) fn list_reload(self: &Arc<Self>) {
        let entries = self.tabs();
        let mut now = lock(&self.list.now);
        if !now.active {
            return;
        }
        self.make_tabs(&mut now, entries);
        let (tabs, at) = (now.tabs.len(), now.at);
        drop(now);
        self.tab_lights(tabs);
        if tabs > 0 {
            self.light_tab(at);
        }
        self.list_pads();
    }

    /// Nothing if it is closed, or there is no such tab.
    pub(super) fn list_open(&self, id: &str) {
        let mut now = lock(&self.list.now);
        let is = |key: &str| key.split(':').next() == Some(id);
        let found = now.tabs.iter().position(|(key, _)| is(key));
        let Some(i) = found.filter(|_| now.active) else {
            return;
        };
        now.at = i;
        drop(now);
        self.light_tab(i);
        self.list_pads();
    }

    /// The tab in front can leave the pads to Live.
    fn list_pads(&self) {
        let now = lock(&self.list.now);
        if now.active {
            let leaves = now.front().is_some_and(|tab| tab.leaves_pads());
            self.let_pads(&now, leaves);
        }
    }

    /// `now` is held: who closes the list and gives the pads to another one comes before or after this.
    fn let_pads(&self, _now: &Now, leave: bool) {
        let Some(f) = self.filter() else { return };
        if f.pass().pads == leave {
            return;
        }
        f.let_pads(leave);
        if leave {
            self.later(|p| p.repaint_pads());
        } else if f.on() {
            self.later(Push::pads_dark);
        }
    }

    /// Closes the list. Live has buttons and screen again.
    fn to_live(&self) {
        if let Some(f) = self.filter() {
            f.set(false, f.pass());
        }
        self.list_stop();
    }

    /// Something was loaded in Live: the player wants to play it.
    fn list_done(&self, name: &str) {
        self.to_live();
        let lines = vec![
            (upper(NAME), 2),
            ("Loaded".into(), 1),
            (truncate(name, 24).into_owned(), 1),
        ];
        self.osd.show(lines, Duration::from_millis(1500), None);
    }

    /// Until it closes, or is opened again.
    fn draw_list(self: &Arc<Self>, number: u64) {
        let mut failed = false;
        loop {
            sleep(PACE);
            let (tabs, at) = {
                let now = lock(&self.list.now);
                if !now.active || now.number != number {
                    return;
                }
                (now.tabs.clone(), now.at)
            };
            let Some((_, front)) = tabs.get(at) else {
                continue; // all are switched off: the last picture stays
            };
            self.look_for_update();
            let names: Vec<&str> = tabs.iter().map(|(_, t)| t.label()).collect();
            let done = self.show(|c| self.picture(c, &names, at, &**front));
            if let Err(e) = &done
                && !failed
            {
                log!("list: draw: {e}");
            }
            failed = done.is_err();
            self.lights_below(&**front);
        }
    }

    fn picture(self: &Arc<Self>, c: &mut Canvas, names: &[&str], at: usize, front: &dyn Tab) {
        c.fill(0, 0, W, FRAME_H as i32, BLACK);
        c.fill(0, 0, W, TOP, DARK);
        for (i, name) in names.iter().enumerate() {
            let x = i as i32 * COL;
            if i == at {
                c.fill(x, 0, COL, TOP, WHITE);
            }
            let ink = if i == at { BLACK } else { GRAY };
            draw(c, x + (COL - width(name)) / 2, TOP - 4, name, ink);
        }
        let own = front.has_button_8();
        let (soft, hint) = self.list.update.strip(front.strip(self), own);
        let soft = soft.each_ref().map(|b| SoftButton {
            label: &b.label,
            state: b.state,
            color: b.color,
            ..Default::default()
        });
        draw_bot_strip(c, &Theme::DEFAULT, BOTTOM, W, COL, TOP, &soft, &hint);
        front.draw(self, c);
        self.list.update.draw(c, own);
    }

    /// Only what is new goes to the Push.
    fn lights_below(&self, front: &dyn Tab) {
        let lights = front.lights(self);
        let want = self.list.update.lights(lights, front.has_button_8());
        let old = lock(&self.list.lit).replace(want);
        if !self.list.active() {
            return; // closed meanwhile: they are dark
        }
        for (i, value) in want.iter().enumerate() {
            if old.is_none_or(|old| old[i] != *value) {
                let _ = self.midi.cc(0, CC_SCREEN_BOT_1 + i as u8, *value);
            }
        }
    }
}
