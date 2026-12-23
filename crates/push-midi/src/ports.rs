//! The kernel's list of ports: /proc/asound/seq/clients. Reading it does not open /dev/snd.

use std::io;

/// Client and port.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Addr {
    pub client: u8,
    pub port: u8,
}

/// What others may do with a port.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Caps {
    pub read: bool,
    pub write: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Port {
    pub addr: Addr,
    pub client_name: String,
    pub name: String,
    pub caps: Caps,
}

/// Go's reader takes no longer line, and then finds no port at all.
const LONGEST_LINE: usize = 65536;

pub fn ports() -> io::Result<Vec<Port>> {
    read_list().map(|text| parse_ports(&text))
}

/// A name can be cut inside a letter: not an error.
pub(crate) fn read_list() -> io::Result<String> {
    let bytes = std::fs::read("/proc/asound/seq/clients")?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn parse_ports(text: &str) -> Vec<Port> {
    let mut ports = Vec::new();
    let mut client = None;
    for line in text.split('\n') {
        if line.len() >= LONGEST_LINE {
            return Vec::new();
        }
        let line = line.trim();
        // Client  16 : "Ableton Push 3" [Kernel]
        if let Some(rest) = line.strip_prefix("Client ") {
            if !line.starts_with("Client info") {
                client = numbered(rest).filter(|(id, _)| *id >= 0);
            }
            continue;
        }
        //   Port   0 : "Ableton Push 3 Live Port" (RWe-)
        let port = line.strip_prefix("Port ").and_then(numbered);
        let (Some((client, about)), Some((port, rest))) = (client, port) else {
            continue;
        };
        let caps = match (rest.rfind('('), rest.rfind(')')) {
            (Some(open), Some(close)) => rest.get(open..close),
            _ => None,
        };
        let Some(caps) = caps else { continue };
        ports.push(Port {
            addr: Addr {
                client: client as u8, // too large: cut, as in Go
                port: port as u8,
            },
            client_name: quoted(about).into(),
            name: quoted(rest).into(),
            caps: Caps {
                read: caps.contains('R'),
                write: caps.contains('W'),
            },
        });
    }
    ports
}

/// `16 : "Name"`: number, and all behind the first colon.
fn numbered(text: &str) -> Option<(i64, &str)> {
    let (number, rest) = text.split_once(':')?;
    Some((number.trim().parse().ok()?, rest))
}

/// First text in quotes. None: empty.
fn quoted(text: &str) -> &str {
    let inside = text.split_once('"').and_then(|(_, t)| t.split_once('"'));
    inside.map_or("", |(name, _)| name)
}

/// First port whose name contains `name` and that has at least these `caps`.
pub fn find<'a>(ports: &'a [Port], name: &str, caps: Caps) -> Option<&'a Port> {
    ports.iter().find(|p| {
        (p.caps.read || !caps.read) && (p.caps.write || !caps.write) && p.name.contains(name)
    })
}

/// Does `to` get what `from` sends, says the kernel's list. Subscribing again and EBUSY does not
/// tell: a program that restarted can have its old address back.
pub fn subscribed(text: &str, from: Addr, to: Addr) -> bool {
    let (mut client, mut port) = (-1, -1);
    let want = format!("{}:{}", to.client, to.port);
    for line in text.split('\n').map(str::trim) {
        if let Some(rest) = line.strip_prefix("Client ") {
            client = leading_number(rest).unwrap_or(client); // no number: the one before, as in Go
            port = -1;
        } else if let Some(rest) = line.strip_prefix("Port ") {
            port = leading_number(rest).unwrap_or(port);
        } else if let Some(all) = line.strip_prefix("Connecting To:") {
            // 128:0[r:0], 132:0
            let mut all = all.split(',').map(|a| a.trim().split('[').next());
            if (client, port) == (from.client.into(), from.port.into())
                && all.any(|a| a == Some(&want))
            {
                return true;
            }
        }
    }
    false
}

/// Go's `%d`: what stands behind the number does not matter.
fn leading_number(text: &str) -> Option<i64> {
    let text = text.trim_start();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    text.get(..text.len() - digits.len() + end)?.parse().ok()
}
