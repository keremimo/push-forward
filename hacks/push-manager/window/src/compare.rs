//! Did more than parameters change? A second, hidden copy gets only the changes of parameters. If its
//! state changes in the same way as that of the window, nothing else happened.

use std::collections::BTreeMap;

/// Pieces of a state in XML, and how often each is there. Any other state is one piece.
#[derive(Clone, Default, PartialEq)]
pub struct Pieces(BTreeMap<Vec<u8>, usize>);

const XML: &[u8] = b"<?xml";
/// One hand can turn so many: a field for two, linked ones, a drawn curve.
const KNOBS: usize = 8;

impl Pieces {
    pub fn of(state: &[u8]) -> Pieces {
        let mut all = BTreeMap::new();
        let start = state.windows(XML.len()).position(|w| w == XML);
        let Some(start) = start else {
            all.insert(state.to_vec(), 1);
            return Pieces(all);
        };
        // what is in front is a head of the plugin's own, with lengths in it. The last one can have
        // bytes behind it: they are part of it
        for piece in state[start..].split(|&b| b == b'<').skip(1) {
            *all.entry(piece.to_vec()).or_default() += 1;
        }
        Pieces(all)
    }

    /// What is here and not there.
    fn without(&self, other: &Pieces) -> Pieces {
        let left = |(piece, n): (&Vec<u8>, &usize)| {
            let n = n.saturating_sub(other.0.get(piece).copied().unwrap_or(0));
            (n > 0).then(|| (piece.clone(), n))
        };
        Pieces(self.0.iter().filter_map(left).collect())
    }
}

/// The states of both when they were the same sound.
pub struct Base {
    window: Pieces,
    hidden: Pieces,
    packed: bool,
    /// Asked twice, the window gave the same.
    steady: bool,
}

impl Base {
    pub fn new(window: &[u8], hidden: &[u8], again: &[u8]) -> Base {
        let packed = !window.windows(XML.len()).any(|w| w == XML);
        Base {
            window: Pieces::of(window),
            hidden: Pieces::of(hidden),
            packed,
            steady: window == again,
        }
    }

    /// Two copies with the same sound have different states, and we cannot look into them: each knob
    /// would look like a new preset.
    pub fn useless(&self) -> bool {
        self.packed && self.window != self.hidden
    }

    /// For a useless one: did a hand of the user do more than turn a knob, as a new preset does? `turned`: so many
    /// parameters. Without any, the state itself says it. A knob alone never counts: Live would load the
    /// whole sound again each time.
    pub fn is_more(&self, window: &[u8], turned: usize) -> bool {
        turned > KNOBS || turned == 0 && self.steady && self.window != Pieces::of(window)
    }

    /// Only parameters changed since then.
    pub fn same(&self, window: &[u8], hidden: &[u8]) -> bool {
        Pieces::of(window).without(&self.window) == Pieces::of(hidden).without(&self.hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_knob_a_window_size_and_a_preset() {
        let state = |width: u32, pitch: f32, name: &str| {
            format!("head<?xml v?><patch><w v=\"{width}\"/><p v=\"{pitch}\"/><n v=\"{name}\"/>")
                .into_bytes()
        };
        let base = Base::new(&state(900, 0.5, "Init"), &state(0, 0.5, "Init"), b"");
        assert!(!base.useless());
        assert!(base.same(&state(900, 0.7, "Init"), &state(0, 0.7, "Init")));
        assert!(!base.same(&state(900, 0.7, "Bass"), &state(0, 0.7, "Init")));
        assert!(!base.same(&state(900, 0.7, "Init"), &state(0, 0.5, "Init")));
    }

    #[test]
    fn a_packed_state() {
        let base = Base::new(b"abc", b"abc", b"abc");
        assert!(!base.useless() && base.same(b"abd", b"abd") && !base.same(b"abd", b"abc"));
        let base = Base::new(b"abc", b"abd", b"abc");
        assert!(base.useless());
        assert!(!base.is_more(b"abx", 1) && !base.is_more(b"abc", 0));
        assert!(!Base::new(b"abc", b"abd", b"abe").is_more(b"abx", 0));
        assert!(base.is_more(b"abx", 0) && base.is_more(b"abx", 40));
    }
}
