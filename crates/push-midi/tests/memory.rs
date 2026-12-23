//! From `read` to our code without new memory: a button must not wait for it. Its own file: a test
//! program has only one allocator.
#![allow(unsafe_code)] // the only way to count is an allocator

use push_midi::kernel::{Kernel, Request, Woken, listen_on};
use push_midi::{Addr, Event, Got, Names, Source, Stop, raw};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io;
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
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Gives a SysEx and a button 1000 times.
#[derive(Clone)]
struct Busy<'a>(&'a Cell<usize>);

impl Kernel for Busy<'_> {
    type File = ();
    fn open(&self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn ioctl(&self, _: &(), _: Request, _: &mut [u8]) -> io::Result<()> {
        Ok(())
    }
    fn no_block(&self, _: &()) -> io::Result<()> {
        Ok(())
    }
    fn read(&self, _: &(), b: &mut [u8]) -> io::Result<usize> {
        b[..84].fill(0);
        (b[0], b[1], b[16], b[56], b[76]) = (130, 4, 10, 10, 49);
        Ok(84)
    }
    fn write(&self, _: &(), _: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn wait(&self, _: Option<&()>, _: &Stop, _: Duration) -> Woken {
        self.0.set(self.0.get() + 1);
        if self.0.get() > 1000 {
            Woken::Stop
        } else {
            Woken::Data
        }
    }
    fn list(&self) -> String {
        String::new()
    }
    fn now(&self) -> Duration {
        Duration::ZERO
    }
}

#[test]
fn a_button_needs_no_memory() {
    let me = Names {
        client: None,
        port: "In",
    };
    let (reads, stop) = (Cell::new(0), Stop::new().unwrap());
    let (mut first, mut last, mut buttons) = (None, 0, 0);
    let source = Source::Fixed(Addr {
        client: 16,
        port: 0,
    });
    listen_on(&Busy(&reads), me, source, &stop, |got| {
        if let Got::Event(Event::Fixed { kind, data, .. }) = got {
            assert_eq!(raw(kind, &data).as_deref(), Some(&[0xB0, 49, 0][..]));
            buttons += 1;
            last = COUNT.get();
            first.get_or_insert(last);
        }
    });
    assert_eq!(buttons, 1000);
    assert_eq!(first, Some(last));
}
