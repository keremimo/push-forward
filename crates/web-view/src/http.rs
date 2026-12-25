//! As much HTTP as Push Manager needs from us. One request for each connection.

use std::io::{self, ErrorKind, Read, Write};

const HEAD: usize = 64 << 10;
/// Of one request: a page can send a preset.
const BODY: usize = 64 << 20;

#[derive(Debug, Default, PartialEq)]
pub struct Request {
    pub method: String,
    /// with what is after the ?
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        find(&self.headers, name)
    }

    /// The browser wants a page, not a part of one.
    pub fn is_page(&self) -> bool {
        let accept = self.header("accept").unwrap_or_default();
        self.method == "GET" && accept.starts_with("text/html")
    }
}

pub fn find<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut all = headers.iter();
    all.find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// "Name: value" lines.
pub fn headers(text: &str) -> Vec<(String, String)> {
    let lines = text.split('\n').filter_map(|line| line.split_once(':'));
    lines
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .filter(|(name, _)| !name.is_empty())
        .collect()
}

pub fn read(from: &mut impl Read) -> io::Result<Request> {
    let bad = || io::Error::from(ErrorKind::InvalidData);
    let (mut data, mut piece) = (Vec::new(), [0; 16 << 10]);
    let end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = from.read(&mut piece)?;
        if n == 0 || data.len() > HEAD {
            return Err(bad());
        }
        data.extend(&piece[..n]);
    };
    let mut body = data.split_off(end + 4);
    let head = String::from_utf8_lossy(&data[..end]).into_owned();
    let (first, rest) = head.split_once("\r\n").unwrap_or((&head, ""));
    let mut words = first.split(' ');
    let (Some(method), Some(path)) = (words.next(), words.next()) else {
        return Err(bad());
    };
    let headers = headers(rest);
    let size = match find(&headers, "content-length") {
        Some(size) => size.parse().map_err(|_| bad())?,
        None => 0,
    };
    // a browser never sends its body in pieces
    if size > BODY || find(&headers, "transfer-encoding").is_some() || !path.starts_with('/') {
        return Err(bad());
    }
    body.truncate(size);
    let left = size - body.len();
    if from.by_ref().take(left as u64).read_to_end(&mut body)? != left {
        return Err(bad());
    }
    let (method, path) = (method.to_owned(), path.to_owned());
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

/// Not for the browser: the page is at another address there, and with our script in it.
const OUT: [&str; 11] = [
    "connection",
    "content-length",
    "content-security-policy",
    "content-security-policy-report-only",
    "cross-origin-opener-policy",
    "keep-alive",
    "set-cookie",
    "strict-transport-security",
    "transfer-encoding",
    "x-frame-options",
    "cache-control",
];

pub fn write(
    to: &mut impl Write,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {status} Page\r\n");
    for (name, value) in headers {
        let is_plain = !name.contains([' ', '\r']) && !value.contains(['\r', '\n']);
        if is_plain && !OUT.iter().any(|out| out.eq_ignore_ascii_case(name)) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    // 204 and 304 have no body, and no size of one
    if status != 204 && status != 304 {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Cache-Control: no-store\r\nConnection: close\r\n\r\n");
    to.write_all(head.as_bytes())?;
    to.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_request() {
        let text = b"POST /a?b=1 HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello more";
        // in small pieces, as a network gives it
        let got = read(&mut Read::chain(&text[..30], &text[30..])).unwrap();
        assert_eq!((&*got.method, &*got.path), ("POST", "/a?b=1"));
        assert_eq!(got.header("HOST"), Some("x"));
        assert_eq!(got.body, b"hello");
        for bad in [
            "GET / HTTP/1.1\r\nHost: x\r\n",
            "GET\r\n\r\n",
            "GET http://x/ HTTP/1.1\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 9\r\n\r\nshort",
            "POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        ] {
            assert!(read(&mut bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_a_plugin_says_cannot_break_the_answer() {
        let all = headers(
            "Content-Type: text/css\r\nX-Frame-Options: DENY\nset-cookie: a=1\nnothing\n: x",
        );
        let mut out = Vec::new();
        write(&mut out, 200, &all, b"body").unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "HTTP/1.1 200 Page\r\nContent-Type: text/css\r\nContent-Length: 4\r\n\
             Cache-Control: no-store\r\nConnection: close\r\n\r\nbody"
        );
        let mut out = Vec::new();
        let evil = [("A".to_owned(), "b\r\nC: d".to_owned())];
        write(&mut out, 204, &evil, b"").unwrap();
        assert!(!String::from_utf8(out).unwrap().contains("C: d"));
    }
}
