//! Stands in for the kernel, the same as crates/compare/go/seq (README there): writes down each call
//! as the recordings have it, answers like the sequencer of Linux 5.15. Time is made up.
#![allow(dead_code)] // each test program uses a part

use push_midi::Stop;
use push_midi::kernel::{Kernel, Request, Woken};
use serde_json::{Value, json};
use std::cell::{RefCell, RefMut};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::rc::Rc;
use std::time::Duration;

pub const EBADF: i32 = 9;
pub const EAGAIN: i32 = 11;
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

/// What one file waits for.
#[derive(Default)]
struct Queue {
    events: VecDeque<Vec<u8>>, // head, then the bytes of a SysEx without filling
    lost: bool,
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
    /// So many opens, then the test ends.
    pub opens: Option<usize>,
    pub fail: HashMap<String, VecDeque<i32>>,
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
            opens: None,
            fail: HashMap::new(),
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

    /// An event for each open file.
    pub fn send(&self, ev: &[u8]) {
        let s = &mut *self.state();
        for q in s.files.values_mut() {
            let used: usize = q.events.iter().map(|e| cells(e)).sum();
            if used + cells(ev) > s.pool {
                q.lost = true; // and nobody wakes up, as in snd_seq_fifo_event_in
            } else {
                q.events.push_back(ev.to_vec());
            }
        }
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
        let (before, e) = (hex(b), s.answer(name));
        if e == 0 {
            match name {
                "CLIENT_ID" => {
                    b.copy_from_slice(&s.client.to_le_bytes());
                    s.client += 1;
                }
                "CREATE_PORT" => b[1] = s.port,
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

    fn read(&self, f: &File, buf: &mut [u8]) -> io::Result<usize> {
        let mut s = self.state();
        let mut e = s.answer("read");
        let mut n = 0;
        let q = s.files.get_mut(&f.number).expect("closed");
        if e == 0 && q.lost {
            *q = Queue::default();
            e = ENOSPC;
        } else if e == 0 {
            assert!(
                !q.events.is_empty(),
                "this read blocks: nobody could stop it"
            );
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
        let e = s.answer("write");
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
                None if s.opens.is_none() => return Woken::Stop, // nothing comes any more
                _ => {
                    s.now = end;
                    return Woken::Time;
                }
            }
        }
    }

    fn list(&self) -> String {
        self.state().list.clone()
    }

    fn now(&self) -> Duration {
        Duration::from_millis(self.state().now)
    }
}
