//! A frame and a change of the buttons need no new memory. Its own file: a test program has only one
//! allocator.
#![allow(unsafe_code)] // the only way to count is an allocator

use push_draw::new_frame;
use push_screen::{Filter, Mirror, Pass, Screen};
use push_shm::{
    FRAME_BYTES, MIRROR_MAGIC, MIRROR_VERSION, MODE_PASS, MODE_TAKEOVER, Region, SHM_MAGIC,
    SHM_VERSION, TOTAL_BYTES,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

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

#[test]
fn no_new_memory() {
    let dir = std::env::temp_dir().join(format!("push-screen-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let file = |name: &str, head: [u32; 4], len: usize| {
        let mut b = head.map(u32::to_le_bytes).concat();
        b.resize(16 + len, 0);
        std::fs::write(dir.join(name), b).unwrap();
    };
    file("framebuf", [SHM_MAGIC, SHM_VERSION, 0, 0], TOTAL_BYTES);
    file("mirror", [MIRROR_MAGIC, MIRROR_VERSION, 2, 0], FRAME_BYTES);
    let s = Screen::at(&dir.join("framebuf"));
    let (m, f) = (Mirror::at(&dir.join("mirror")), Filter::at(&dir));
    let w = Screen::watch(&dir.join("framebuf"));
    s.ensure();
    m.ensure();
    w.ensure();
    assert!(f.ensure() && s.connected() && m.connected() && w.connected());
    let mut frame = new_frame();
    let before = COUNT.get();
    assert!(before > 0, "nothing is counted");
    for i in 0..100 {
        s.write(&frame).unwrap();
        s.swap_mode(MODE_PASS, MODE_TAKEOVER);
        s.set_mode(MODE_PASS).unwrap();
        assert_eq!(s.read(&mut frame), Some(MODE_PASS));
        assert_eq!(w.read_whole(&mut frame), Some(MODE_PASS));
        assert_eq!(m.read(&mut frame), Some(2));
        // none, a region, another region: every way through `set`
        let region = (i % 3 != 0).then_some(Region {
            column: 4,
            row: (i % 3) as u8,
            width: 4,
            height: 4,
        });
        let pass = Pass {
            ccs: i,
            pads: i % 5 == 0,
            region,
        };
        f.set(i % 2 == 0, pass);
        assert!(f.pass() == pass && f.on() == (i % 2 == 0));
        s.ensure();
        f.ensure();
        assert!(!s.restarted());
    }
    let new = COUNT.get() - before;
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(new, 0, "allocations");
}
