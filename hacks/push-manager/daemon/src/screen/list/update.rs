//! The bar about a new version of Push Hack, over all tabs. Button 8 opens a question, then 7 is OK and 8
//! is CANCEL: two quick presses never install. A tab that has a button 8 of its own keeps it: the bar shows
//! there too, and sends the user to another tab. The update itself: update/mod.rs.

use super::super::{Push, lock};
use super::*;
use push_draw::palette;
use serde_json::json;

/// Height of the bar.
pub const BAR: i32 = 14;
pub const DARK: Rgba = color(22, 22, 24);

const OPEN: u8 = CC_SCREEN_BOT_8;
const OK: u8 = CC_SCREEN_BOT_7;
/// The question closes by itself.
const WAIT: Duration = Duration::from_secs(15);
const NOTE: Duration = Duration::from_secs(4);
/// How the last update ended.
const RESULT: Duration = Duration::from_secs(10);
/// Between two looks, while the list is open.
const LOOK: Duration = Duration::from_secs(1);

const NEEDS_INSTALLER: &str = "This version needs the installer on a computer";
const NO_ADDRESS: &str = "This build has no update address";

/// Of the bar.
pub fn bar() -> Rgba {
    palette::rgb(light("yellow"))
}

fn light(name: &str) -> u8 {
    palette::index(name).unwrap_or(0)
}

/// What the updater knows. Texts that are empty: nothing.
#[derive(Clone, Default)]
pub struct Info {
    /// Version that can be installed.
    pub pending: String,
    /// Version that only install.sh can bring.
    pub installer: String,
    pub no_address: bool,
    pub refused: String,
    /// Of an update that runs.
    pub phase: String,
    pub version: String,
    pub error: String,
    /// How the last one ended, and when.
    pub result: Option<Ended>,
}

#[derive(Clone, PartialEq)]
pub struct Ended {
    pub ok: bool,
    pub version: String,
    pub error: String,
    pub at: String,
}

impl Info {
    fn read(v: &Value) -> Info {
        let result = &v["result"];
        Info {
            pending: text(v, "pending"),
            installer: text(v, "needs_installer"),
            no_address: yes(v, "no_address"),
            refused: text(v, "refused"),
            phase: text(&v["state"], "phase"),
            version: text(&v["state"], "version"),
            error: text(&v["state"], "error"),
            result: result.is_object().then(|| Ended {
                ok: yes(result, "ok"),
                version: text(result, "version"),
                error: text(result, "error"),
                at: text(result, "at"),
            }),
        }
    }
}

#[derive(Default)]
pub struct Bar {
    pub info: Info,
    /// The question is open, until then.
    pub asks: Option<Instant>,
    pub note: Option<(String, Instant)>,
    /// First seen.
    pub result_at: Option<(Ended, Instant)>,
    pub looked: Option<Instant>,
    pub looks: bool,
}

#[derive(Default)]
pub struct Update(pub Mutex<Bar>);

impl Bar {
    fn pending(&self) -> bool {
        !self.info.pending.is_empty()
    }

    pub fn asks(&self) -> bool {
        self.pending() && self.asks.is_some_and(|until| Instant::now() < until)
    }

    /// For a moment after it is first seen. The page removes it.
    fn result(&mut self) -> String {
        let Some(r) = &self.info.result else {
            self.result_at = None;
            return String::new();
        };
        if self.result_at.as_ref().is_none_or(|(old, _)| old != r) {
            self.result_at = Some((r.clone(), Instant::now()));
        }
        if self
            .result_at
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= RESULT)
        {
            return String::new();
        }
        let line = match r.ok {
            true => format!("{NAME} updated to {}", r.version),
            false => format!(
                "Update to {} failed and was rolled back: {}",
                r.version, r.error
            ),
        };
        ascii(&line, 120)
    }

    /// Progress, a note, the last result, the offer. `own`: the tab has a button 8 of its own.
    fn text(&mut self, own: bool) -> String {
        let i = &self.info;
        match &*i.phase {
            "" => {}
            "failed" => return ascii(&format!("Update failed: {}", i.error), 120),
            phase => return format!("Updating {NAME} to {}: {phase}...", i.version),
        }
        if let Some((note, _)) = self
            .note
            .as_ref()
            .filter(|(_, until)| Instant::now() < *until)
        {
            return ascii(note, 120);
        }
        match self.result() {
            line if line.is_empty() => {
                let more = if own {
                    ". UPDATE is in the other tabs"
                } else {
                    ""
                };
                format!("{NAME} {} is available{more}", self.info.pending)
            }
            line => line,
        }
    }
}

impl Update {
    /// Why there are no updates. For the tab SYSTEM.
    pub fn refused(&self) -> Option<String> {
        let b = lock(&self.0);
        match b.info.no_address {
            true => Some(NO_ADDRESS.into()),
            false => (!b.info.refused.is_empty()).then(|| ascii(&b.info.refused, 120)),
        }
    }

    pub fn strip(&self, (mut soft, hint): Strip, own: bool) -> Strip {
        let b = lock(&self.0);
        if b.asks() {
            let mut soft: [Soft; 8] = Default::default();
            soft[6] = Soft::new("OK", Look::On);
            soft[7] = Soft::new("CANCEL", Look::Off);
            return (soft, String::new());
        }
        if b.pending() && !own {
            soft[7] = Soft {
                color: bar(),
                ..Soft::plain("UPDATE")
            };
        }
        (soft, hint)
    }

    pub fn lights(&self, mut all: [u8; 8], own: bool) -> [u8; 8] {
        let b = lock(&self.0);
        if b.asks() {
            return [0, 0, 0, 0, 0, 0, light("green_vv"), light("red")];
        }
        if b.pending() && !own {
            all[7] = light("yellow");
        }
        all
    }

    pub fn draw(&self, c: &mut Canvas, own: bool) {
        let mut b = lock(&self.0);
        if b.asks() {
            const WIDE: i32 = 600;
            const TALL: i32 = 76;
            let (x, y) = ((W - WIDE) / 2, TOP + (HIGH - TALL) / 2);
            c.fill(x - 2, y - 2, WIDE + 4, TALL + 4, bar());
            c.fill(x, y, WIDE, TALL, DARK);
            let ask = format!("Install {NAME} {}?", b.info.pending);
            for (line, down, ink) in [
                (&*ask, 22, bar()),
                (
                    "Apps go back to Live. The screen goes dark for a moment.",
                    44,
                    WHITE,
                ),
                ("Press OK to install, or CANCEL.", 64, WHITE),
            ] {
                draw(c, (W - width(line)) / 2, y + down, line, ink);
            }
            return;
        }
        let line = if b.pending() {
            b.text(own)
        } else {
            // after a good update nothing is pending, but it still says how it went
            let new = &b.info.installer;
            let offer = match new.is_empty() {
                true => String::new(),
                false => format!("{NAME} {new} is available. {NEEDS_INSTALLER}"),
            };
            match b.result() {
                line if line.is_empty() => ascii(&offer, 120),
                line => line,
            }
        };
        if !line.is_empty() {
            c.fill(0, BOTTOM - BAR, W, BAR, bar());
            draw(c, 8, BOTTOM - 3, &line, DARK);
        }
    }
}

impl Push {
    /// On another thread, now and then while the list is open.
    pub(super) fn look_for_update(&self) {
        let mut b = lock(&self.list.update.0);
        if b.looks || b.looked.is_some_and(|t| t.elapsed() < LOOK) {
            return;
        }
        b.looks = true;
        self.later(|p| {
            let info = p.get("GET", "/inside/update", "", Duration::from_secs(10));
            let mut b = lock(&p.list.update.0);
            b.info = info.map(|v| Info::read(&v)).unwrap_or_default();
            (b.looks, b.looked) = (false, Some(Instant::now()));
        });
    }

    /// true: it was for the bar, and the tab does not get it.
    pub(super) fn update_key(&self, cc: u8, value: u8) -> bool {
        let own = lock(&self.list.now)
            .front()
            .is_some_and(|tab| tab.has_button_8());
        let mut b = lock(&self.list.update.0);
        let press = value == 127;
        if b.asks() {
            if press && matches!(cc, OK | OPEN) {
                b.asks = None;
            }
            if press && cc == OK {
                let body = json!({"version": b.info.pending}).to_string();
                self.later(move |p| p.install(&body));
            }
            return true;
        }
        let ours = b.pending() && cc == OPEN && !own;
        if ours && press {
            b.asks = Some(Instant::now() + WAIT);
        }
        ours
    }

    fn install(&self, body: &str) {
        let limit = Duration::from_secs(30);
        if let Err(e) = self.get("POST", "/inside/update/install", body, limit) {
            let mut b = lock(&self.list.update.0);
            b.note = Some((e, Instant::now() + NOTE));
        }
    }
}
