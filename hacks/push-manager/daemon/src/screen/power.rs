//! The power button and the battery. Push3 asks "power state?" once a second, and the answer goes to all
//! who read the Live Port. We only listen.
//!
//!     F0 00 21 1D 01 01 3A <status> <level> F7
//!     status 0x20  plugged in
//!            0x03  charge: 0 no, 1 charging, 2 unavailable
//!            0x08  short press waits, 0x10 long press waits: until Push3 has seen it
//!     level  0 to 100

use super::lock;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HEAD: [u8; 7] = [0xF0, 0x00, 0x21, 0x1D, 0x01, 0x01, 0x3A];
/// Without an answer for so long nobody knows the level.
const STALE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct State {
    pub plugged: bool,
    pub charge: u8,
    pub level: u8,
    pub pressed: bool,
}

impl State {
    pub fn read(bytes: &[u8]) -> Option<State> {
        let [status, level, 0xF7] = *bytes.strip_prefix(&HEAD)? else {
            return None;
        };
        (status <= 0x7F && level <= 100).then_some(State {
            plugged: status & 0x20 != 0,
            charge: status & 0x03,
            level,
            pressed: status & 0x18 != 0,
        })
    }

    pub fn label(&self) -> &'static str {
        match (self.plugged, self.charge) {
            (false, _) => "Discharging",
            (true, 1) => "Charging",
            _ => "Plugged in",
        }
    }
}

#[derive(Default)]
pub struct Power(Mutex<Option<(State, Instant)>>);

impl Power {
    /// true, once for each press of the power button.
    pub fn hear(&self, bytes: &[u8], now: Instant) -> bool {
        let Some(state) = State::read(bytes) else {
            return false;
        };
        let was = lock(&self.0).replace((state, now));
        state.pressed && !was.is_some_and(|(s, _)| s.pressed)
    }

    pub fn latest(&self, now: Instant) -> Option<State> {
        let last = *lock(&self.0);
        let fresh = |t: Instant| now.duration_since(t) <= STALE;
        last.filter(|(_, t)| fresh(*t)).map(|(s, _)| s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(status: u8, level: u8) -> Vec<u8> {
        [&HEAD[..], &[status, level, 0xF7]].concat()
    }

    // seen on a Push, 2026-11-09
    #[test]
    fn states() {
        for (status, level, label) in [
            (0x22, 0x63, "Plugged in"),
            (0x02, 0x63, "Discharging"),
            (0x00, 0x5E, "Discharging"),
            (0x21, 0x5E, "Charging"),
        ] {
            let s = State::read(&message(status, level)).unwrap();
            assert_eq!((s.level, s.label(), s.pressed), (level, label, false));
        }
        assert_eq!(State::read(&message(0x22, 101)), None);
        assert_eq!(State::read(&message(0x80, 50)), None);
        assert_eq!(State::read(&message(0x08, 50)[..9]), None);
    }

    #[test]
    fn one_press_is_said_once() {
        let (p, now) = (Power::default(), Instant::now());
        let hear = |status| p.hear(&message(status, 50), now);
        assert_eq!(
            [0, 8, 8, 0, 0x10, 0x18].map(hear),
            [false, true, false, false, true, false]
        );
        assert!(p.latest(now + STALE).is_some());
        assert!(p.latest(now + STALE + Duration::from_millis(1)).is_none());
    }
}
