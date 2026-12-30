//! Sends lights and notes. Each event names its port, so a subscription is only for a device that no other program
//! uses: see [`Out::connect`].

use crate::event::{SIZE, VAR_LEN};
use crate::kernel::{Client, Kernel, MIDI_APP, READ, SUBS_READ};
use crate::{Addr, Settled, kind, sys};
use rustix::io::Errno;
use std::io;

/// Deliver now, not through a queue.
const DIRECT: u8 = 253;

/// A port that sends. Threads can share it: one event is one write.
pub struct Out<K: Kernel = sys::Linux>(Client<K>);

impl Out {
    /// `port`: its name, as others see it.
    pub fn open(s: &Settled, port: &str) -> io::Result<Self> {
        open_on(sys::Linux::new(s), port)
    }
}

/// [`Out::open`] for tests.
pub fn open_on<K: Kernel>(kernel: K, port: &str) -> io::Result<Out<K>> {
    let mut client = Client::open(kernel)?;
    client.create_port(port, READ | SUBS_READ, MIDI_APP)?;
    Ok(Out(client))
}

/// Sends from a port made by hand.
pub fn out_from<K: Kernel>(client: Client<K>) -> Out<K> {
    Out(client)
}

impl<K: Kernel> Out<K> {
    /// For a device: the kernel opens its output only while some program is subscribed to it, else all we send is
    /// ENODEV. On the Live Port of the Push 3 the Push app is, on that of a Push 2 nobody. Again after each plug.
    pub fn connect(&self, to: Addr) -> io::Result<()> {
        match self.0.subscribe_to(to) {
            Err(e) if Errno::from_io_error(&e) == Some(Errno::BUSY) => Ok(()), // we are
            r => r,
        }
    }

    /// Controller. `ch` from 0, `cc` and `value` 0 to 127.
    pub fn cc(&self, to: Addr, ch: u8, cc: u8, value: i32) -> io::Result<()> {
        let [a, b, c, d] = value.to_le_bytes();
        let data = [ch, 0, 0, 0, cc, 0, 0, 0, a, b, c, d];
        self.event(to, kind::CONTROLLER, &data)
    }

    /// Note on. Velocity 0: off.
    pub fn note(&self, to: Addr, ch: u8, note: u8, velocity: u8) -> io::Result<()> {
        let data = [ch, note, velocity, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        self.event(to, kind::NOTE_ON, &data)
    }

    /// `bytes` with F0 and F7.
    pub fn sysex(&self, to: Addr, bytes: &[u8]) -> io::Result<()> {
        let len = u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let mut data = [0; 12];
        let [a, b, c, d, ..] = &mut data;
        [*a, *b, *c, *d] = len.to_le_bytes();
        // no filling behind: only a read has it
        let event = [&self.head(to, kind::SYSEX, VAR_LEN, &data), bytes].concat();
        self.0.write(&event)
    }

    /// Any event without bytes behind it, as it came in.
    pub fn event(&self, to: Addr, kind: u8, data: &[u8; 12]) -> io::Result<()> {
        self.0.write(&self.head(to, kind, 0, data))
    }

    #[rustfmt::skip]
    fn head(&self, to: Addr, kind: u8, flags: u8, data: &[u8; 12]) -> [u8; SIZE] {
        let me = self.0.addr();
        let [a, b, c, d, e, f, g, h, i, j, k, l] = *data;
        [
            kind, flags, 0, DIRECT,
            0, 0, 0, 0, 0, 0, 0, 0, // time: not used
            me.client, me.port, to.client, to.port,
            a, b, c, d, e, f, g, h, i, j, k, l,
        ]
    }
}
