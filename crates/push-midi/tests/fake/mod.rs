//! Stands in for the kernel (rules in crates/compare/README.md): writes down each call
//! as the recordings have it, answers like the sequencer of Linux 5.15. Time is made up.
//!
//! Two ways: with a list as text (recordings) each file gets each event. With `ports` the list, the
//! subscriptions and who gets an event belong together.
#![allow(dead_code)] // each test program uses a part

use push_midi::kernel::{Kernel, Request, Woken};
use push_midi::{Addr, Stop};
use serde_json::{Value, json};
use std::cell::{RefCell, RefMut};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::rc::Rc;
use std::time::Duration;

pub const EPERM: i32 = 1;
pub const EBADF: i32 = 9;
pub const EAGAIN: i32 = 11;
pub const EBUSY: i32 = 16;
pub const ENODEV: i32 = 19;
pub const EINVAL: i32 = 22;
pub const ENOSPC: i32 = 28;

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Vec<u8> {
    let digits: Vec<_> = s.chars().map(|c| c.to_digit(16).expect(s) as u8).collect();
    digits.chunks(2).map(|d| d[0] << 4 | d[1]).collect()
}

fn junk(i: usize) -> u8 {
    (i * 29 + 10) as u8
}

/// What the kernel has for one file.
#[derive(Default)]
struct Queue {
    events: VecDeque<Vec<u8>>, // head, then the bytes of a SysEx without filling
    lost: bool,
    client: u8,
    port: u8,
    from: Vec<Addr>, // subscriptions
    to: Vec<Addr>,
    no_block: bool,
}

struct OtherPort {
    addr: Addr,
    name: String,
    caps: String,
}

/// Runs at its time, while the code under test waits.
type Step = Box<dyn FnOnce(&Fake)>;

pub struct State {
    pub trace: Vec<Value>,
    pub now: u64,    // ms
    pub times: bool, // write a line "at" when time went on
    written_at: u64,
    pub client: u32, // number of the next one
    pub port: u8,
    pub pool: usize,
    pub list: String,
    ports: Option<Vec<OtherPort>>,
    /// The list cannot be read.
    pub no_list: bool,
    /// The list does not show connections.
    pub hide: bool,
    /// The list does not show this one.
    pub cut: Option<Addr>,
    /// Arrives in the next read, after its look at `lost`.
    pub mid_read: Option<Vec<u8>>,
    /// So many opens, then the test ends.
    pub opens: Option<usize>,
    pub fail: HashMap<String, VecDeque<i32>>,
    pub largest_read: usize,
    pub log: Vec<String>,
    /// A device: the kernel opens its output only while somebody is subscribed to it.
    pub device: Option<Addr>,
    next_file: i32,
    files: HashMap<i32, Queue>,
    steps: VecDeque<(u64, Step)>,
    stop: bool,
}

#[derive(Clone)]
pub struct Fake(Rc<RefCell<State>>);

/// Closes when dropped.
pub struct File {
    fake: Fake,
    number: i32,
}

impl Drop for File {
    fn drop(&mut self) {
        let mut s = self.fake.state();
        s.at();
        s.files.remove(&self.number);
        s.trace.push(json!(["close", self.number]));
    }
}

impl State {
    fn deliver(&mut self, ev: &[u8]) {
        let from = Addr {
            client: ev[12],
            port: ev[13],
        };
        for q in self.files.values_mut() {
            if self.ports.is_some() && !q.from.contains(&from) {
                continue;
            }
            let used: usize = q.events.iter().map(|e| cells(e)).sum();
            if used + cells(ev) > self.pool {
                q.lost = true; // only a counter: wakes nobody, poll does not see it
            } else {
                q.events.push_back(ev.to_vec());
            }
        }
    }

    /// What the kernel refuses, before anything planned.
    fn check(&mut self, file: i32, name: &str, b: &[u8]) -> i32 {
        let q = &self.files[&file];
        let from = Addr {
            client: b[0],
            port: b[1],
        };
        match name {
            "CREATE_PORT" if b[0] != q.client => EPERM,
            "GET_CLIENT_INFO" | "SET_CLIENT_INFO" if b[..4] != [q.client, 0, 0, 0] => EPERM,
            "SUBSCRIBE_PORT" if b[..2] == [q.client, q.port] => {
                let to = Addr {
                    client: b[2],
                    port: b[3],
                };
                match self.ports.iter().flatten().find(|p| p.addr == to) {
                    None => EINVAL,
                    Some(p) if !p.caps.contains('W') => EPERM,
                    Some(_) if q.to.contains(&to) => EBUSY,
                    Some(_) => 0,
                }
            }
            "SUBSCRIBE_PORT" if b[2..4] != [q.client, q.port] => EPERM,
            "SUBSCRIBE_PORT" => match &self.ports {
                None => 0,
                Some(p) => match p.iter().find(|p| p.addr == from) {
                    None => EINVAL,
                    Some(p) if !p.caps.contains('R') => EPERM,
                    Some(_) if q.from.contains(&from) => EBUSY,
                    Some(_) => 0,
                },
            },
            _ => 0,
        }
    }

    fn at(&mut self) {
        if self.times && self.now != self.written_at {
            self.written_at = self.now;
            self.trace.push(json!(["at", self.now]));
        }
    }
    fn answer(&mut self, call: &str) -> i32 {
        let planned = self.fail.get_mut(call).and_then(VecDeque::pop_front);
        planned.unwrap_or(0)
    }
}

fn result<T>(errno: i32, ok: T) -> io::Result<T> {
    match errno {
        0 => Ok(ok),
        e => Err(io::Error::from_raw_os_error(e)),
    }
}

fn cells(ev: &[u8]) -> usize {
    1 + (ev.len() - 1) / 28
}

impl Fake {
    pub fn new() -> Self {
        Self(Rc::new(RefCell::new(State {
            trace: Vec::new(),
            now: 0,
            times: false,
            written_at: 0,
            client: 129,
            port: 0,
            pool: 200,
            list: String::new(),
            ports: None,
            no_list: false,
            hide: false,
            cut: None,
            mid_read: None,
            opens: None,
            fail: HashMap::new(),
            largest_read: 0,
            log: Vec::new(),
            device: None,
            next_file: 100,
            files: HashMap::new(),
            steps: VecDeque::new(),
            stop: false,
        })))
    }

    pub fn state(&self) -> RefMut<'_, State> {
        self.0.borrow_mut()
    }

    pub fn plan(&self, call: &str, errors: &[i32]) {
        let errors = errors.iter().copied().collect();
        self.state().fail.insert(call.into(), errors);
    }

    /// Another program's port. Nobody is subscribed to it, also if one with this address was there.
    pub fn port(&self, addr: Addr, name: &str, caps: &str) {
        self.gone(addr);
        let (name, caps) = (name.into(), caps.into());
        let ports = &mut self.state().ports;
        ports
            .get_or_insert_default()
            .push(OtherPort { addr, name, caps });
    }

    pub fn gone(&self, addr: Addr) {
        let mut s = self.state();
        s.ports.get_or_insert_default().retain(|p| p.addr != addr);
        s.files.values_mut().for_each(|q| {
            q.from.retain(|a| *a != addr);
            q.to.retain(|a| *a != addr);
        });
    }

    pub fn send(&self, ev: &[u8]) {
        self.state().deliver(ev);
    }

    pub fn step(&self, at: u64, what: impl FnOnce(&Fake) + 'static) {
        self.state().steps.push_back((at, Box::new(what)));
    }

    /// The listener shall end.
    pub fn stop(&self) {
        self.state().stop = true;
    }

    pub fn waits(&self) -> bool {
        self.state().files.values().any(|q| !q.events.is_empty())
    }

    /// Runs what is due. The steps still to come: time of the first.
    fn run_steps(&self) -> Option<u64> {
        loop {
            let mut s = self.state();
            let (at, _) = s.steps.front()?;
            if *at > s.now {
                return Some(*at);
            }
            let step = s.steps.pop_front();
            drop(s);
            if let Some((_, f)) = step {
                f(self);
            }
        }
    }

    /// Runs all steps that are left, after the end.
    pub fn finish(&self) {
        self.state().now = u64::MAX;
        self.run_steps();
    }
}

impl Kernel for Fake {
    type File = File;

    fn open(&self, path: &str) -> io::Result<File> {
        let mut s = self.state();
        if s.opens == Some(0) {
            s.trace.push(json!(["the test ends here"]));
            s.stop = true;
            return result(2, ()).map(|()| unreachable!());
        }
        s.opens = s.opens.map(|n| n - 1);
        s.at();
        let e = s.answer("open");
        s.trace.push(json!(["open", path, 0o2_000_002, e]));
        result(e, ())?;
        let number = s.next_file;
        s.next_file += 1;
        s.files.insert(number, Queue::default());
        Ok(File {
            fake: self.clone(),
            number,
        })
    }

    fn ioctl(&self, f: &File, request: Request, b: &mut [u8]) -> io::Result<()> {
        let mut s = self.state();
        s.at();
        // numbers as the kernel has them, not from the crate: a wrong one there must show
        let (name, size) = match request.number() {
            0x8004_5301 => ("CLIENT_ID", 4),
            0xC0A8_5320 => ("CREATE_PORT", 168),
            0x4050_5330 => ("SUBSCRIBE_PORT", 80),
            0xC0BC_5310 => ("GET_CLIENT_INFO", 188),
            0x40BC_5311 => ("SET_CLIENT_INFO", 188),
            n => panic!("request {n:08x}"),
        };
        assert_eq!(b.len(), size, "{name}");
        let before = hex(b);
        let e = match s.check(f.number, name, b) {
            0 => s.answer(name),
            e => e,
        };
        let (next, port) = (s.client, s.port);
        let q = s.files.get_mut(&f.number).expect("closed");
        if e == 0 {
            match name {
                "CLIENT_ID" => {
                    b.copy_from_slice(&next.to_le_bytes());
                    q.client = next as u8;
                    s.client += 1;
                }
                "CREATE_PORT" => (b[1], q.port) = (port, port),
                "SUBSCRIBE_PORT" if b[..2] == [q.client, q.port] => q.to.push(Addr {
                    client: b[2],
                    port: b[3],
                }),
                "SUBSCRIBE_PORT" => q.from.push(Addr {
                    client: b[0],
                    port: b[1],
                }),
                "GET_CLIENT_INFO" => (4..size).for_each(|i| b[i] = junk(i)),
                _ => {}
            }
        }
        let mut line = json!([
            "ioctl",
            f.number,
            format!("{:08x}", request.number()),
            before,
            e
        ]);
        if let (0, Some(l), true) = (e, line.as_array_mut(), request.number() >> 31 == 1) {
            l.push(hex(b).into());
        }
        s.trace.push(line);
        result(e, ())
    }

    fn no_block(&self, f: &File) -> io::Result<()> {
        self.state()
            .files
            .get_mut(&f.number)
            .expect("closed")
            .no_block = true;
        Ok(())
    }

    fn read(&self, f: &File, buf: &mut [u8]) -> io::Result<usize> {
        let mut s = self.state();
        s.largest_read = s.largest_read.max(buf.len());
        let mut e = s.answer("read");
        let mut n = 0;
        let q = s.files.get_mut(&f.number).expect("closed");
        if e == 0 && q.lost {
            q.lost = false;
            q.events.clear();
            e = ENOSPC;
        } else if e == 0 {
            if let Some(ev) = s.mid_read.take() {
                s.deliver(&ev);
            }
            let q = s.files.get_mut(&f.number).expect("closed");
            if q.events.is_empty() {
                assert!(q.no_block, "this read blocks: nobody could stop it");
                e = EAGAIN;
            }
            while let Some(ev) = q.events.front() {
                if buf.len() - n < 28 {
                    break;
                }
                buf[n..n + 28].copy_from_slice(&ev[..28]);
                let size = (ev.len() - 28).next_multiple_of(28);
                if buf.len() - n - 28 < size {
                    e = if n == 0 { EAGAIN } else { 0 };
                    break;
                }
                let end = n + ev.len();
                buf[n + 28..end].copy_from_slice(&ev[28..]);
                n += 28 + size;
                (end..n).for_each(|i| buf[i] = junk(i));
                q.events.pop_front();
            }
        }
        s.trace.push(json!(["read", f.number, n, e]));
        if e == EAGAIN && cfg!(target_os = "macos") {
            e = 35; // its number there
        }
        result(e, n)
    }

    fn write(&self, f: &File, b: &[u8]) -> io::Result<()> {
        let mut s = self.state();
        s.at();
        let q = &s.files[&f.number];
        let more = if b[1] & 0x0C == 4 {
            u32::from_le_bytes(b[16..20].try_into().unwrap()) as usize
        } else {
            0
        };
        let to = Addr {
            client: b[14],
            port: b[15],
        };
        let shut = s.device == Some(to) && !s.files.values().any(|q| q.to.contains(&to));
        let e = match () {
            () if shut => ENODEV,
            () if b.len() != 28 + more || b[12..14] != [q.client, q.port] => EINVAL,
            () => s.answer("write"),
        };
        s.trace.push(json!(["write", f.number, hex(b), e]));
        result(e, ())
    }

    fn wait(&self, f: Option<&File>, _: &Stop, time: Duration) -> Woken {
        let end = self.state().now + time.as_millis() as u64;
        loop {
            let next = self.run_steps();
            let mut s = self.state();
            if s.stop {
                return Woken::Stop;
            }
            let planned = |s: &State| s.fail.get("read").is_some_and(|q| !q.is_empty());
            if f.is_some_and(|f| !s.files[&f.number].events.is_empty())
                || f.is_some() && planned(&s)
            {
                return Woken::Data;
            }
            match next {
                Some(at) if at <= end => s.now = at,
                // nothing comes any more
                None if s.opens.is_none() && !time.is_zero() => return Woken::Stop,
                _ => {
                    s.now = end;
                    return Woken::Time;
                }
            }
        }
    }

    fn list(&self) -> String {
        let s = self.state();
        let Some(ports) = s.ports.as_ref().filter(|_| !s.no_list) else {
            return s.list.clone();
        };
        let mut text = String::new();
        for p in ports.iter().filter(|p| s.cut != Some(p.addr)) {
            let Addr { client, port } = p.addr;
            text += &format!(
                "Client {client} : \"C\"\n  Port {port} : \"{}\" ({})\n",
                p.name, p.caps
            );
            let to = s
                .files
                .values()
                .filter(|q| q.from.contains(&p.addr) && !s.hide);
            let to: Vec<_> = to.map(|q| format!("{}:{}", q.client, q.port)).collect();
            if !to.is_empty() {
                text += &format!("    Connecting To: {}\n", to.join(", "));
            }
        }
        text
    }

    fn now(&self) -> Duration {
        Duration::from_millis(self.state().now)
    }

    fn log(&self, text: &str) {
        let mut s = self.state();
        let line = format!("{} {text}", s.now);
        s.log.push(line);
    }
}
