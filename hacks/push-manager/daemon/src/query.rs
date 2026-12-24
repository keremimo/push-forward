//! the part of an address after "?", as Go's url.ParseQuery reads it. one place for all routes.

/// Values are bytes. A pair with a bad % or a ; is left out.
pub struct Query {
    all: Vec<(Vec<u8>, Vec<u8>)>,
    /// Something was left out.
    pub bad: bool,
}

impl Query {
    pub fn new(text: Option<&str>) -> Query {
        let mut query = Query {
            all: Vec::new(),
            bad: false,
        };
        let text = text.unwrap_or("").as_bytes();
        for pair in text.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
            let n = pair.iter().position(|b| *b == b'=');
            let (key, value) = pair.split_at(n.unwrap_or(pair.len()));
            let value = value.strip_prefix(b"=").unwrap_or(value);
            match (unescaped(key, true), unescaped(value, true)) {
                (Some(key), Some(value)) if !pair.contains(&b';') => query.all.push((key, value)),
                _ => query.bad = true,
            }
        }
        query
    }

    /// The first with this name, or "".
    pub fn get(&self, key: &str) -> &[u8] {
        let found = self.all.iter().find(|p| p.0 == key.as_bytes());
        found.map_or(b"", |p| &p.1)
    }
}

/// %41 as A. None: a bad one. `plus`: + is a space.
pub fn unescaped(text: &[u8], plus: bool) -> Option<Vec<u8>> {
    let digit = |b: Option<&u8>| (*b? as char).to_digit(16);
    let mut out = Vec::with_capacity(text.len());
    let mut n = 0;
    while n < text.len() {
        match text[n] {
            b'%' => {
                let byte = digit(text.get(n + 1))? * 16 + digit(text.get(n + 2))?;
                out.push(byte as u8);
                n += 2;
            }
            b'+' if plus => out.push(b' '),
            b => out.push(b),
        }
        n += 1;
    }
    Some(out)
}

/// For JSON. Bytes that are no UTF-8 become marks, one for each byte, as Go's JSON does.
pub fn text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for part in bytes.utf8_chunks() {
        out.push_str(part.valid());
        out.extend(part.invalid().iter().map(|_| '\u{fffd}'));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_read_as_in_go() {
        let q = |text: &str| Query::new(Some(text));
        let path = |text: &str| q(text).get("path").escape_ascii().to_string();
        for (text, want) in [
            ("path=/a+b%2Bc", "/a b+c"),
            ("path=%ff", "\\xff"),
            ("path=1&path=2", "1"),
            ("Path=1", ""),
            ("path=a;b&path=c", "c"),
            ("path=%zz&path=c", "c"),
            ("p%61th=a=b", "a=b"),
            ("path", ""),
        ] {
            assert_eq!(path(text), want, "{text}");
        }
        assert_eq!(Query::new(None).get("path"), b"");
        assert!(q("path=a&x=%").bad && !q("path=a&&x").bad);
    }
}
