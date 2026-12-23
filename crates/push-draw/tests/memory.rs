//! After the start, a frame needs no new memory: this program runs beside Live. Counts all requests
//! of this thread. Its own file: a test program has only one allocator.
// The only way to count is an allocator, and that is unsafe. Only here, never in the crate.

use push_draw::widgets::*;
use push_draw::{
    Canvas, FRAME_H, FRAME_W, Rgba, decode, encode, encode_fit, new_frame, text, to_wire,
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
fn a_frame_needs_no_memory() {
    let t = &Theme::DEFAULT;
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    let mut small = Canvas::new(24, 24);
    small.fill(2, 2, 20, 20, t.accent);
    let (mut frame, mut wire) = (new_frame(), new_frame());
    let row = ListRow {
        icon: Some(&small),
        text: "A row",
        bg: t.black,
        text_col: t.white,
    };
    let long = "A path that is much too long ".repeat(9);
    let list = ListView {
        rows: &[row; 20],
        cursor: 2,
        breadcrumb: &long,
        ..ListView::default()
    };
    let knob = Knob {
        label: "Pan",
        value: 1e300,
        min: -64.0,
        max: 64.0,
        value_scale: 2,
        bipolar: true,
        ..Knob::default()
    };
    let head = HeaderCol {
        label: &long,
        toggle: true,
        name: &long,
        value: &long,
        ..HeaderCol::default()
    };
    let button = SoftButton {
        label: "OK",
        group: 1,
        ..SoftButton::default()
    };
    let kv = KvRow {
        label: "Intercept",
        value: "ON",
        value_col: t.on_color,
    };

    let before = COUNT.get();
    c.fill(0, 0, 960, 160, t.black);
    c.icon(&small, 3, 3);
    text::draw(&mut c, 9, 20, &long, Rgba { a: 90, ..t.white });
    text::draw_scaled(&mut c, 9, 20, 3, "Large", t.white);
    text::draw_basic(&mut c, 9, 20, 2, "Push Hack loaded...", t.white);
    render_list(&mut c, t, &list, 18, 960, 16, 142);
    render_list_h(&mut c, t, &list, 18, 960, 40, 120, 960);
    draw_kv_rows(&mut c, t, 28, 960, 28, 120, 142, &[kv; 3]);
    draw_bot_strip(&mut c, t, 142, 960, 120, 18, &[button; 8], "hint");
    draw_header(&mut c, t, 0, 960, 18, "Header");
    draw_status_bar(&mut c, t, 0, 960, 18, "Status", true);
    draw_border(&mut c, 1, 1, 50, 50, t.gray);
    draw_meter(&mut c, 1, 1, 50, 9, 0.3, t.gray, t.white);
    draw_arc(&mut c, 50, 50, 20, 0.7, t.gray);
    draw_pad_grid(&mut c, 0, 0, 9, 8, 8, |_, _| t.gray);
    draw_envelope(&mut c, 0, 0, 90, 50, &[0.0, 1.0, 0.4], t.gray);
    draw_knob(&mut c, t, 50, 50, 20, &knob);
    draw_knob_full(&mut c, t, 50, 50, 20, &knob);
    draw_knob_arc(&mut c, t, 50, 50, 20, &knob);
    draw_fader(&mut c, t, 50, 50, 20, 90, &knob);
    draw_touch_header(&mut c, t, &[head; 8]);
    encode(&c, &mut frame);
    to_wire(&frame, &mut wire);
    decode(&frame, &mut c);
    encode_fit(&small, &mut frame);
    assert_eq!(COUNT.get() - before, 0);

    // it does count
    drop(text::truncate(&long, 9));
    assert!(COUNT.get() > before);
}
