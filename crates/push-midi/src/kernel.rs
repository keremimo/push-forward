//! One connection to the sequencer: which bytes go to the kernel, and how its answers are read.
//! [`Kernel`] is the kernel itself (sys.rs) or, in tests, a stand-in.

pub use crate::listen::{listen_all_on, listen_on};
pub use crate::out::{open_on, out_from};
pub use crate::settle::settle_time;
use crate::{Addr, Settled, Stop, sys};
use rustix::io::Errno;
use std::io;
use std::time::Duration;

const DEVICE: &str = "/dev/snd/seq";

// who may do what with our port
pub const READ: u32 = 0x01;
pub const WRITE: u32 = 0x02;
pub const SUBS_READ: u32 = 0x20;
pub const SUBS_WRITE: u32 = 0x40;
/// Type of port: MIDI, made by a program.
pub const MIDI_APP: u32 = 1 << 1 | 1 << 20;

/// `ioctl` calls: number and size of what they read or write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    ClientId,
    GetClientInfo,
    SetClientInfo,
    CreatePort,
    SubscribePort,
    /// Not of the sequencer: an input device (/dev/input/event*) is ours alone from now on, until
    /// its file is closed (EVIOCGRAB). The kernel only looks if the pointer is there.
    Hold,
}

impl Request {
    /// Direction, size, 'S', number.
    pub const fn number(self) -> u32 {
        match self {
            Self::ClientId => 0x8004_5301,
            Self::GetClientInfo => 0xC0BC_5310,
            Self::SetClientInfo => 0x40BC_5311,
            Self::CreatePort => 0xC0A8_5320,
            Self::SubscribePort => 0x4050_5330,
            Self::Hold => 0x4004_4590,
        }
    }
    pub const fn size(self) -> usize {
        (self.number() >> 16 & 0x3FFF) as usize
    }
}

/// Why a wait is over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Woken {
    Stop,
    Data,
    /// Or a signal: look at the clock.
    Time,
}

pub trait Kernel: Clone {
    /// Closed when dropped.
    type File;
    fn open(&self, path: &str) -> io::Result<Self::File>;
    /// `bytes`: at least [`Request::size`], else an error.
    fn ioctl(&self, file: &Self::File, request: Request, bytes: &mut [u8]) -> io::Result<()>;
    /// From now on a read of an empty queue gives EAGAIN and does not wait.
    fn no_block(&self, file: &Self::File) -> io::Result<()>;
    fn read(&self, file: &Self::File, buf: &mut [u8]) -> io::Result<usize>;
    fn write(&self, file: &Self::File, bytes: &[u8]) -> io::Result<()>;
    fn wait(&self, file: Option<&Self::File>, stop: &Stop, time: Duration) -> Woken;
    /// /proc/asound/seq/clients. Empty if it cannot be read.
    fn list(&self) -> String;
    /// /proc/bus/input/devices. Empty if it cannot be read: then there is no mouse.
    fn inputs(&self) -> String {
        String::new()
    }
    /// Since some moment.
    fn now(&self) -> Duration;
    /// One line. Tests keep it.
    fn log(&self, text: &str) {
        crate::log(text);
    }
}

impl Settled {
    /// The real one. Only from here: so nobody opens /dev/snd too early.
    pub fn kernel(&self) -> impl Kernel<File: Send + Sync> + Send + Sync + use<> {
        sys::Linux::new(self)
    }
}

/// Reads grow it when a SysEx does not fit.
pub struct Buffer(Vec<u8>);

impl Buffer {
    /// All that can wait with the kernel's normal 200 cells fits.
    const START: usize = 8192;
    /// More than the 2000 cells that a program can ask for at most.
    const MAX: usize = 65536;

    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(vec![0; Self::START])
    }
}

/// What one read gave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Read<'b> {
    Bytes(&'b [u8]),
    /// Events were lost: all that waited, and at least one that found no room.
    Overrun,
    /// Nothing waits, or an event that does not fit: then the next wait says `Data`.
    Empty,
    /// Interrupted, or the buffer has grown: read again.
    Again,
}

/// Open file with one port. Closed when dropped.
pub struct Client<K: Kernel> {
    kernel: K,
    file: K::File,
    addr: Addr,
}

impl<K: Kernel> Client<K> {
    /// No port yet.
    pub fn open(kernel: K) -> io::Result<Self> {
        let file = kernel.open(DEVICE)?;
        let mut id = [0; Request::ClientId.size()];
        kernel.ioctl(&file, Request::ClientId, &mut id)?;
        let [client, ..] = id;
        let addr = Addr { client, port: 0 };
        Ok(Self { kernel, file, addr })
    }

    pub fn addr(&self) -> Addr {
        self.addr
    }

    /// Name of the program in lists, else "Client-129". Live shows the port's name. Cut at 63 bytes.
    pub fn set_name(&self, name: &str) -> io::Result<()> {
        let mut info = [0; Request::GetClientInfo.size()];
        put(&mut info, 0, &u32::from(self.addr.client).to_le_bytes());
        self.kernel
            .ioctl(&self.file, Request::GetClientInfo, &mut info)?;
        put(&mut info, 8, &[0; 64]);
        put(&mut info, 8, cut(name.as_bytes(), 63));
        self.kernel
            .ioctl(&self.file, Request::SetClientInfo, &mut info)
    }

    /// Names have room for 63 bytes. A longer one runs into the fields behind it, as in Go.
    pub fn create_port(&mut self, name: &str, caps: u32, kind: u32) -> io::Result<()> {
        let mut info = [0; Request::CreatePort.size()];
        let [client, ..] = &mut info;
        *client = self.addr.client;
        put(&mut info, 2, name.as_bytes());
        put(&mut info, 68, &caps.to_le_bytes());
        put(&mut info, 72, &kind.to_le_bytes());
        self.kernel
            .ioctl(&self.file, Request::CreatePort, &mut info)?;
        let [_, port, ..] = info;
        self.addr.port = port;
        Ok(())
    }

    /// Our port gets what `from` sends.
    pub fn subscribe(&self, from: Addr) -> io::Result<()> {
        self.link(from, self.addr)
    }

    /// `to` gets what our port sends without a name on it.
    pub fn subscribe_to(&self, to: Addr) -> io::Result<()> {
        self.link(self.addr, to)
    }

    fn link(&self, from: Addr, to: Addr) -> io::Result<()> {
        let mut sub = [0; Request::SubscribePort.size()];
        put(&mut sub, 0, &[from.client, from.port, to.client, to.port]);
        self.kernel
            .ioctl(&self.file, Request::SubscribePort, &mut sub)
    }

    pub fn wait(&self, stop: &Stop, time: Duration) -> Woken {
        self.kernel.wait(Some(&self.file), stop, time)
    }

    /// Reads never wait from now on.
    pub fn no_block(&self) -> io::Result<()> {
        self.kernel.no_block(&self.file)
    }

    /// One read. `waits`: right after [`Woken::Data`], so the queue is not empty. EAGAIN has two
    /// meanings, only this tells them apart: then an event does not fit, else nothing is there.
    pub fn read<'b>(&self, buf: &'b mut Buffer, waits: bool) -> io::Result<Read<'b>> {
        match self.kernel.read(&self.file, &mut buf.0) {
            Ok(n) => Ok(Read::Bytes(buf.0.get(..n).unwrap_or_default())),
            Err(e) => match Errno::from_io_error(&e) {
                Some(Errno::NOSPC) => Ok(Read::Overrun),
                Some(Errno::INTR) => Ok(Read::Again),
                Some(Errno::AGAIN) if !waits => Ok(Read::Empty),
                // the SysEx stays in front: each read with this buffer says so
                Some(Errno::AGAIN) if buf.0.len() < Buffer::MAX => {
                    buf.0.resize(buf.0.len() * 2, 0);
                    Ok(Read::Again)
                }
                _ => Err(e),
            },
        }
    }

    /// `event`: 28 bytes, and the bytes behind them.
    pub fn write(&self, event: &[u8]) -> io::Result<()> {
        self.kernel.write(&self.file, event)
    }
}

fn cut(bytes: &[u8], len: usize) -> &[u8] {
    bytes.get(..len).unwrap_or(bytes)
}

/// Copies what fits.
fn put(into: &mut [u8], at: usize, bytes: &[u8]) {
    let room = into.get_mut(at..).unwrap_or_default();
    room.iter_mut().zip(bytes).for_each(|(to, b)| *to = *b);
}
