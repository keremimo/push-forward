//! One loop for all listeners. It finds the port, stays connected when Push3 restarts or the port
//! gets another number, and ends when it is told.

use crate::kernel::{Buffer, Client, Kernel, MIDI_APP, Read, SUBS_WRITE, WRITE, Woken};
use crate::{Addr, Caps, Event, Settled, Stop, events, find, parse_ports, subscribed, sys};
use rustix::io::Errno;
use std::io;
use std::time::Duration;

/// Between two looks at the list, and before a new try.
const PAUSE: Duration = Duration::from_secs(5);

/// How others see us.
#[derive(Clone, Copy, Debug)]
pub struct Names {
    /// The program. `None`: "Client-" and its number.
    pub client: Option<&'static str>,
    pub port: &'static str,
}

/// Whom to listen to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Part of the port's name. `or`: used when the name is not there, until it was found once;
    /// then the last known address.
    Named {
        name: &'static str,
        or: Option<Addr>,
    },
    /// A port that the user chose.
    Fixed(Addr),
}

impl Source {
    fn find(&self, list: &str) -> Option<Addr> {
        let ports = parse_ports(list);
        match self {
            Self::Named { name, .. } => {
                let caps = Caps {
                    read: true,
                    write: false,
                };
                find(&ports, name, caps).map(|p| p.addr)
            }
            Self::Fixed(a) => ports.iter().any(|p| p.addr == *a).then_some(*a),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Got<'a> {
    /// Connected, connected again, or events were lost: forget what you knew of the other side, also
    /// buttons held.
    Connected {
        from: Addr,
    },
    Event(Event<'a>),
    /// No connection any more. `Connected` comes when there is one again.
    Lost,
}

/// Listens until `stop.stop()`. Runs in its own thread; `on` must not wait long: the kernel keeps
/// 200 events, then it drops all.
pub fn listen(s: &Settled, me: Names, source: Source, stop: &Stop, on: impl FnMut(Got<'_>)) {
    listen_on(&sys::Linux::new(s), me, source, stop, on);
}

/// [`listen`] for tests.
pub fn listen_on<K: Kernel>(
    kernel: &K,
    me: Names,
    source: Source,
    stop: &Stop,
    mut on: impl FnMut(Got<'_>),
) {
    let mut known = match source {
        Source::Named { or, .. } => or,
        Source::Fixed(a) => Some(a),
    };
    again(kernel, me, stop, |kept| {
        connection(kernel, me, source, &mut known, stop, kept, &mut on)
    });
}

/// Listens to each port that others can read and whose name `wanted` likes, for example all that end in " Harmony". A new
/// one is found within 5 s. Our port is there all the time, so anyone can also send to it directly: `from` says who.
///
/// `Connected` comes for each of them, also again after lost events. That one of them is gone is not said. `Lost`: our
/// own connection is, and with it all of theirs. Runs in its own thread, as [`listen`].
pub fn listen_all(
    s: &Settled,
    me: Names,
    wanted: impl Fn(&str) -> bool,
    stop: &Stop,
    on: impl FnMut(Got<'_>),
) {
    listen_all_on(&sys::Linux::new(s), me, wanted, stop, on);
}

/// [`listen_all`] for tests.
pub fn listen_all_on<K: Kernel>(
    kernel: &K,
    me: Names,
    wanted: impl Fn(&str) -> bool,
    stop: &Stop,
    mut on: impl FnMut(Got<'_>),
) {
    again(kernel, me, stop, |kept| {
        all(kernel, me, &wanted, stop, kept, &mut on)
    });
}

/// Until `stop.stop()`: connects, and 5 s after it failed once more.
fn again<K: Kernel>(kernel: &K, me: Names, stop: &Stop, mut connect: impl FnMut(&mut Kept) -> End) {
    let mut kept = Kept::default();
    let mut said = String::new();
    loop {
        let why = match connect(&mut kept) {
            End::Stopped => return,
            End::Moved => continue, // at most each 5 s
            End::Failed(why) => why,
            End::Broken(why) => {
                said.clear();
                why
            }
        };
        if why != said {
            kernel.log(&format!("{}: {why}. New try each 5 s", me.port));
            said = why; // the same again: no new line
        }
        let end = kernel.now().saturating_add(PAUSE);
        loop {
            let left = end.saturating_sub(kernel.now());
            if left.is_zero() {
                break;
            }
            if kernel.wait(None, stop, left) == Woken::Stop {
                return;
            }
        }
    }
}

/// Stays when the connection is a new one.
struct Kept {
    buf: Buffer,
    /// Not in the log yet.
    losses: u64,
    /// No line about them before.
    quiet: Duration,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            buf: Buffer::new(),
            losses: 0,
            quiet: Duration::ZERO,
        }
    }
}

impl Kept {
    /// At most each 5 s: a flood must not fill the log.
    fn say_losses<K: Kernel>(&mut self, kernel: &K, me: Names) {
        let now = kernel.now();
        if self.losses == 0 || now < self.quiet {
            return;
        }
        kernel.log(&format!(
            "{}: too many events, some are lost. Times since the last line: {}",
            me.port, self.losses
        ));
        self.losses = 0;
        self.quiet = now.saturating_add(PAUSE);
    }
}

enum End {
    Stopped,
    /// Look for the port again at once.
    Moved,
    /// Never connected.
    Failed(String),
    /// Was connected.
    Broken(String),
}

fn connection<K: Kernel>(
    kernel: &K,
    me: Names,
    source: Source,
    known: &mut Option<Addr>,
    stop: &Stop,
    kept: &mut Kept,
    on: &mut impl FnMut(Got<'_>),
) -> End {
    let found = source.find(&kernel.list());
    let Some(from) = found.or(*known) else {
        return End::Failed("port not there".into());
    };
    if known.is_some() {
        *known = Some(from);
    }
    let client = match port(kernel, me).and_then(|c| c.subscribe(from).map(|()| c)) {
        Ok(c) => c,
        Err(e) => return End::Failed(format!("{}:{}: {e}", from.client, from.port)),
    };
    kernel.log(&format!("{}: hears {}:{}", me.port, from.client, from.port));
    on(Got::Connected { from });
    let mut link = Link {
        from,
        to: client.addr(),
        listed: found.is_some(),
        misses: 0,
    };
    let mut check = kernel.now().saturating_add(PAUSE);
    // Look into the queue without a word from poll: it does not see that events were lost, only a
    // read does. After each read that gave something, and each 5 s.
    let mut look = false;
    let end = loop {
        let left = check.saturating_sub(kernel.now());
        if left.is_zero() {
            check = kernel.now().saturating_add(PAUSE);
            look = true;
            kept.say_losses(kernel, me);
            match link.next(&kernel.list(), source) {
                Next::Stay => {}
                Next::Again => match client.subscribe(from) {
                    Err(e) if Errno::from_io_error(&e) != Some(Errno::BUSY) => {
                        kernel.log(&format!("{}: subscribe again: {e}. Starts over", me.port));
                        break End::Moved;
                    }
                    _ => on(Got::Connected { from }),
                },
                Next::Over => break End::Moved,
            }
            continue;
        }
        let woken = client.wait(stop, if look { Duration::ZERO } else { left });
        match woken {
            Woken::Stop => return End::Stopped,
            Woken::Time if !look => continue,
            Woken::Time | Woken::Data => {}
        }
        look = true;
        match client.read(&mut kept.buf, woken == Woken::Data) {
            Ok(Read::Bytes(bytes)) => events(bytes).for_each(|e| on(Got::Event(e))),
            Ok(Read::Overrun) => {
                kept.losses += 1;
                kept.say_losses(kernel, me);
                on(Got::Connected { from });
            }
            Ok(Read::Empty) => look = false,
            Ok(Read::Again) => {}
            Err(e) => break End::Broken(e.to_string()),
        }
    };
    drop(client);
    on(Got::Lost);
    end
}

/// All of `wanted`, over one port.
fn all<K: Kernel>(
    kernel: &K,
    me: Names,
    wanted: &impl Fn(&str) -> bool,
    stop: &Stop,
    kept: &mut Kept,
    on: &mut impl FnMut(Got<'_>),
) -> End {
    let client = match port(kernel, me) {
        Ok(c) => c,
        Err(e) => return End::Failed(e.to_string()),
    };
    let mut from: Vec<Sends> = Vec::new();
    let mut no = Vec::new(); // refused, and in the log
    let mut check = kernel.now();
    let mut look = false; // as in `connection`
    let end = loop {
        let left = check.saturating_sub(kernel.now());
        if left.is_zero() {
            check = kernel.now().saturating_add(PAUSE);
            look = true;
            kept.say_losses(kernel, me);
            join(kernel, me, wanted, &client, &mut from, &mut no, on);
            continue;
        }
        let woken = client.wait(stop, if look { Duration::ZERO } else { left });
        match woken {
            Woken::Stop => return End::Stopped,
            Woken::Time if !look => continue,
            Woken::Time | Woken::Data => {}
        }
        look = true;
        match client.read(&mut kept.buf, woken == Woken::Data) {
            Ok(Read::Bytes(bytes)) => events(bytes).for_each(|e| on(Got::Event(e))),
            Ok(Read::Overrun) => {
                kept.losses += 1;
                kept.say_losses(kernel, me);
                from.iter()
                    .for_each(|s| on(Got::Connected { from: s.from }));
            }
            Ok(Read::Empty) => look = false,
            Ok(Read::Again) => {}
            Err(e) => break End::Broken(e.to_string()),
        }
    };
    drop(client);
    on(Got::Lost);
    end
}

/// One that sends to us.
struct Sends {
    from: Addr,
    /// So many lists in a row did not have it.
    misses: u32,
}

/// The look at the list each 5 s: subscribes to those that do not send to us yet.
fn join<K: Kernel>(
    kernel: &K,
    me: Names,
    wanted: &impl Fn(&str) -> bool,
    client: &Client<K>,
    all: &mut Vec<Sends>,
    no: &mut Vec<Addr>,
    on: &mut impl FnMut(Got<'_>),
) {
    let list = kernel.list();
    let there: Vec<_> = parse_ports(&list)
        .into_iter()
        .filter(|p| p.caps.read && p.addr != client.addr() && wanted(&p.name))
        .map(|p| p.addr)
        .collect();
    // twice in a row: the list can be cut while another program goes away
    all.retain_mut(|s| {
        s.misses = if there.contains(&s.from) {
            0
        } else {
            s.misses + 1
        };
        s.misses < 2
    });
    no.retain(|a| there.contains(a));
    for at in there {
        let known = all.iter().any(|s| s.from == at);
        let new = if subscribed(&list, at, client.addr()) {
            !known // another program has connected it to us
        } else {
            match client.subscribe(at) {
                Ok(()) => true,
                // it is connected, the list only did not show it
                Err(e) if Errno::from_io_error(&e) == Some(Errno::BUSY) => !known,
                Err(e) => {
                    if !no.contains(&at) {
                        kernel.log(&format!("{}: {}:{}: {e}", me.port, at.client, at.port));
                        no.push(at);
                    }
                    false
                }
            }
        };
        if new {
            kernel.log(&format!("{}: hears {}:{}", me.port, at.client, at.port));
            no.retain(|a| *a != at);
            if !known {
                all.push(Sends {
                    from: at,
                    misses: 0,
                });
            }
            on(Got::Connected { from: at });
        }
    }
}

/// A file with our port. Nobody sends to it yet.
fn port<K: Kernel>(kernel: &K, me: Names) -> io::Result<Client<K>> {
    let mut client = Client::open(kernel.clone())?;
    client.no_block()?;
    if let Some(name) = me.client {
        let _ = client.set_name(name); // only for people who look
    }
    client.create_port(me.port, WRITE | SUBS_WRITE, MIDI_APP)?;
    Ok(client)
}

/// A connection, as the kernel's list should show it.
struct Link {
    from: Addr,
    to: Addr,
    /// The list had the port. If it never had: its absence says nothing.
    listed: bool,
    misses: u32,
}

#[derive(PartialEq, Debug)]
enum Next {
    Stay,
    /// Subscribe again.
    Again,
    /// Start over.
    Over,
}

impl Link {
    /// The look at the list each 5 s.
    fn next(&mut self, list: &str, source: Source) -> Next {
        let Some(now) = source.find(list) else {
            // twice in a row: the list can be cut while another program goes away
            self.misses += u32::from(self.listed);
            return if self.misses >= 2 {
                Next::Over
            } else {
                Next::Stay
            };
        };
        self.misses = 0;
        self.listed = true;
        if now != self.from {
            Next::Over
        } else if subscribed(list, self.from, self.to) {
            Next::Stay
        } else {
            // Push3 restarted and has its old number: the number proves nothing
            Next::Again
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUSH: Addr = Addr {
        client: 128,
        port: 0,
    };
    const NAMED: Source = Source::Named {
        name: "Internal Output",
        or: None,
    };

    fn list(client: u8, to: &str) -> String {
        format!("Client {client} : \"Push\"\n Port 0 : \"Ableton Internal Output\" (R-e-)\n{to}\n")
    }

    fn link() -> Link {
        Link {
            from: PUSH,
            to: Addr {
                client: 130,
                port: 0,
            },
            listed: true,
            misses: 0,
        }
    }

    #[test]
    fn what_next() {
        let here = list(128, "Connecting To: 16:0[r:0], 130:0");
        let mut l = link();
        for (what, text, want) in [
            ("connected", &here, Next::Stay),
            ("gone once", &String::new(), Next::Stay),
            ("back", &here, Next::Stay),
            ("gone once again", &String::new(), Next::Stay),
            ("gone twice", &String::new(), Next::Over),
        ] {
            assert_eq!(l.next(text, NAMED), want, "{what}");
        }
        let other = list(131, "Connecting To: 130:0");
        assert_eq!(link().next(&other, NAMED), Next::Over);
        // Push3 is back with its number: its new port has no connection to us
        assert_eq!(link().next(&list(128, ""), NAMED), Next::Again);
        let else_to = list(128, "Connecting To: 13:0, 130:1");
        assert_eq!(link().next(&else_to, NAMED), Next::Again);
    }

    #[test]
    fn port_that_was_never_listed() {
        let mut l = Link {
            listed: false,
            ..link()
        };
        for _ in 0..9 {
            assert_eq!(l.next("", NAMED), Next::Stay);
        }
        // once seen, its absence counts
        assert_eq!(l.next(&list(128, ""), NAMED), Next::Again);
        assert_eq!(l.next("", NAMED), Next::Stay);
        assert_eq!(l.next("", NAMED), Next::Over);
        assert_eq!(l.next(&list(131, ""), NAMED), Next::Over);
    }

    #[test]
    fn chosen_port() {
        let here = list(128, "Connecting To: 130:0");
        let source = Source::Fixed(PUSH);
        let mut l = link();
        assert_eq!(l.next(&here, source), Next::Stay);
        assert_eq!(l.next(&list(131, ""), source), Next::Stay);
        assert_eq!(l.next(&list(131, ""), source), Next::Over);
    }
}
