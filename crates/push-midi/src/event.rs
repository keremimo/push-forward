//! What a read gives: events of 28 bytes, some with more bytes behind them.

use crate::Addr;
use std::ops::Deref;

pub(crate) const SIZE: usize = 28;
/// Bytes follow behind the event, if this is the length type in the flags.
pub(crate) const VAR_LEN: u8 = 4;
const LENGTH_TYPE: u8 = 0x0C;

/// Types of events, numbers of the kernel (include/uapi/sound/asequencer.h).
pub mod kind {
    pub const NOTE_ON: u8 = 6;
    pub const NOTE_OFF: u8 = 7;
    pub const KEY_PRESS: u8 = 8;
    pub const CONTROLLER: u8 = 10;
    pub const PROGRAM: u8 = 11;
    pub const CHANNEL_PRESS: u8 = 12;
    pub const PITCH_BEND: u8 = 13;
    pub const SONG_POS: u8 = 20;
    pub const START: u8 = 30;
    pub const CONTINUE: u8 = 31;
    pub const STOP: u8 = 32;
    pub const CLOCK: u8 = 36;
    pub const SENSING: u8 = 42;
    pub const SYSEX: u8 = 130;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event<'a> {
    /// Notes: channel, note, velocity in bytes 0 to 2. Others: channel in byte 0, number in 4 to 7,
    /// value in 8 to 11. The kernel leaves old bytes in fields that `kind` does not have (a program
    /// change has no number, only a value): do not read them. [`raw`] knows.
    Fixed {
        kind: u8,
        from: Addr,
        data: [u8; 12],
    },
    /// With F0 and F7.
    SysEx { from: Addr, bytes: &'a [u8] },
}

/// Events in what one read of the kernel gave. The kernel fills bytes behind an event up to a
/// multiple of 28, with old bytes: skipped here, else buttons behind a SysEx get lost. A cut event
/// ends it. Other types with bytes behind them do not come out.
pub fn events(buf: &[u8]) -> impl Iterator<Item = Event<'_>> {
    let mut rest = buf;
    std::iter::from_fn(move || {
        loop {
            let (head, behind) = rest.split_first_chunk::<SIZE>()?;
            #[rustfmt::skip]
            let [kind, flags, _, _, _, _, _, _, _, _, _, _, client, port, _, _, data @ ..] = *head;
            let from = Addr { client, port };
            if flags & LENGTH_TYPE != VAR_LEN {
                // also 0x0C, which means nothing: a read gives 28 bytes for it too
                rest = behind;
                return Some(Event::Fixed { kind, from, data });
            }
            let [a, b, c, d, ..] = data;
            let len = u32::from_le_bytes([a, b, c, d]) as usize;
            let bytes = behind.get(..len)?;
            let filled = len.next_multiple_of(SIZE); // no overflow: so many bytes are there
            rest = behind.get(filled..).unwrap_or_default();
            if kind == kind::SYSEX {
                return Some(Event::SysEx { from, bytes });
            }
        }
    })
}

/// 1 to 3 MIDI bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Raw {
    One([u8; 1]),
    Two([u8; 2]),
    Three([u8; 3]),
}

impl Deref for Raw {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Raw::One(b) => b,
            Raw::Two(b) => b,
            Raw::Three(b) => b,
        }
    }
}

/// MIDI bytes of an event, as Push Manager's monitor shows them. `None`: it does not show this type.
/// Channel and note stay as they came, also above 15 and 127.
pub fn raw(kind: u8, data: &[u8; 12]) -> Option<Raw> {
    let [ch, note, velocity, _, number, _, _, _, a, b, c, d] = *data;
    let value = i32::from_le_bytes([a, b, c, d]);
    let low = (value & 0x7F) as u8;
    Some(match kind {
        kind::NOTE_ON if velocity == 0 => Raw::Three([0x80 | ch, note, 0]),
        kind::NOTE_ON => Raw::Three([0x90 | ch, note, velocity]),
        kind::NOTE_OFF => Raw::Three([0x80 | ch, note, velocity]),
        kind::KEY_PRESS => Raw::Three([0xA0 | ch, note, velocity]),
        kind::CONTROLLER => Raw::Three([0xB0 | ch, number & 0x7F, low]),
        kind::PROGRAM => Raw::Two([0xC0 | ch, low]),
        kind::CHANNEL_PRESS => Raw::Two([0xD0 | ch, (value.max(0) & 0x7F) as u8]),
        kind::PITCH_BEND => {
            let v = value.wrapping_add(8192).clamp(0, 16383); // wraps as in Go
            Raw::Three([0xE0 | ch, (v & 0x7F) as u8, (v >> 7) as u8])
        }
        kind::SENSING => Raw::One([0xFE]),
        _ => return None,
    })
}
