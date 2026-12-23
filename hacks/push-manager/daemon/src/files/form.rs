//! multipart/form-data, as it comes. Reads what Go's mime/multipart reads: names in bytes, lines
//! that end without \r, a backslash in a name from Windows.

use axum::body::Bytes;

/// Lines of one part before its data.
const HEAD: usize = 64 << 10;
/// Go's limit.
const PARTS: usize = 1000;

const CUT: &str = "it ends too early";

#[derive(Debug, PartialEq)]
pub enum Piece {
    /// A new file with this name. Then its data, then `End`.
    File(Vec<u8>),
    /// A new field.
    Field(Vec<u8>),
    Data(Bytes),
    End,
}

pub struct Form {
    dash: Vec<u8>, // --boundary
    next: Finder,  // the same after a line end
    rest: Bytes,   // came, and is not enough yet
    at: At,
    parts: usize,
}

enum At {
    /// Before a line that begins a part, or ends all. true: it must come now.
    Between(bool),
    Head(Vec<u8>),
    /// true: nobody wants it.
    Data {
        skip: bool,
        first: bool,
    },
    Ended,
}

impl Form {
    /// From the header Content-Type.
    pub fn new(kind: &[u8]) -> Result<Form, &'static str> {
        let (kind, values) = parameters(kind).ok_or("its Content-Type cannot be read")?;
        if kind != b"multipart/form-data" {
            return Err("it is no form");
        }
        let boundary = value(&values, b"boundary").ok_or("its Content-Type has no boundary")?;
        let dash = [b"--", boundary].concat();
        Ok(Form {
            next: Finder::new([b"\r\n", &dash[..]].concat()),
            dash,
            rest: Bytes::new(),
            at: At::Between(false),
            parts: 0,
        })
    }

    /// The last line was there. What comes after it does not count.
    pub fn ended(&self) -> bool {
        matches!(self.at, At::Ended)
    }

    pub fn read(&mut self, data: Bytes, out: &mut Vec<Piece>) -> Result<(), &'static str> {
        self.rest = if self.rest.is_empty() {
            data
        } else {
            [&self.rest[..], &data].concat().into()
        };
        while self.step(out)? {}
        Ok(())
    }

    /// Nothing more comes.
    pub fn end(&mut self) -> Result<(), &'static str> {
        if let At::Between(_) = self.at
            && self.is_last(&self.rest)
        {
            self.at = At::Ended;
        }
        if self.ended() { Ok(()) } else { Err(CUT) }
    }

    /// Line end of this form.
    fn line_end(&self) -> &[u8] {
        &self.next.what[..self.next.what.len() - self.dash.len()]
    }

    fn is_last(&self, line: &[u8]) -> bool {
        let Some(rest) = line.strip_prefix(&self.dash[..]) else {
            return false;
        };
        let rest = rest.strip_prefix(b"--").map(blanks);
        rest.is_some_and(|r| r.is_empty() || r == self.line_end())
    }

    /// false: needs more.
    fn step(&mut self, out: &mut Vec<Piece>) -> Result<bool, &'static str> {
        match &mut self.at {
            At::Ended => {
                self.rest.clear();
                Ok(false)
            }
            At::Between(now) => {
                let now = *now;
                let Some(line) = line(&mut self.rest)? else {
                    return Ok(false);
                };
                if let Some(rest) = line.strip_prefix(&self.dash[..]).map(blanks) {
                    if self.parts == 0 && rest == b"\n" {
                        self.next = Finder::new([b"\n", &self.dash[..]].concat());
                    }
                    if rest == self.line_end() {
                        self.parts += 1;
                        if self.parts > PARTS {
                            return Err("it has more than 1000 parts");
                        }
                        self.at = At::Head(Vec::new());
                        return Ok(true);
                    }
                }
                if self.is_last(&line) {
                    self.at = At::Ended;
                } else if now {
                    return Err("a part does not begin where it must");
                } else if self.parts == 0 {
                    // text before the form
                } else if line == self.line_end() {
                    self.at = At::Between(true);
                } else {
                    return Err("there is something between two parts");
                }
                Ok(true)
            }
            At::Head(head) => {
                let Some(line) = line(&mut self.rest)? else {
                    return Ok(false);
                };
                let text = line.strip_suffix(b"\n").unwrap_or(&line);
                let text = text.strip_suffix(b"\r").unwrap_or(text);
                if !text.is_empty() {
                    if text[0] == b' ' || text[0] == b'\t' {
                        head.pop(); // the line before goes on
                    }
                    head.extend(text);
                    head.push(b'\n');
                    return if head.len() > HEAD {
                        Err("the head of a part is too long")
                    } else {
                        Ok(true)
                    };
                }
                let (piece, skip) = begin(head)?;
                out.extend(piece);
                self.at = At::Data { skip, first: true };
                Ok(true)
            }
            At::Data { skip, first } => {
                let skip = *skip;
                // an empty part: its end comes without a line end before it
                if *first {
                    match ends(&self.rest, &self.dash) {
                        None => return Ok(false),
                        Some(true) => {
                            if !skip {
                                out.push(Piece::End);
                            }
                            self.at = At::Between(false);
                            return Ok(true);
                        }
                        Some(false) => *first = false,
                    }
                }
                let mut from = 0;
                loop {
                    let (n, whole) = self.next.find(&self.rest, from);
                    let end = match whole {
                        false => None,
                        true => ends(&self.rest[n..], &self.next.what),
                    };
                    if end == Some(false) {
                        from = n + 1;
                        continue;
                    }
                    let data = self.rest.split_to(n);
                    if !skip && !data.is_empty() {
                        out.push(Piece::Data(data));
                    }
                    if end.is_none() {
                        return Ok(false);
                    }
                    if !skip {
                        out.push(Piece::End);
                    }
                    self.at = At::Between(false);
                    return Ok(true);
                }
            }
        }
    }
}

fn blanks(text: &[u8]) -> &[u8] {
    let n = text
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    &text[n..]
}

/// Takes one line, with its end.
fn line(rest: &mut Bytes) -> Result<Option<Bytes>, &'static str> {
    match rest.iter().position(|b| *b == b'\n') {
        Some(n) => Ok(Some(rest.split_to(n + 1))),
        None if rest.len() > HEAD => Err("a line is too long"),
        None => Ok(None),
    }
}

/// Does `text` begin with this boundary? None: cannot be seen yet.
fn ends(text: &[u8], boundary: &[u8]) -> Option<bool> {
    let n = text.len().min(boundary.len());
    if text[..n] != boundary[..n] {
        return Some(false);
    }
    match text.get(boundary.len()) {
        Some(b' ' | b'\t' | b'\r' | b'\n') => Some(true),
        Some(b'-') => text.get(boundary.len() + 1).map(|b| *b == b'-'),
        Some(_) => Some(false),
        None => None,
    }
}

/// What a part is. No name: nobody wants it.
fn begin(head: &[u8]) -> Result<(Option<Piece>, bool), &'static str> {
    let mut found = None;
    for line in head.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let colon = line.iter().position(|b| *b == b':');
        let (name, value) = line.split_at(colon.ok_or("the head of a part cannot be read")?);
        let control = |b: &u8| *b < b' ' && *b != b'\t' || *b == 0x7f;
        if value.iter().any(control) {
            return Err("a name in it has control characters");
        }
        if name.eq_ignore_ascii_case(b"content-disposition") && found.is_none() {
            found = Some(&value[1..]);
        }
    }
    let nothing = Ok((None, true));
    let Some((kind, values)) = found.and_then(parameters) else {
        return nothing;
    };
    if kind != b"form-data" || value(&values, b"name").is_none_or(<[u8]>::is_empty) {
        return nothing;
    }
    let name = value(&values, b"name").unwrap_or_default().to_vec();
    Ok(match value(&values, b"filename") {
        Some(file) if !file.is_empty() => (Some(Piece::File(file.to_vec())), false),
        _ => (Some(Piece::Field(name)), false),
    })
}

type Values = Vec<(Vec<u8>, Vec<u8>)>;

fn value<'a>(values: &'a Values, name: &[u8]) -> Option<&'a [u8]> {
    values.iter().find(|v| v.0 == name).map(|v| &v.1[..])
}

/// `kind; name=value; name="value"`, as Go's mime.ParseMediaType. None: it would refuse.
fn parameters(text: &[u8]) -> Option<(Vec<u8>, Values)> {
    let n = text.iter().position(|b| *b == b';').unwrap_or(text.len());
    let kind = text[..n].trim_ascii().to_ascii_lowercase();
    let mut rest = text[n..].trim_ascii_start();
    let (mut plain, mut coded) = (Values::new(), Values::new());
    while !rest.is_empty() {
        if rest.trim_ascii() == b";" {
            break; // at the end: fine
        }
        let (name, more) = token(rest.strip_prefix(b";")?.trim_ascii_start());
        let more = more
            .trim_ascii_start()
            .strip_prefix(b"=")?
            .trim_ascii_start();
        if name.is_empty() {
            return None;
        }
        let (value, more) = match more.strip_prefix(b"\"") {
            Some(more) => quoted(more)?,
            None => {
                let (value, more) = token(more);
                (!value.is_empty()).then_some((value.to_vec(), more))?
            }
        };
        let name = name.to_ascii_lowercase();
        // name*=UTF-8''with%20escapes counts more than name=
        let (list, name, value) = match name.strip_suffix(b"*") {
            Some(name) => (&mut coded, name.to_vec(), decoded(&value)),
            None => (&mut plain, name, Some(value)),
        };
        if list.iter().any(|v| v.0 == name) {
            return None;
        }
        list.extend(value.map(|value| (name, value)));
        rest = more.trim_ascii_start();
    }
    coded.append(&mut plain); // `value` takes the first
    Some((kind, coded))
}

fn special(b: u8) -> bool {
    b"()<>@,;:\\\"/[]?=".contains(&b)
}

fn token(text: &[u8]) -> (&[u8], &[u8]) {
    let good = |b: &&u8| b.is_ascii_graphic() && !special(**b);
    text.split_at(text.iter().take_while(good).count())
}

/// After the first quote.
fn quoted(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut out = Vec::new();
    let mut n = 0;
    loop {
        match *text.get(n)? {
            b'"' => return Some((out, &text[n + 1..])),
            b'\r' | b'\n' => return None,
            // C:\music\x.wav stays
            b'\\' if text.get(n + 1).is_some_and(|b| special(*b)) => {
                n += 1;
                out.push(text[n]);
            }
            b => out.push(b),
        }
        n += 1;
    }
}

fn decoded(text: &[u8]) -> Option<Vec<u8>> {
    let mut parts = text.splitn(3, |b| *b == b'\'');
    let set = parts.next()?.to_ascii_lowercase();
    let text = parts.nth(1)?;
    if set != b"utf-8" && set != b"us-ascii" {
        return None;
    }
    unescaped(text, false)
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

/// Finds bytes in long data, and looks at few of it (Horspool).
struct Finder {
    what: Vec<u8>,
    skip: [usize; 256],
}

impl Finder {
    fn new(what: Vec<u8>) -> Finder {
        let mut skip = [what.len(); 256];
        for (n, b) in what[..what.len() - 1].iter().enumerate() {
            skip[usize::from(*b)] = what.len() - 1 - n;
        }
        Finder { what, skip }
    }

    /// Where it is, and true. Else where it could begin at the end of `data`, and false.
    fn find(&self, data: &[u8], from: usize) -> (usize, bool) {
        let size = self.what.len();
        let mut at = from;
        while at + size <= data.len() {
            let last = data[at + size - 1];
            if last == self.what[size - 1] && data[at..at + size] == self.what[..] {
                return (at, true);
            }
            at += self.skip[usize::from(last)];
        }
        let begins = |n: &usize| self.what.starts_with(&data[*n..]);
        let tail = data
            .len()
            .saturating_sub(size - 1)
            .max(from.min(data.len()));
        ((tail..data.len()).find(begins).unwrap_or(data.len()), false)
    }
}

#[cfg(test)]
mod tests;
