//! The maker's page can send the browser to `http://localhost:PORT/...`, where the plugin waits for the
//! answer. But the browser is on the user's computer, and the plugin is here. So the user gives us that
//! address, and we ask the plugin ourselves. Never another program: only a port on which one of this window
//! listens right now, only on loopback, one GET, and no redirect. A Windows plugin that plays in Live is no
//! program of the window: for its window, the ports of Live's Wine server count (`live_mark` in wine.rs).

use super::pages::{MOST, strip};
use super::wine::is_marked;
use crate::query::unescaped;
use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream};
use std::time::{Duration, Instant};

/// Of the framework: Push Manager, the catalog, the Remote Script. No plugin has them, but be sure.
const OURS: std::ops::RangeInclusive<u16> = 7701..=7710;
/// Below are the ones of the system.
const LOWEST: u16 = 1024;
const CONNECT: Duration = Duration::from_secs(5);
/// For the whole answer of the plugin. We may hold it, see pace.rs.
const ANSWER: Duration = Duration::from_secs(15);
/// After its first word: it may keep the connection open.
const QUIET: Duration = Duration::from_secs(1);
/// We read no more of its answer. Nobody sees it.
const LONG: usize = 64 << 10;

/// Where a program of the window listens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Door {
    pub at: IpAddr,
    pub port: u16,
}

/// Lines of /proc/net/tcp and tcp6 that listen on loopback or on all addresses, with the number of the
/// socket.
fn listening(text: &str) -> Vec<(Door, u64)> {
    const LISTEN: &str = "0A";
    let line = |line: &str| {
        let words: Vec<_> = line.split_whitespace().collect();
        let (at, port) = words.get(1)?.split_once(':')?;
        if *words.get(3)? != LISTEN {
            return None;
        }
        let port = u16::from_str_radix(port, 16).ok()?;
        Some((
            Door {
                at: ours(at)?,
                port,
            },
            words.get(9)?.parse().ok()?,
        ))
    };
    text.lines().filter_map(line).collect()
}

/// The loopback address that leads to a listener on this one. None: it does not hear loopback.
fn ours(hex: &str) -> Option<IpAddr> {
    // each four bytes as a number of this processor
    let mut bytes = Vec::new();
    for i in (0..hex.len()).step_by(8) {
        let four = u32::from_str_radix(hex.get(i..i + 8)?, 16).ok()?;
        bytes.extend(four.to_ne_bytes());
    }
    let (v4, v6) = (Ipv4Addr::LOCALHOST, Ipv6Addr::LOCALHOST);
    let is_v4 = |at: Ipv4Addr| at == v4 || at.is_unspecified();
    if let Ok(four) = <[u8; 4]>::try_from(&*bytes) {
        return is_v4(four.into()).then_some(v4.into());
    }
    let at = Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?);
    match at.to_ipv4_mapped() {
        Some(mapped) => is_v4(mapped).then_some(v4.into()),
        None => (at == v6 || at.is_unspecified()).then_some(v6.into()),
    }
}

/// Of the programs that have `mark` in their environment. The sockets of a Windows plugin belong to its
/// Wine server alone. A window has one of its own, with the mark.
pub fn doors(mark: &[u8]) -> Vec<Door> {
    let mut sockets = HashSet::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let name = entry.file_name();
        let is_number = name.as_encoded_bytes().iter().all(u8::is_ascii_digit);
        if !is_number || !is_marked(&name, mark) {
            continue;
        }
        let files = fs::read_dir(entry.path().join("fd"));
        for file in files.into_iter().flatten().flatten() {
            let to = fs::read_link(file.path()).unwrap_or_default();
            let number = to.to_str().and_then(|to| to.strip_prefix("socket:["));
            let number = number.and_then(|n| n.strip_suffix(']')?.parse::<u64>().ok());
            sockets.extend(number);
        }
    }
    let mut all: Vec<Door> = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for (door, socket) in listening(&fs::read_to_string(table).unwrap_or_default()) {
            let new = all.iter().all(|d| d.port != door.port);
            if new && is_allowed(door.port) && sockets.contains(&socket) {
                all.push(door);
            }
        }
    }
    all
}

fn is_allowed(port: u16) -> bool {
    port >= LOWEST && !OURS.contains(&port)
}

/// Loopback, as a browser may write it, without the port.
const HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// Ports of loopback addresses in an address, also in its values: `redirect_uri=http%3A%2F%2F127.0.0.1%3A8080`.
fn named(address: &str) -> Vec<u16> {
    let mut all = Vec::new();
    let mut text = address.as_bytes().to_vec();
    // a value in a value is written so twice
    for _ in 0..3 {
        let now = String::from_utf8_lossy(&text).to_ascii_lowercase();
        for host in HOSTS {
            for (at, start) in now.match_indices(&format!("http://{host}:")) {
                let rest = &now[at + start.len()..];
                let end = rest.find(|c: char| !c.is_ascii_digit());
                all.extend(rest[..end.unwrap_or(rest.len())].parse::<u16>());
            }
        }
        match unescaped(&text, false) {
            Some(next) if next != text => text = next,
            _ => break,
        }
    }
    all
}

/// Where the plugin waits for the end of the page that it has opened: the one in its address, else the only
/// one.
pub fn waits(address: &str, doors: &[Door]) -> Option<Door> {
    let named = named(address);
    let open = |port: &u16| doors.iter().find(|door| door.port == *port).copied();
    match (&named[..], doors) {
        ([], [only]) => Some(*only),
        _ => named.iter().find_map(open),
    }
}

/// An address on loopback that the user has copied from the browser.
#[derive(Debug, PartialEq)]
pub struct Local {
    pub port: u16,
    /// With its port, for the plugin.
    host: String,
    /// What the browser asks for: without what is after #.
    path: String,
}

impl Local {
    /// Some browsers leave out the http:// when the user copies.
    pub fn read(text: &str) -> Option<Local> {
        let text = text.trim();
        let plain = text.bytes().all(|b| b.is_ascii_graphic() && b != b'\\');
        if !plain || text.len() > MOST {
            return None;
        }
        let rest = strip(text, "http://").unwrap_or(text);
        let rest = rest.split('#').next()?;
        let (site, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        let (name, port) = site.rsplit_once(':')?;
        if !HOSTS.iter().any(|host| host.eq_ignore_ascii_case(name)) {
            return None;
        }
        let digits = port.bytes().all(|b| b.is_ascii_digit());
        let slash = if path.starts_with('/') { "" } else { "/" };
        Some(Local {
            port: port.parse().ok().filter(|_| digits)?,
            host: site.into(),
            path: format!("{slash}{path}"),
        })
    }
}

/// What the plugin did with it.
#[derive(Debug, PartialEq)]
pub enum Heard {
    Took,
    /// It has it, and says nothing.
    Silent,
    /// Status.
    Refused(u16),
    /// It did not even take it.
    Away,
}

/// The one request. What it answers stays here.
pub fn give(door: Door, address: &Local) -> Heard {
    let Ok(mut plugin) = TcpStream::connect_timeout(&(door.at, door.port).into(), CONNECT) else {
        return Heard::Away;
    };
    let asks = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nAccept: text/html,*/*\r\nUser-Agent: Mozilla/5.0\r\nConnection: close\r\n\r\n",
        address.path, address.host
    );
    let _ = plugin.set_write_timeout(Some(CONNECT));
    if plugin.write_all(asks.as_bytes()).is_err() {
        return Heard::Away;
    }
    let (begun, mut said, mut piece) = (Instant::now(), Vec::new(), [0; 4096]);
    while said.len() < LONG {
        let left = ANSWER.saturating_sub(begun.elapsed());
        let wait = if said.is_empty() {
            left
        } else {
            left.min(QUIET)
        };
        if wait.is_zero() || plugin.set_read_timeout(Some(wait)).is_err() {
            break;
        }
        match plugin.read(&mut piece) {
            Ok(0) => break,
            Ok(n) => said.extend(&piece[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    match status(&said) {
        Some(200..400) => Heard::Took,
        Some(status) => Heard::Refused(status),
        None => Heard::Silent,
    }
}

/// "HTTP/1.1 200 OK"
fn status(said: &[u8]) -> Option<u16> {
    let line = said.split(|b| *b == b'\n').next()?;
    let line = str::from_utf8(line).ok()?.strip_prefix("HTTP/")?;
    line.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::process::{Command, Stdio};
    use std::thread;

    const V4: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
    const V6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);

    #[test]
    fn who_listens_on_loopback() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11 1 0 100 0 0 10 0
   1: 00000000:1F91 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12 1 0 100 0 0 10 0
   2: 0501A8C0:1F92 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 13 1 0 100 0 0 10 0
   3: 0100007F:1F93 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 14 1 0 100 0 0 10 0
   4: 00000000000000000000000001000000:1F94 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 15 1
   5: 00000000000000000000000000000000:1F95 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 16 1
   6: 0000000000000000FFFF00000100007F:1F96 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 17 1
   7: B80D0120000000000000000001000000:1F97 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 18 1
   8: bad";
        let door = |at, port, socket| (Door { at, port }, socket);
        let want = [
            door(V4, 8080, 11),
            door(V4, 8081, 12),
            door(V6, 8084, 15),
            door(V6, 8085, 16),
            door(V4, 8086, 17),
        ];
        assert_eq!(listening(table), want);
    }

    #[test]
    fn only_programs_of_the_window() {
        // the shell keeps our listener open as its input
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let start = |mark: &str| {
            let input = std::os::fd::OwnedFd::from(listener.try_clone().unwrap());
            let mut command = Command::new("sleep");
            command.arg("60").env("PUSH_TEST", mark);
            command.stdin(Stdio::from(input)).spawn().unwrap()
        };
        let mark = format!("PUSH_TEST=a{port}");
        let mut other = start(&format!("a{port}0"));
        thread::sleep(Duration::from_millis(200));
        assert_eq!(doors(mark.as_bytes()), []);
        let mut ours = start(&format!("a{port}"));
        thread::sleep(Duration::from_millis(200));
        assert_eq!(doors(mark.as_bytes()), [Door { at: V4, port }]);
        for child in [&mut other, &mut ours] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert_eq!(doors(mark.as_bytes()), []);
    }

    #[test]
    fn our_own_ports_are_closed() {
        for port in [22, 80, 1023, 7701, 7702, 7704, 7710] {
            assert!(!is_allowed(port), "{port}");
        }
        assert!(is_allowed(1024) && is_allowed(7711) && is_allowed(65535));
    }

    #[test]
    fn the_port_of_a_sign_in() {
        let door = |port| Door { at: V4, port };
        for (address, open, want) in [
            ("https://a.example/", &[][..], None),
            ("https://a.example/", &[5000], Some(5000)),
            ("https://a.example/", &[5000, 5001], None),
            (
                "https://a.example/?r=http://localhost:5001/x",
                &[5000, 5001],
                Some(5001),
            ),
            (
                "https://a.example/?r=http%3A%2F%2F127.0.0.1%3A5001",
                &[5000, 5001],
                Some(5001),
            ),
            (
                "https://a.example/?r=http%3a%2f%2f%5b::1%5d%3a5001%2f",
                &[5001],
                Some(5001),
            ),
            // it names another one: this one is for something else
            (
                "https://a.example/?r=http://localhost:5002/x",
                &[5000],
                None,
            ),
            ("http://localhost:5000/login", &[5000, 5001], Some(5000)),
            (
                "https://a.example/?r=http://localhost:99999/",
                &[5000],
                Some(5000),
            ),
            (
                "https://a.example/?r=http://localhost.b.example:5000/",
                &[5000, 5001],
                None,
            ),
        ] {
            let doors: Vec<_> = open.iter().copied().map(door).collect();
            let port = waits(address, &doors).map(|door| door.port);
            assert_eq!(port, want, "{address}");
        }
        let twice =
            "https://a.example/?next=%2Fgo%3Fr%3Dhttp%253A%252F%252Flocalhost%253A9001%252F";
        assert_eq!(named(twice), [9001]);
    }

    #[test]
    fn reads_only_addresses_of_this_computer() {
        let local = |port, host: &str, path: &str| {
            let (host, path) = (host.into(), path.into());
            Some(Local { port, host, path })
        };
        for (text, want) in [
            (
                " http://localhost:8080/cb?code=a%20b&s=1#x\n",
                local(8080, "localhost:8080", "/cb?code=a%20b&s=1"),
            ),
            ("HTTP://LocalHost:8080", local(8080, "LocalHost:8080", "/")),
            ("127.0.0.1:8080/cb", local(8080, "127.0.0.1:8080", "/cb")),
            (
                "http://[::1]:8080?code=1",
                local(8080, "[::1]:8080", "/?code=1"),
            ),
        ] {
            assert_eq!(Local::read(text), want, "{text}");
        }
        let long = format!("http://localhost:8080/{}", "a".repeat(MOST));
        for bad in [
            "",
            "http://localhost/cb",
            "http://localhost:/cb",
            "http://localhost:+80/cb",
            "http://localhost:99999/cb",
            "https://localhost:8080/cb",
            "ftp://localhost:8080/cb",
            "http://192.168.1.5:8080/cb",
            "http://0.0.0.0:8080/cb",
            "http://127.0.0.2:8080/cb",
            "http://127.1:8080/cb",
            "http://2130706433:8080/cb",
            "http://[::ffff:127.0.0.1]:8080/cb",
            "http://localhost.evil.example:8080/cb",
            "http://evil.example:8080/?http://localhost:8080/",
            "http://localhost:8080@evil.example:80/",
            "http://me@localhost:8080/cb",
            "http://evil.example\\@localhost:8080/cb",
            "http://localhost:8080/a\r\nHost: b",
            "http://localhost:8080/a b",
            &long,
        ] {
            assert_eq!(Local::read(bad), None, "{bad}");
        }
    }

    /// A plugin that says this to one request. Gives what it was asked.
    fn plugin(says: &'static str) -> (Door, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = thread::spawn(move || {
            let mut page = listener.accept().unwrap().0;
            let mut asked = [0; 1000];
            let size = page.read(&mut asked).unwrap();
            page.write_all(says.as_bytes()).unwrap();
            String::from_utf8_lossy(&asked[..size]).into_owned()
        });
        (Door { at: V4, port }, asked)
    }

    #[test]
    fn gives_it_to_the_plugin_once() {
        let address = |port| Local::read(&format!("http://localhost:{port}/cb?code=1#x")).unwrap();
        for (says, want) in [
            ("HTTP/1.1 200 OK\r\n\r\nThanks", Heard::Took),
            // not followed: there is only one `accept`
            (
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:7701/\r\n\r\n",
                Heard::Took,
            ),
            ("HTTP/1.0 404 Not Found\r\n\r\n", Heard::Refused(404)),
            ("", Heard::Silent),
            ("hello", Heard::Silent),
        ] {
            let (door, asked) = plugin(says);
            assert_eq!(give(door, &address(door.port)), want, "{says}");
            let asked = asked.join().unwrap();
            let start = format!(
                "GET /cb?code=1 HTTP/1.1\r\nHost: localhost:{}\r\n",
                door.port
            );
            assert!(asked.starts_with(&start), "{asked}");
        }
        let gone = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let door = Door { at: V4, port: gone };
        assert_eq!(give(door, &address(gone)), Heard::Away);
    }
}
