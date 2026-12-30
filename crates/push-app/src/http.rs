//! The little HTTP that Push Manager needs from us. Only on this computer, so: no names, no TLS.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(2);
/// Of an answer that is read.
const MOST: usize = 1 << 20;

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// One line of a head. Longer than 8 kB: an error.
pub(crate) fn read_line(r: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    r.take(8192).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(line.trim_end().to_owned())
}

/// Status and the length of what comes behind.
fn read_head(r: &mut impl BufRead) -> io::Result<(u16, Option<usize>)> {
    let first = read_line(r)?;
    let status = first
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("no status"))?;
    let mut length = None;
    loop {
        let l = read_line(r)?;
        if l.is_empty() {
            return Ok((status, length));
        }
        if let Some((k, v)) = l.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().ok();
        }
    }
}

/// An answer that goes on: its body, line by line. 1.0: then it is not in chunks. `quiet`: a read
/// that waits longer fails.
pub fn stream(addr: SocketAddr, path: &str, quiet: Duration) -> io::Result<BufReader<TcpStream>> {
    let mut s = TcpStream::connect_timeout(&addr, LIMIT)?;
    s.set_read_timeout(Some(quiet))?;
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {addr}\r\n\r\n").as_bytes())?;
    let mut r = BufReader::new(s);
    match read_head(&mut r)? {
        (200, _) => Ok(r),
        (n, _) => Err(bad(&format!("status {n}"))),
    }
}

/// Sends, over one connection as long as it stays.
pub struct Poster {
    addr: SocketAddr,
    app: &'static str,
    to: Option<BufReader<TcpStream>>,
}

impl Poster {
    pub fn new(addr: SocketAddr, app: &'static str) -> Self {
        Self {
            addr,
            app,
            to: None,
        }
    }

    /// The status. A connection that has ended in the meantime: once more with a new one.
    pub fn post(&mut self, path: &str, kind: &str, body: &[u8]) -> io::Result<u16> {
        let old = self.to.is_some();
        match self.once(path, kind, body, LIMIT, None) {
            Err(_) if old => self.once(path, kind, body, LIMIT, None),
            r => r,
        }
    }

    /// JSON there and back: the status, and what the answer says (at most 1 MB). `limit`: so long the answer may
    /// take. Once more with a new connection only if the old one has ended: an answer that came too late is an
    /// error, and what was asked can have happened.
    pub fn ask(&mut self, path: &str, body: &[u8], limit: Duration) -> io::Result<(u16, Vec<u8>)> {
        let kind = "application/json";
        let mut said = Vec::new();
        let old = self.to.is_some();
        let late = |e: &io::Error| {
            matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            )
        };
        let status = match self.once(path, kind, body, limit, Some(&mut said)) {
            Err(e) if old && !late(&e) => {
                said.clear();
                self.once(path, kind, body, limit, Some(&mut said))
            }
            r => r,
        }?;
        Ok((status, said))
    }

    /// `said`: where the answer's body goes. None: it is not kept.
    fn once(
        &mut self,
        path: &str,
        kind: &str,
        body: &[u8],
        limit: Duration,
        said: Option<&mut Vec<u8>>,
    ) -> io::Result<u16> {
        let mut r = match self.to.take() {
            Some(r) => r,
            None => {
                let s = TcpStream::connect_timeout(&self.addr, LIMIT)?;
                s.set_write_timeout(Some(LIMIT))?;
                s.set_nodelay(true)?;
                BufReader::new(s)
            }
        };
        r.get_ref().set_read_timeout(Some(limit))?;
        let (addr, app, n) = (self.addr, self.app, body.len());
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nX-Push-Hack-App: {app}\r\nContent-Type: {kind}\r\nContent-Length: {n}\r\n\r\n"
        );
        r.get_mut().write_all(head.as_bytes())?;
        r.get_mut().write_all(body)?;
        let (status, length) = read_head(&mut r)?;
        // no length: we do not know where the next answer starts
        if let Some(n) = length {
            match said {
                Some(_) if n > MOST => return Err(bad("the answer is too long")),
                Some(said) => {
                    r.by_ref().take(n as u64).read_to_end(said)?;
                    if said.len() != n {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                }
                None => _ = io::copy(&mut r.by_ref().take(n as u64), &mut io::sink())?,
            }
            self.to = Some(r);
        }
        Ok(status)
    }
}
