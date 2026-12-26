//! messages: u32 length of the data, u8 type, data. little endian.
//!
//! to us:   B id, P id f64, E id   begin, change, end of an edit
//!          S data                 whole state, for the plugin in Live
//!          G                      give S and K
//!          L                      give N
//!          W scale (f32)          open the plugin's own window. answer: V or F
//!          X                      close it
//! from us: S, K                   state of component and controller. first thing after connect
//!          S                      Live has loaded another state. can come more than once
//!          P id f64               changed in Live: automation, a knob on the Push
//!          N text                 one line for each parameter: number, value, name (tabs)
//!          V window, width, height (u32 each), class (16 bytes), display (text)   the window is open, or has a new size
//!          F text                 no window: why
//!          A                      W was heard, V or F comes. a plugin can need seconds to open

use std::collections::{BTreeMap, BTreeSet};

const HEAD: usize = 5;
/// a state is some KB to some MB. more: something is wrong, close
pub const MOST: usize = 64 << 20;

pub fn message(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEAD + data.len());
    out.extend(u32::try_from(data.len()).unwrap_or(0).to_le_bytes());
    out.push(kind);
    out.extend(data);
    out
}

pub fn change(id: u32, value: f64) -> Vec<u8> {
    let mut data = id.to_le_bytes().to_vec();
    data.extend(value.to_le_bytes());
    message(b'P', &data)
}

#[derive(Debug, PartialEq)]
pub enum Ask {
    Begin(u32),
    Change(u32, f64),
    End(u32),
    State(Vec<u8>),
    GiveState,
    GiveNames,
    Show(f32),
    Hide,
}

impl Ask {
    /// None: not known, or broken. skip it
    fn read(kind: u8, data: &[u8]) -> Option<Ask> {
        let id = || Some(u32::from_le_bytes(*data.first_chunk()?));
        Some(match kind {
            b'B' => Ask::Begin(id()?),
            b'E' => Ask::End(id()?),
            b'P' if data.len() == 12 => {
                let value = f64::from_le_bytes(*data.last_chunk()?);
                if !(0.0..=1.0).contains(&value) {
                    return None;
                }
                Ask::Change(id()?, value)
            }
            b'S' if !data.is_empty() => Ask::State(data.to_vec()),
            b'G' => Ask::GiveState,
            b'L' => Ask::GiveNames,
            b'W' => {
                let scale = f32::from_le_bytes(*data.first_chunk()?);
                // not a number: 1
                Ask::Show(if (0.5..=4.0).contains(&scale) {
                    scale
                } else {
                    1.0
                })
            }
            b'X' => Ask::Hide,
            _ => return None,
        })
    }
}

/// bytes that came, cut into messages
#[derive(Default)]
pub struct Inbox(Vec<u8>);

impl Inbox {
    /// Err: too long, close
    pub fn put(&mut self, bytes: &[u8]) -> Result<(), ()> {
        self.0.extend(bytes);
        match self.0.first_chunk() {
            Some(n) if u32::from_le_bytes(*n) as usize > MOST => Err(()),
            _ => Ok(()),
        }
    }

    pub fn next(&mut self) -> Option<Ask> {
        loop {
            let length = u32::from_le_bytes(*self.0.first_chunk()?) as usize;
            let all = HEAD.checked_add(length)?;
            let ask = Ask::read(*self.0.get(4)?, self.0.get(HEAD..all)?);
            self.0.drain(..all);
            if ask.is_some() {
                return ask;
            }
        }
    }
}

/// what Live has changed and the window does not know, and what the window holds
#[derive(Default)]
pub struct Edits {
    back: BTreeMap<u32, f64>,
    held: BTreeSet<u32>,
}

impl Edits {
    /// Live has a new value. while the window holds the knob, the window wins
    pub fn live_set(&mut self, id: u32, value: f64) {
        if !self.held.contains(&id) {
            self.back.insert(id, value);
        }
    }

    /// false: is open already
    pub fn begin(&mut self, id: u32) -> bool {
        self.back.remove(&id);
        self.held.insert(id)
    }

    /// false: was not open
    pub fn end(&mut self, id: u32) -> bool {
        self.held.remove(&id)
    }

    pub fn is_held(&self, id: u32) -> bool {
        self.held.contains(&id)
    }

    pub fn holds(&self) -> bool {
        !self.held.is_empty()
    }

    pub fn take_back(&mut self) -> BTreeMap<u32, f64> {
        std::mem::take(&mut self.back)
    }

    /// window gone: these edits are still open in Live
    pub fn close(&mut self) -> BTreeSet<u32> {
        std::mem::take(self).held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_in_pieces() {
        let mut all = message(b'B', &7u32.to_le_bytes());
        all.extend(change(7, 0.5));
        all.extend(message(b'S', b"state"));
        all.extend(message(b'G', b""));
        let mut inbox = Inbox::default();
        let mut got = Vec::new();
        for byte in all {
            inbox.put(&[byte]).unwrap();
            got.extend(inbox.next());
        }
        let state = Ask::State(b"state".to_vec());
        assert_eq!(
            got,
            [Ask::Begin(7), Ask::Change(7, 0.5), state, Ask::GiveState]
        );
    }

    #[test]
    fn bad_messages_are_skipped() {
        let mut inbox = Inbox::default();
        for bad in [
            change(1, f64::NAN),
            change(1, 1.5),
            message(b'P', b"short"),
            message(b'B', b""),
            message(b'S', b""),
            message(b'?', b"what"),
        ] {
            inbox.put(&bad).unwrap();
        }
        inbox.put(&message(b'W', b"")).unwrap();
        inbox.put(&message(b'W', &f32::NAN.to_le_bytes())).unwrap();
        inbox.put(&message(b'W', &2f32.to_le_bytes())).unwrap();
        inbox.put(&message(b'X', b"")).unwrap();
        inbox.put(&message(b'L', b"")).unwrap();
        assert_eq!(inbox.next(), Some(Ask::Show(1.0)));
        assert_eq!(inbox.next(), Some(Ask::Show(2.0)));
        assert_eq!(inbox.next(), Some(Ask::Hide));
        assert_eq!(inbox.next(), Some(Ask::GiveNames));
        assert_eq!(inbox.next(), None);
        assert!(inbox.put(&[255; 5]).is_err());
    }

    #[test]
    fn window_wins_while_it_holds() {
        let mut edits = Edits::default();
        edits.live_set(1, 0.1);
        assert!(edits.begin(1));
        assert!(!edits.begin(1));
        edits.live_set(1, 0.2);
        edits.live_set(2, 0.3);
        edits.live_set(2, 0.4);
        assert_eq!(edits.take_back(), BTreeMap::from([(2, 0.4)]));
        assert!(edits.end(1));
        assert!(!edits.end(1));
        edits.live_set(1, 0.2);
        assert_eq!(edits.take_back().len(), 1);
        edits.begin(3);
        assert_eq!(edits.close(), BTreeSet::from([3]));
        assert!(!edits.holds());
    }
}
