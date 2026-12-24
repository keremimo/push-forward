//! WebSocket (RFC 6455) between the page and Xvnc's Unix socket. Only binary messages. What goes
//! through is never logged: it can be a password.

use super::pace::Touch;
use super::{Windows, awake, home, same};
use crate::link::Asks;
use crate::log;
use sha1::{Digest, Sha1};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::channel;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const MAGIC: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Of one frame from the page. It sends only keys, clicks and pasted text.
const MOST: u64 = 1 << 20;
/// Without a byte from the page we ask if it is there, and after three times it is gone.
const QUIET: Duration = Duration::from_secs(10);
const SEND: Duration = Duration::from_secs(20);

const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// The whole life of one connection. The answer to the request is ours too.
pub fn serve(all: &Windows, asks: &Asks, mut page: TcpStream) {
    let _ = page.set_nonblocking(false);
    let _ = page.set_write_timeout(Some(SEND));
    let _ = page.set_read_timeout(Some(QUIET));
    let _ = page.set_nodelay(true);
    let Some((number, screen, touch)) = admit(all, asks, &page) else {
        let refused = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = page.write_all(refused.as_bytes());
        return;
    };
    let hello = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
        accept(&asks.key)
    );
    if page.write_all(hello.as_bytes()).is_ok() {
        let _ = relay(&home(&all.owner.paths), &page, &screen, &touch);
    }
    let _ = page.shutdown(Shutdown::Both);
    let _ = screen.shutdown(Shutdown::Both);
    let peer = page.peer_addr().ok();
    all.with(number, |s| {
        // another page can have its place already
        if s.viewer.as_ref().and_then(|v| v.peer_addr().ok()) == peer || s.viewer.is_none() {
            s.viewer = None;
            s.alone = Some(Instant::now());
        }
    });
}

/// Another web site can open a WebSocket to us, the browser does not stop it. So: only from our own
/// page, and with a token that only a POST of our page gets.
fn is_own(asks: &Asks) -> bool {
    let from = asks
        .origin
        .strip_prefix("http://")
        .or(asks.origin.strip_prefix("https://"));
    !asks.host.is_empty() && from.is_some_and(|from| from.eq_ignore_ascii_case(&asks.host))
}

fn admit(all: &Windows, asks: &Asks, page: &TcpStream) -> Option<(u64, UnixStream, Touch)> {
    if !is_own(asks) {
        return None;
    }
    let mut all = all.all();
    let session = all.session.as_mut()?;
    let (token, until) = session.token.take()?; // once, also when it is wrong
    if !same(&token, &asks.token) || Instant::now() > until {
        return None;
    }
    let screen = UnixStream::connect(session.socket.as_ref()?).ok()?;
    // one viewer: the new one, as after a reload
    if let Some(old) = session.viewer.replace(page.try_clone().ok()?) {
        let _ = old.shutdown(Shutdown::Both);
    }
    session.alone = None;
    Some((session.number, screen, session.touch.clone()))
}

fn accept(key: &str) -> String {
    let hash = Sha1::digest(format!("{key}{MAGIC}"));
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in hash.chunks(3) {
        let n = (0..3).fold(0, |n, i| {
            n << 8 | u32::from(three.get(i).copied().unwrap_or(0))
        });
        for i in 0..4 {
            out.push(match i <= three.len() {
                true => char::from(letters[(n >> (18 - 6 * i) & 63) as usize]),
                false => '=',
            });
        }
    }
    out
}

fn relay(home: &Path, page: &TcpStream, screen: &UnixStream, touch: &Touch) -> io::Result<()> {
    let to_page = Mutex::new(page);
    let send = |kind: u8, data: &[u8]| {
        let mut to = to_page.lock().unwrap_or_else(PoisonError::into_inner);
        to.write_all(&head(kind, data.len()))?;
        to.write_all(data)
    };
    thread::scope(|scope| {
        let down = thread::Builder::new().spawn_scoped(scope, || {
            let mut piece = vec![0; 64 << 10];
            let mut from = screen;
            while let Ok(n @ 1..) = from.read(&mut piece) {
                if send(BINARY, &piece[..n]).is_err() {
                    break;
                }
            }
            let _ = page.shutdown(Shutdown::Both); // also ends the read below
        });
        let (ends, end) = channel::<()>();
        let radio = thread::Builder::new().name("window radio".into());
        let radio = radio.spawn_scoped(scope, move || awake::keep(home, page, &end));
        if let Err(e) = radio {
            log::line(&format!("window: {e}"));
        }
        let done = down.and_then(|_| up(page, screen, touch, send));
        let _ = screen.shutdown(Shutdown::Both);
        drop(ends);
        done
    })
}

fn head(kind: u8, size: usize) -> Vec<u8> {
    let mut head = vec![0x80 | kind];
    match size {
        0..126 => head.push(size as u8),
        126..0x10000 => {
            head.push(126);
            head.extend((size as u16).to_be_bytes());
        }
        _ => {
            head.push(127);
            head.extend((size as u64).to_be_bytes());
        }
    }
    head
}

/// What the page sends, until it goes.
fn up(
    page: &TcpStream,
    mut screen: &UnixStream,
    touch: &Touch,
    send: impl Fn(u8, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut from = Patient {
        page,
        ping: || send(PING, b""),
    };
    loop {
        let [first, second] = from.take()?;
        let size = match second & 127 {
            126 => u64::from(u16::from_be_bytes(from.take()?)),
            127 => u64::from_be_bytes(from.take()?),
            n => u64::from(n),
        };
        if second & 0x80 == 0 || size > MOST {
            return Err(ErrorKind::InvalidData.into()); // a browser always masks
        }
        let mask: [u8; 4] = from.take()?;
        let mut data = vec![0; size as usize];
        from.fill(&mut data)?;
        data.iter_mut()
            .zip(mask.iter().cycle())
            .for_each(|(b, m)| *b ^= m);
        match first & 15 {
            CLOSE => {
                let _ = send(CLOSE, &data);
                return Ok(());
            }
            PING => send(PONG, &data)?,
            PONG => {}
            // a cut message too: Xvnc sees only the bytes
            _ => {
                // key, mouse, key with its place: noVNC sends each in a frame of its own
                if matches!(data.first(), Some(4 | 5 | 255)) {
                    touch.now_touched();
                }
                screen.write_all(&data)?;
            }
        }
    }
}

/// Reads from a page that may be quiet, but must answer.
struct Patient<'a, F> {
    page: &'a TcpStream,
    ping: F,
}

impl<F: Fn() -> io::Result<()>> Patient<'_, F> {
    fn fill(&mut self, mut to: &mut [u8]) -> io::Result<()> {
        let mut quiet = 0;
        while !to.is_empty() {
            match self.page.read(to) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    to = &mut to[n..];
                    quiet = 0;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock && quiet < 3 => {
                    quiet += 1;
                    (self.ping)()?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn the_answer_is_the_one_of_the_rfc() {
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        assert_eq!(accept(key), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn only_our_own_page() {
        let asks = |origin: &str| Asks {
            host: "push.local:7701".into(),
            origin: origin.into(),
            key: String::new(),
            token: String::new(),
        };
        assert!(is_own(&asks("http://push.local:7701")));
        for other in [
            "",
            "null",
            "http://push.local",
            "http://push.local:7702",
            "http://evil",
        ] {
            assert!(!is_own(&asks(other)), "{other}");
        }
    }

    #[test]
    fn frames_go_both_ways() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut page = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let ours = listener.accept().unwrap().0;
        let (mut xvnc, screen) = UnixStream::pair().unwrap();
        let runs =
            thread::spawn(move || relay(Path::new("/nowhere"), &ours, &screen, &Touch::default()));
        // "Hello" masked, from the RFC, and one that is cut in two
        let hello = [
            0x82, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
        ];
        page.write_all(&hello).unwrap();
        let mut got = [0; 5];
        xvnc.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"Hello");
        for size in [3, 200, 40_000] {
            xvnc.write_all(&vec![7; size]).unwrap();
            let mut got = vec![0; head(BINARY, size).len() + size];
            page.read_exact(&mut got).unwrap();
            assert_eq!(got[..head(BINARY, size).len()], head(BINARY, size));
        }
        page.write_all(&[0x02, 0x05]).unwrap(); // without a mask
        assert_eq!(
            runs.join().unwrap().unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(xvnc.read(&mut got).unwrap(), 0);
    }
}
