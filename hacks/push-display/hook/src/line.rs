//! one log line on the stack. no allocation.
#![forbid(unsafe_code)]

use std::ffi::CStr;
use std::fmt;

const SIZE: usize = 512; // C: char buf[512], 511 bytes of text

/// longer text is cut, as C vsnprintf.
pub struct Line {
    buf: [u8; SIZE], // always a 0 after the text
    len: usize,
}

impl Line {
    pub const fn new() -> Self {
        Line {
            buf: [0; SIZE],
            len: 0,
        }
    }

    pub fn text(&self) -> &CStr {
        CStr::from_bytes_until_nul(&self.buf).unwrap_or_default()
    }
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let n = s.len().min(SIZE - 1 - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// bytes as "ff cc aa ", space after each (log of first frames).
pub struct HexEach<'a>(pub &'a [u8]);

impl fmt::Display for HexEach<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x} "))
    }
}

/// first 4 bytes, missing ones 0: "90 24 7f 00".
pub struct Hex4<'a>(pub &'a [u8]);

impl fmt::Display for Hex4<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let at = |i| self.0.get(i).copied().unwrap_or(0);
        write!(f, "{:02x} {:02x} {:02x} {:02x}", at(0), at(1), at(2), at(3))
    }
}

/// address as C %p.
pub struct Addr(pub usize);

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.0 {
            0 => f.write_str("(nil)"),
            a => write!(f, "{a:#x}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn cut_at_511() {
        let mut l = Line::new();
        assert_eq!(l.text(), c"");
        write!(l, "{:<300}{:<300}", "a", "b").unwrap();
        assert_eq!(l.text().to_bytes().len(), 511);
        l.write_str("more").unwrap();
        assert_eq!(l.text().to_bytes().len(), 511);
    }

    #[test]
    fn formats() {
        assert_eq!(HexEach(&[0xFF, 0x0C]).to_string(), "ff 0c ");
        assert_eq!(HexEach(&[]).to_string(), "");
        assert_eq!(Hex4(&[0x90, 1]).to_string(), "90 01 00 00");
        assert_eq!(Hex4(&[1, 2, 3, 4, 5]).to_string(), "01 02 03 04");
        assert_eq!(Addr(0).to_string(), "(nil)");
        assert_eq!(Addr(0x7f00).to_string(), "0x7f00");
        // as C %-7d
        assert_eq!(format!("{:<7}|", 16), "16     |");
    }
}
