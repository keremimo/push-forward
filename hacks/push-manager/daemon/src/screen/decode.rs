//! MIDI bytes as text for the monitor, and the colour table of the Push. As Go's decodeMIDI.

use std::fmt::Write;

/// Question and answer for one colour begin with this.
pub const PALETTE: [u8; 7] = [0xF0, 0x00, 0x21, 0x1D, 0x01, 0x01, 0x04];

pub fn is_palette(data: &[u8]) -> bool {
    data.len() >= 17 && data.starts_with(&PALETTE)
}

/// Number, red, green, blue, white.
pub fn palette(data: &[u8]) -> Option<[u16; 5]> {
    let [i, r, r2, g, g2, b, b2, w, w2] = *data.get(7..16)? else {
        return None;
    };
    let wide = |low: u8, high: u8| u16::from(low) | u16::from(high) << 7;
    Some([i.into(), wide(r, r2), wide(g, g2), wide(b, b2), wide(w, w2)])
}

pub fn text(data: &[u8]) -> String {
    let Some(&status) = data.first() else {
        return "empty".into();
    };
    if status == 0xF0 {
        return match palette(data).filter(|_| is_palette(data)) {
            Some([i, r, g, b, _]) => format!("Palette[{i}] R={r} G={g} B={b}"),
            None => format!("SysEx ({} bytes)", data.len()),
        };
    }
    let ch = (status & 0x0F) + 1;
    match (status, data) {
        (0xF8, _) => "Clock".into(),
        (0xFA, _) => "Start".into(),
        (0xFB, _) => "Continue".into(),
        (0xFC, _) => "Stop".into(),
        (0xFE, _) => "Active Sensing".into(),
        (0xFF, _) => "System Reset".into(),
        (0xF1.., _) => format!("System 0x{status:02X}"),
        (0x80..0x90, [_, n, v, ..]) => format!("Note Off  ch={ch} note={n} vel={v}"),
        (0x90..0xA0, [_, n, 0, ..]) => format!("Note Off  ch={ch} note={n} (vel=0)"),
        (0x90..0xA0, [_, n, v, ..]) => format!("Note On   ch={ch} note={n} vel={v}"),
        (0xA0..0xB0, [_, n, v, ..]) => format!("Poly Pres ch={ch} note={n} val={v}"),
        (0xB0..0xC0, [_, n, v, ..]) => format!("CC        ch={ch} cc={n} val={v}"),
        (0xC0..0xD0, [_, n, ..]) => format!("Prog Ch   ch={ch} prog={n}"),
        (0xD0..0xE0, [_, v, ..]) => format!("Chan Pres ch={ch} val={v}"),
        (0xE0..=0xEF, [_, low, high, ..]) => {
            let bend = (i32::from(*high) << 7 | i32::from(*low)) - 8192;
            format!("Pitch Bend ch={ch} val={bend}")
        }
        _ => {
            let mut out = String::new();
            for (i, b) in data.iter().enumerate() {
                let space = if i > 0 { " " } else { "" };
                let _ = write!(out, "{space}{b:02X}");
            }
            out
        }
    }
}
