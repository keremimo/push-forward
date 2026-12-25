//! The Wi-Fi of the Push sleeps between packets, so a click needs half a second and more. While
//! somebody looks at a window or at one of our pages over Wi-Fi, its power saving is off, and on again
//! after that. If that cannot be switched, small packets to the viewer of a window keep it awake.

use crate::log;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{panic, thread};

const EVERY: Duration = Duration::from_millis(20);
/// A cable can come and go.
const LOOK: Duration = Duration::from_secs(5);
/// A page that is looked at asks every 20 s. After this time without one, nobody looks.
const STAY: Duration = Duration::from_secs(45);
/// "discard": nobody listens there.
const PORT: u16 = 9;
/// In plugin-window/, with the name of the device: we have switched its power saving off.
/// scripts/uninstall.sh reads it too.
const MARK: &str = "wifi-power-save";

/// Viewers for which it is off. An old one can end after the new one has begun.
static OFF: Mutex<usize> = Mutex::new(0);

/// Until when it stays off for our pages. None: no thread waits for that.
static PAGES: Mutex<Option<Instant>> = Mutex::new(None);

struct Off<'a> {
    home: &'a Path,
}

impl Off<'_> {
    /// None: it cannot be switched. Nothing to do when the user has it off.
    fn new<'a>(home: &'a Path, name: &str) -> Option<Off<'a>> {
        let mut count = OFF.lock().unwrap_or_else(PoisonError::into_inner);
        let state = iw(&[name, "get", "power_save"])?;
        if state.trim().ends_with("on") {
            // first the mark: we can be killed at any time
            let mark = home.join(MARK);
            fs::write(&mark, name).ok()?;
            fs::set_permissions(&mark, fs::Permissions::from_mode(0o644)).ok()?;
            if iw(&[name, "set", "power_save", "off"]).is_none() {
                let _ = fs::remove_file(&mark);
                return None;
            }
            log::line("Wi-Fi power saving off");
        }
        *count += 1;
        Some(Off { home })
    }
}

impl Drop for Off<'_> {
    fn drop(&mut self) {
        let mut count = OFF.lock().unwrap_or_else(PoisonError::into_inner);
        *count -= 1;
        if *count == 0 {
            repair(self.home);
        }
    }
}

/// We end, and the viewers' threads with us.
pub fn end(home: &Path) {
    let _one = OFF.lock().unwrap_or_else(PoisonError::into_inner);
    repair(home);
}

/// The mark is there: on again. Also at our start, after a crash.
pub fn repair(home: &Path) {
    let mark: PathBuf = home.join(MARK);
    let Ok(name) = fs::read_to_string(&mark) else {
        return;
    };
    if is_radio(&name) && iw(&[&name, "set", "power_save", "on"]).is_none() {
        log::line("Wi-Fi power saving is still off");
        return; // the next start tries again
    }
    let _ = fs::remove_file(&mark);
    log::line("Wi-Fi power saving on");
}

/// Its output, if it worked.
fn iw(args: &[&str]) -> Option<String> {
    let mut command = Command::new("iw");
    command.env("PATH", "/usr/sbin:/sbin:/usr/bin:/bin");
    let out = command.arg("dev").args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    out.status.success().then_some(text)
}

/// Somebody looks at one of our pages now. Does not wait.
pub fn page(home: &Path, to: IpAddr, from: IpAddr) {
    if !stay(&PAGES, Instant::now() + STAY) {
        return;
    }
    let home = home.to_owned();
    let begun = thread::Builder::new().name("page awake".into());
    let begun = begun.spawn(move || {
        let part = || {
            let name = radio(to, from)?;
            let _ = fs::create_dir(&home); // comes with the first window
            let _off = Off::new(&home, &name)?;
            while let Some(left) = left(&PAGES, Instant::now()) {
                thread::sleep(left);
            }
            Some(())
        };
        if !matches!(
            panic::catch_unwind(panic::AssertUnwindSafe(part)),
            Ok(Some(()))
        ) {
            forget(&PAGES); // a cable, or it cannot be switched: the next request looks again
        }
    });
    if begun.is_err() {
        forget(&PAGES);
    }
}

/// true: nobody waits yet, the caller must.
fn stay(until: &Mutex<Option<Instant>>, new: Instant) -> bool {
    let mut until = until.lock().unwrap_or_else(PoisonError::into_inner);
    until.replace(new).is_none()
}

/// None: over, and nobody waits any more.
fn left(until: &Mutex<Option<Instant>>, now: Instant) -> Option<Duration> {
    let mut until = until.lock().unwrap_or_else(PoisonError::into_inner);
    let left = until.and_then(|u| u.checked_duration_since(now));
    let left = left.filter(|left| !left.is_zero());
    if left.is_none() {
        *until = None;
    }
    left
}

fn forget(until: &Mutex<Option<Instant>>) {
    *until.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Until the other end of `ends` is dropped.
pub fn keep(home: &Path, page: &TcpStream, ends: &Receiver<()>) {
    let (Ok(mut to), Ok(from)) = (page.peer_addr(), page.local_addr()) else {
        return;
    };
    to.set_port(PORT);
    loop {
        let radio = radio(to.ip(), from.ip());
        let off = radio.as_deref().map(|name| Off::new(home, name));
        let ended = match &off {
            Some(None) => packets(to, from.ip(), ends),
            _ => ends.recv_timeout(LOOK) != Err(RecvTimeoutError::Timeout),
        };
        if ended {
            return;
        }
        if let Some(Some(_off)) = off {
            // switched. Now only the end counts
            let _ = ends.recv();
            return;
        }
    }
}

/// For the time of `LOOK`. true: the end.
fn packets(to: SocketAddr, from: IpAddr, ends: &Receiver<()>) -> bool {
    let any: IpAddr = match from {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0)).and_then(|s| s.set_nonblocking(true).map(|()| s));
    for _ in 0..LOOK.as_millis() / EVERY.as_millis() {
        if ends.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout) {
            return true;
        }
        if let Ok(socket) = &socket {
            let _ = socket.send_to(&[0], to); // "nobody listens" comes back as an error
        }
    }
    false
}

fn is_radio(name: &str) -> bool {
    let number = name.strip_prefix("wlan");
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The Wi-Fi device to the viewer. None: it is reached over a cable.
fn radio(to: IpAddr, from: IpAddr) -> Option<String> {
    let read = |path| fs::read_to_string(path).unwrap_or_default();
    let name = match (to.to_canonical(), from.to_canonical()) {
        (IpAddr::V4(to), _) => way(&read("/proc/net/route"), to),
        (_, IpAddr::V6(from)) => owner(&read("/proc/net/if_inet6"), from),
        _ => None,
    };
    name.filter(|name| is_radio(name))
}

/// The network device to an address: the narrowest route, then the one with the lowest metric.
fn way(routes: &str, to: Ipv4Addr) -> Option<String> {
    let to = u32::from_ne_bytes(to.octets()); // the file has them as they are in memory
    let route = |line: &str| {
        let part: Vec<_> = line.split_whitespace().collect();
        let hex = |n: usize| u32::from_str_radix(part.get(n)?, 16).ok();
        let (net, flags, mask) = (hex(1)?, hex(3)?, hex(7)?);
        let metric: u32 = part.get(6)?.parse().ok()?;
        let good = flags & 1 != 0 && to & mask == net;
        good.then(|| ((mask.count_ones(), u32::MAX - metric), part[0].to_owned()))
    };
    let best = routes.lines().skip(1).filter_map(route).max();
    best.map(|(_, name)| name)
}

/// The network device that has this address.
fn owner(addresses: &str, from: Ipv6Addr) -> Option<String> {
    let from = format!("{:032x}", u128::from(from));
    let line = addresses.lines().find(|l| l.starts_with(&from))?;
    line.split_whitespace().last().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_waits_for_all_pages() {
        let (until, now) = (Mutex::new(None), Instant::now());
        let after = |seconds| now + Duration::from_secs(seconds);
        assert!(stay(&until, after(45)));
        assert!(!stay(&until, after(65)));
        assert_eq!(left(&until, after(45)), Some(Duration::from_secs(20)));
        assert_eq!(left(&until, after(65)), None);
        assert!(stay(&until, after(100)));
        forget(&until);
        assert_eq!(left(&until, now), None);
        assert!(stay(&until, after(45)));
    }

    #[test]
    fn finds_the_way() {
        let head = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n";
        let wlan = "wlan0 0002A8C0 00000000 0001 0 0 600 00FFFFFF 0 0 0\n";
        let rest = "wlan0 00000000 0102A8C0 0003 0 0 600 00000000 0 0 0\n";
        let cable = "eth0 0002A8C0 00000000 0001 0 0 100 00FFFFFF 0 0 0\n";
        let (near, far) = (Ipv4Addr::new(192, 168, 2, 7), Ipv4Addr::new(10, 0, 0, 1));
        let name = |lines: &[&str], to| way(&format!("{head}{}", lines.concat()), to);
        assert_eq!(name(&[wlan, rest], near).unwrap(), "wlan0");
        assert_eq!(name(&[rest, wlan, cable], near).unwrap(), "eth0");
        assert_eq!(name(&[rest, cable], far).unwrap(), "wlan0");
        assert_eq!(name(&[cable], far), None);
        let six = "fe800000000000000000000000000001 03 40 20 80    wlan0\n";
        assert_eq!(owner(six, "fe80::1".parse().unwrap()).unwrap(), "wlan0");
        assert_eq!(owner(six, "fe80::2".parse().unwrap()), None);
        assert!(is_radio("wlan0") && !is_radio("eth0") && !is_radio("wlan0; reboot"));
    }
}
