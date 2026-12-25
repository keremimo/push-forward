//! Requests inside Push Manager, and to programs on this Push. The first go to our own routes, without a
//! connection. While Go is in front they go over the link: it has all routes, and gives ours back to us.

use crate::web::App;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::timeout;

/// Of an answer.
const MOST: usize = 16 << 20;

/// Status and body.
pub type Answer = io::Result<(u16, Vec<u8>)>;

/// Blocks: never where the screen is drawn or a button is read.
pub trait Ask: Send + Sync {
    fn ask(&self, method: &str, path: &str, body: &[u8], limit: Duration) -> Answer;
}

pub struct Inside(pub Arc<App>);

impl Ask for Inside {
    fn ask(&self, method: &str, path: &str, body: &[u8], limit: Duration) -> Answer {
        let Some(go) = self.0.link.ask()? else {
            return here(&self.0, method, path, body, limit);
        };
        go.set_write_timeout(Some(limit))?;
        http(
            go,
            |s, d| s.set_read_timeout(Some(d)),
            method,
            path,
            body,
            limit,
        )
    }
}

fn here(app: &App, method: &str, path: &str, body: &[u8], limit: Duration) -> Answer {
    let (handle, routes) = app.inside.wait(); // the screen starts before all routes are there
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1")
        .header("content-type", "application/json")
        .body(Body::from(body.to_vec()))
        .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
    let routes = TowerToHyperService::new(routes.clone());
    handle.block_on(async {
        let all = async {
            let Ok(answer) = routes.call(request).await;
            let status = answer.status().as_u16();
            let body = to_bytes(answer.into_body(), MOST).await;
            Ok((status, body.map_err(io::Error::other)?.to_vec()))
        };
        let late = |_| io::Error::from(ErrorKind::TimedOut);
        timeout(limit, all).await.map_err(late)?
    })
}

/// A program on this Push, by its port.
pub fn local(port: u16, method: &str, path: &str, body: &[u8], limit: Duration) -> Answer {
    let to = SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&to, limit.min(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(limit))?;
    let wait = |s: &TcpStream, d| s.set_read_timeout(Some(d));
    http(stream, wait, method, path, body, limit)
}

/// One request and its answer. HTTP/1.0: the answer ends with the connection, and never comes in chunks.
fn http<S: Read + Write>(
    mut stream: S,
    wait: impl Fn(&S, Duration) -> io::Result<()>,
    method: &str,
    path: &str,
    body: &[u8],
    limit: Duration,
) -> Answer {
    if path.bytes().any(|b| b <= b' ' || b >= 0x7f) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let end = Instant::now() + limit;
    let head = format!(
        "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(&[head.as_bytes(), body].concat())?;
    let mut all = Vec::new();
    let mut piece = [0; 8192];
    loop {
        if let Some(whole) = answer(&all, false)? {
            return Ok(whole);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        wait(&stream, left)?;
        match stream.read(&mut piece) {
            Ok(0) => return answer(&all, true)?.ok_or(ErrorKind::UnexpectedEof.into()),
            Ok(n) if all.len() + n <= MOST => all.extend(&piece[..n]),
            Ok(_) => return Err(io::Error::other("answer too long")),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Err(ErrorKind::TimedOut.into()),
            Err(e) => return Err(e),
        }
    }
}

/// None: not all is here. `ended`: no more comes.
fn answer(all: &[u8], ended: bool) -> io::Result<Option<(u16, Vec<u8>)>> {
    let Some(end) = all.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(None);
    };
    let bad = || io::Error::new(ErrorKind::InvalidData, "no HTTP answer");
    let head = String::from_utf8_lossy(&all[..end]);
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|l| l.split(' ').nth(1));
    let status = status.and_then(|s| s.parse().ok()).ok_or_else(bad)?;
    let length = lines.find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    let body = &all[end + 4..];
    Ok(match length {
        Some(n) => body.get(..n).map(|b| (status, b.to_vec())),
        None => ended.then(|| (status, body.to_vec())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let all = b"HTTP/1.0 409 Conflict\r\nContent-Length: 2\r\n\r\nno";
        for cut in 0..all.len() {
            assert_eq!(answer(&all[..cut], false).unwrap(), None);
            assert_eq!(answer(&all[..cut], true).unwrap(), None);
        }
        assert_eq!(answer(all, false).unwrap(), Some((409, b"no".to_vec())));
        let open = b"HTTP/1.0 200 OK\r\n\r\nyes";
        assert_eq!(answer(open, false).unwrap(), None);
        assert_eq!(answer(open, true).unwrap(), Some((200, b"yes".to_vec())));
        assert!(answer(b"made up\r\n\r\n", true).is_err());
    }
}
