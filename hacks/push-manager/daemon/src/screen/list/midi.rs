//! Tab MIDI: intercept, forward, and a monitor of what comes in.

use super::super::midi::RING;
use super::super::{Push, lock};
use super::*;
use push_draw::widgets::{KvRow, draw_kv_rows};

const ROWS: usize = 10;

/// What the monitor leaves out: SENS, SYSEX, CC, NOTE, CHPRES.
pub struct State {
    pub monitor: bool,
    pub hidden: [bool; 5],
}

pub struct Midi(pub Mutex<State>);

impl Default for Midi {
    fn default() -> Midi {
        Midi(Mutex::new(State {
            monitor: false,
            hidden: [true, true, false, false, true],
        }))
    }
}

fn hidden(what: &[bool; 5], text: &str) -> bool {
    let [sensing, sysex, cc, note, pressure] = *what;
    sensing && text == "Active Sensing"
        || sysex && text.starts_with("SysEx")
        || cc && text.starts_with("CC ")
        || note && (text.starts_with("Note On") || text.starts_with("Note Off"))
        || pressure && text.starts_with("Chan Pres")
}

/// Intercept and forward.
fn switches(p: &Push) -> [bool; 2] {
    [p.intercept(), lock(&p.midi.forward).0]
}

impl Tab for Midi {
    fn label(&self) -> &str {
        "MIDI"
    }

    /// Again: back from the monitor.
    fn opened(&self, _: bool) {
        lock(&self.0).monitor = false;
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        if value != 127 {
            return;
        }
        let i = usize::from(cc.wrapping_sub(CC_SCREEN_BOT_1));
        let mut s = lock(&self.0);
        if s.monitor {
            if let Some(hidden) = s.hidden.get_mut(i) {
                *hidden = !*hidden;
            }
            return;
        }
        match i {
            0 => {
                if let Some(f) = p.filter() {
                    f.set(!f.on(), f.pass());
                    // Live paints them, or did
                    *lock(&p.list.lit) = None;
                }
            }
            1 => {
                let on = &mut lock(&p.midi.forward).0;
                *on = !*on;
            }
            2 => s.monitor = true,
            _ => {}
        }
    }

    fn turn(&self, _: &Arc<Push>, _: u8) {}

    fn strip(&self, p: &Push) -> Strip {
        let mut b: [Soft; 8] = Default::default();
        if lock(&self.0).monitor {
            for (b, label) in b.iter_mut().zip(["SENS", "SYSEX", "CC", "NOTE", "CHPRES"]) {
                *b = Soft::plain(label);
            }
            return (b, String::new());
        }
        let names = [["INTRCPT OFF", "INTRCPT ON"], ["FWRD OFF", "FWRD ON"]];
        for ((b, on), names) in b.iter_mut().zip(switches(p)).zip(names) {
            let look = if on { Look::On } else { Look::Off };
            *b = Soft::new(names[usize::from(on)], look);
        }
        b[2] = Soft::plain("MONITOR");
        (b, String::new())
    }

    fn lights(&self, p: &Push) -> [u8; 8] {
        let s = lock(&self.0);
        let on = |on: bool| if on { GREEN_LIT } else { RED_LIT };
        if s.monitor {
            let [a, b, c, d, e] = s.hidden.map(|hidden| on(!hidden));
            return [a, b, c, d, e, 0, 0, 0];
        }
        let [a, b] = switches(p).map(on);
        [a, b, LIT, 0, 0, 0, 0, 0]
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        let s = lock(&self.0);
        if !s.monitor {
            let t = &Theme::DEFAULT;
            let row = |(label, on): (&'static str, bool)| KvRow {
                label,
                value: if on { "ON" } else { "OFF" },
                value_col: if on { t.on_color } else { t.off_color },
            };
            let [a, b] = switches(p);
            let rows = [("Intercept", a), ("Forward", b)].map(row);
            return draw_kv_rows(c, t, TOP + 10, W, 28, 120, BOTTOM, &rows);
        }
        let mut y = TOP + 12;
        let mut shown = 0;
        let (all, _) = p.midi.last(RING);
        for e in all.iter().rev() {
            let what = e.decoded();
            if hidden(&s.hidden, &what) {
                continue;
            }
            let hex: Vec<_> = e.data.iter().map(|b| format!("{b:02X}")).collect();
            let what = truncate(&what, 48);
            let line = format!("{:<5} {what:<48} {}", e.dir(), hex.join(" "));
            draw(c, 8, y, &truncate(&line, 135), WHITE);
            y += 12;
            shown += 1;
            if shown == ROWS {
                return;
            }
        }
        if shown == 0 {
            draw(c, 8, y, "(no events)", GRAY);
        }
    }
}
