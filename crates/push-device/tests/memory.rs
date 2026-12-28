//! The thread that makes the sound takes no memory: that can wait for a lock, and Live does not.
#![allow(unsafe_code)] // only to count

use push_device::{Block, Class, Config, Kind, Param, Provider, Sound, State, start};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::{fs::FileExt, net::UnixStream};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

struct Counting;

thread_local! {
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    let _ = COUNT.try_with(|n| n.set(n.get() + 1));
}

// SAFETY: all work is done by System, with the arguments as they came. `count` allocates nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count();
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const BLOCKS: usize = 20; // on Linux 200 ms each: we do not wake the thread

/// Uses all that a block has. At the end it says how often memory was taken since its second block.
struct Busy(usize, usize, mpsc::Sender<usize>);
impl Sound for Busy {
    fn process(&mut self, b: &mut Block) {
        if self.0 == 1 {
            self.1 = COUNT.get();
        }
        for m in &b.events {
            while b.midi.send(m.at, m.bytes()) {}
        }
        for &(i, v) in &b.params {
            while b.changed.send(i, v) {}
        }
        b.output[0].fill(1.);
        self.0 += 1;
        if self.0 == BLOCKS {
            self.2.send(COUNT.get() - self.1).unwrap();
        }
    }
}
struct Nothing;
impl State for Nothing {
    fn save(&mut self) -> String {
        String::new()
    }
    fn load(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
}
struct Make(Mutex<mpsc::Sender<usize>>);
impl Provider for Make {
    fn open(&self, _: &Class) -> std::io::Result<(Box<dyn Sound>, Box<dyn State>)> {
        let tx = self.0.lock().unwrap().clone();
        Ok((Box::new(Busy(0, 0, tx)), Box::new(Nothing)))
    }
}

#[test]
fn a_block_takes_no_memory() {
    let dir = std::path::PathBuf::from(format!("/tmp/pdm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let c = Config {
        socket: dir.join("s"),
        plugins: dir.join("v"),
        racks: dir.join("p"),
        memory: dir.clone(),
        ..Config::new("mem", "Mem", "V")
    };
    let class = Class::new(
        "t",
        Kind::Midi,
        "m",
        "M",
        vec![Param::float("A", 0., 1., 0.)],
        &[],
    );
    let uid = class.uid().to_owned();
    let (tx, rx) = mpsc::channel();
    let _s = start(&c, vec![class], Make(Mutex::new(tx))).unwrap();
    let mut s = UnixStream::connect(&c.socket).unwrap();
    writeln!(s, "{{\"op\":\"create\",\"uid\":\"{uid}\"}}").unwrap();
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).unwrap();
    let path = line.split('"').find(|t| t.starts_with("/tmp/")).unwrap();
    // the same bytes that the plugin has mapped, places as in plugin/source/livedevice_ipc.h
    let f = std::fs::File::options()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let put = |at: u64, v: u32| f.write_all_at(&v.to_le_bytes(), at).unwrap();
    put(16, 4096);
    put(40, 256);
    put(44, 256);
    for i in 0..256 {
        put(64 + i * 8 + 4, u32::from_le_bytes([3, 0x90, 60, 100]));
        put(64 + 2048 + i * 8, 0);
    }
    for n in 1..=BLOCKS as u32 {
        put(8, n);
        let mut done = [0; 4];
        while u32::from_le_bytes(done) != n {
            f.read_exact_at(&mut done, 12).unwrap();
            std::thread::sleep(Duration::from_micros(50));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(0));
}
