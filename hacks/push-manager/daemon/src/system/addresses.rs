//! IPv4 addresses of this computer, from the kernel over netlink: std cannot say them. Order and
//! choice as Go's net.Interfaces.

use rustix::io::Errno;
use rustix::net::sockopt::{Timeout, set_socket_timeout};
use rustix::net::{
    AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType, recv, send, socket_with,
};
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::OwnedFd;
use std::time::Duration;

// linux/netlink.h, rtnetlink.h, if_link.h, if_addr.h, if.h
const DONE: u16 = 3;
const ERROR: u16 = 2;
const GET_LINKS: u16 = 18;
const LINK: u16 = 16;
const GET_ADDRESSES: u16 = 22;
const ADDRESS: u16 = 20;
const REQUEST_ALL: u16 = 0x301;
const LINK_NAME: u16 = 3;
const ADDRESS_OF_PEER: u16 = 1; // ours too, if there is no peer
const ADDRESS_LOCAL: u16 = 2;
const UP: u32 = 1;
const LOOPBACK: u32 = 8;

/// "eth0: 192.0.2.7", without loopback and without what is off.
pub fn all() -> io::Result<Vec<String>> {
    let socket = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        None,
    )?;
    set_socket_timeout(&socket, Timeout::Recv, Some(Duration::from_secs(1)))?;
    let mut links = Vec::new(); // number, name
    ask(&socket, GET_LINKS, AddressFamily::UNSPEC, |kind, m| {
        // family u8, u8, type u16, number u32, flags u32, u32
        if let (LINK, Some(number), Some(flags)) = (kind, u32_at(m, 4), u32_at(m, 8))
            && flags & UP != 0
            && flags & LOOPBACK == 0
            && let Some(name) = field(m.get(16..).unwrap_or_default(), LINK_NAME)
        {
            let name = name.strip_suffix(b"\0").unwrap_or(name);
            links.push((number, super::text(name)));
        }
    })?;
    let mut addresses = Vec::new(); // number of link, address
    ask(&socket, GET_ADDRESSES, AddressFamily::INET, |kind, m| {
        // family u8, u8, u8, u8, number u32
        let fields = m.get(8..).unwrap_or_default();
        let ip = field(fields, ADDRESS_LOCAL).or_else(|| field(fields, ADDRESS_OF_PEER));
        if let (ADDRESS, Some(number), Some(ip)) = (kind, u32_at(m, 4), ip)
            && let Ok(ip) = <[u8; 4]>::try_from(ip)
        {
            addresses.push((number, Ipv4Addr::from(ip)));
        }
    })?;
    let mut all = Vec::new();
    for (number, name) in links {
        let of_link = addresses
            .iter()
            .filter(|(n, ip)| *n == number && !ip.is_loopback());
        all.extend(of_link.map(|(_, ip)| format!("{name}: {ip}")));
    }
    Ok(all)
}

/// Each message of the answer: type, and what is behind the header.
fn ask(
    socket: &OwnedFd,
    what: u16,
    family: AddressFamily,
    mut take: impl FnMut(u16, &[u8]),
) -> io::Result<()> {
    // length u32, type u16, flags u16, number u32, port u32. then the family
    let mut request = [0; 17];
    request[0] = 17;
    request[4..6].copy_from_slice(&what.to_ne_bytes());
    request[6..8].copy_from_slice(&REQUEST_ALL.to_ne_bytes());
    request[16] = family.as_raw() as u8;
    send(socket, &request, SendFlags::empty())?;
    let mut space = vec![0; 32 << 10]; // the kernel sends no more at once
    loop {
        let n = match recv(socket, &mut space[..], RecvFlags::empty()) {
            Err(Errno::INTR) => continue,
            n => n?.0,
        };
        let mut rest = &space[..n];
        while let (Some(length), Some(kind)) = (u32_at(rest, 0), u16_at(rest, 4)) {
            let bad = || io::Error::other("netlink: bad answer");
            let message = rest.get(16..length as usize).ok_or_else(bad)?;
            match kind {
                DONE => return Ok(()),
                ERROR => return Err(bad()),
                _ => take(kind, message),
            }
            rest = rest
                .get((length as usize).next_multiple_of(4)..)
                .unwrap_or_default();
        }
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

/// First field of this type: length u16, type u16, value.
fn field(mut rest: &[u8], what: u16) -> Option<&[u8]> {
    loop {
        let (length, kind) = (u16_at(rest, 0)? as usize, u16_at(rest, 2)?);
        let value = rest.get(4..length)?;
        if kind == what {
            return Some(value);
        }
        rest = rest.get(length.next_multiple_of(4)..)?;
    }
}

fn u16_at(from: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(from.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(from: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(from.get(at..at + 4)?.try_into().ok()?))
}
