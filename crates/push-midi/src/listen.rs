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
    let mut kept = Kept::default();
    let mut said = String::new();
    loop {
        let why = match connection(kernel, me, source, &mut known, stop, &mut kept, &mut on) {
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
    let client = match connect(kernel, me, from) {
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

fn connect<K: Kernel>(kernel: &K, me: Names, from: Addr) -> io::Result<Client<K>> {
    let mut client = Client::open(kernel.clone())?;
    client.no_block()?;
    if let Some(name) = me.client {
        let _ = client.set_name(name); // only for people who look
    }
    client.create_port(me.port, WRITE | SUBS_WRITE, MIDI_APP)?;
    client.subscribe(from)?;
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
