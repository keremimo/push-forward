//! QR code of a short text: a phone reads it from the screen of the Push, or from our page, and opens
//! the address. The maths is `qrcodegen`'s. Here: how big, and the picture.
//!
//! Give it big letters only (`link`): a code has a short way to write A-Z, 0-9 and `:/.`, and with it an
//! address of ours fits 25 squares a row. On the 124 rows of a tab each square is then 4 pixels, not 3.

use qrcodegen::{QrCode, QrCodeEcc};
use std::fmt::Write;

/// White around it, in squares. The norm wants 4, phones read it with 2: more room for each square.
pub const EDGE: usize = 2;

/// An address as a code wants it. Phones open `HTTP://` as `http://`. Only for addresses whose path we
/// also answer in big letters.
pub fn link(address: &str) -> String {
    address.to_ascii_uppercase()
}

pub struct Code {
    /// Squares in a row, without the edge.
    side: usize,
    dark: Vec<bool>,
}

impl Code {
    /// None: too long for a code.
    pub fn of(text: &str) -> Option<Code> {
        // Low: a screen has no dirt. It takes more by itself where that costs no square
        let code = QrCode::encode_text(text, QrCodeEcc::Low).ok()?;
        let side = code.size();
        let all = (0..side).flat_map(|y| (0..side).map(move |x| (x, y)));
        Some(Code {
            side: side as usize,
            dark: all.map(|(x, y)| code.get_module(x, y)).collect(),
        })
    }

    /// Squares in a row, with the white edge.
    pub fn side(&self) -> usize {
        self.side + 2 * EDGE
    }

    /// Is this square dark? Counted with the edge. Outside: no.
    pub fn dark(&self, x: usize, y: usize) -> bool {
        let inside = |n: usize| (EDGE..EDGE + self.side).contains(&n);
        inside(x) && inside(y) && self.dark[(y - EDGE) * self.side + (x - EDGE)]
    }

    /// Rows of dark squares: x, y, how many. A picture needs far less of them than squares.
    pub fn runs(&self) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for y in 0..self.side() {
            let mut x = 0;
            while x < self.side() {
                let from = x;
                while x < self.side() && self.dark(x, y) {
                    x += 1;
                }
                if x > from {
                    out.push((from, y, x - from));
                }
                x += 1;
            }
        }
        out
    }

    /// For a page. One square is one unit, the page sets the size.
    pub fn svg(&self) -> String {
        let side = self.side();
        let mut path = String::new();
        for (x, y, long) in self.runs() {
            let _ = write!(path, "M{x} {y}h{long}v1h-{long}z");
        }
        format!(
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {0} {0}" "#,
                r##"shape-rendering="crispEdges"><rect width="{0}" height="{0}" fill="#fff"/>"##,
                r##"<path d="{1}" fill="#000"/></svg>"##
            ),
            side, path
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(code: &Code) -> Vec<String> {
        let row = |y| (0..code.side()).map(move |x| if code.dark(x, y) { '#' } else { '.' });
        (0..code.side()).map(|y| row(y).collect()).collect()
    }

    /// The three corners that a phone looks for, and the white edge around all of it.
    #[test]
    fn has_the_shape_of_a_code() {
        let code = Code::of(&link("http://192.168.1.23:7701")).unwrap();
        let rows = rows(&code);
        let side = code.side();
        const CORNER: [&str; 7] = [
            "#######", "#.....#", "#.###.#", "#.###.#", "#.###.#", "#.....#", "#######",
        ];
        for (x, y) in [
            (EDGE, EDGE),
            (side - EDGE - 7, EDGE),
            (EDGE, side - EDGE - 7),
        ] {
            for (i, want) in CORNER.iter().enumerate() {
                assert_eq!(&rows[y + i][x..x + 7], *want, "corner at {x},{y}");
            }
        }
        for i in 0..side {
            for edge in (0..EDGE).chain(side - EDGE..side) {
                assert!(!code.dark(i, edge) && !code.dark(edge, i));
            }
        }
        assert!(!code.dark(side, 3) && !code.dark(3, side));
    }

    /// The longest address of a Push, and of a report, at 4 pixels a square on the 124 rows of a tab.
    #[test]
    fn fits_on_the_screen() {
        let page = Code::of(&link("http://192.168.100.123:7701")).unwrap();
        let report = Code::of(&link("http://192.168.100.123:7701/r/0123456789ab")).unwrap();
        assert_eq!((page.side(), report.side()), (25 + 2 * EDGE, 25 + 2 * EDGE));
        assert!(report.side() * 4 <= 124);
        // small letters need the long way: one size more
        let small = Code::of("http://192.168.100.123:7701/r/0123456789ab").unwrap();
        assert_eq!(small.side(), 29 + 2 * EDGE);
    }

    #[test]
    fn runs_are_the_dark_squares() {
        let code = Code::of("http://10.0.0.2:7701").unwrap();
        let mut seen = vec![false; code.side() * code.side()];
        for (x, y, long) in code.runs() {
            assert!(long > 0);
            for x in x..x + long {
                assert!(!std::mem::replace(&mut seen[y * code.side() + x], true));
            }
        }
        for y in 0..code.side() {
            for x in 0..code.side() {
                assert_eq!(seen[y * code.side() + x], code.dark(x, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn svg_is_one_white_square_with_the_dark_rows() {
        let code = Code::of("http://10.0.0.2:7701").unwrap();
        let svg = code.svg();
        let side = code.side();
        assert!(svg.starts_with(&format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}""#
        )));
        assert_eq!(svg.matches('M').count(), code.runs().len());
        assert!(svg.ends_with("</svg>") && !svg.contains('\n'));
    }

    #[test]
    fn too_long_is_no_code() {
        assert!(Code::of(&"x".repeat(4000)).is_none());
    }
}
