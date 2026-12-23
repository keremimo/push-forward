//! The tests of core/gfx, core/push3/colors and core/display/codec in Go, and arguments that Go
//! cannot take: Rust must not panic.

use push_draw::layout::{Area, COLS, col_span, content};
use push_draw::text::{draw, draw_scaled, truncate, width, width_scaled};
use push_draw::widgets::*;
use push_draw::{
    Canvas, FRAME_H, FRAME_W, Rgba, decode, encode, encode_fit, new_frame, palette, text, to_wire,
};

const T: Theme = Theme::DEFAULT;
const NONE: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

const WHITE: Rgba = rgb(255, 255, 255);

fn screen() -> Canvas {
    Canvas::new(960, 160)
}

fn row(text: &str) -> ListRow<'_> {
    ListRow {
        text,
        bg: T.black,
        text_col: T.white,
        ..ListRow::default()
    }
}

fn is_empty(c: &Canvas) -> bool {
    c.pixels().iter().all(|p| *p == NONE)
}

// ---- text

#[test]
fn truncate_gives_only_ascii() {
    let long = "x".repeat(200);
    for s in [
        "a fairly long sentence that will certainly be cut somewhere",
        &long,
        "short",
    ] {
        for max in [0, 1, 2, 3, 4, 5, 10, 50, 199, 500] {
            let got = truncate(s, max);
            assert!(
                got.chars().count() <= max && got.bytes().all(|b| (0x20..0x7f).contains(&b)),
                "{got}"
            );
        }
    }
}

#[test]
fn truncate_cuts() {
    for (s, max, want) in [
        ("abc", 3, "abc"),
        ("abc", 10, "abc"),
        ("", 0, ""),
        ("", 5, ""),
        ("abcdefghij", 5, "ab..."),
        ("abcdefghij", 9, "abcdef..."),
        ("abcdefghij", 4, "a..."),
        ("hello world", 8, "hello..."),
        ("something long", 0, ""),
        ("something long", 1, "."),
        ("something long", 2, ".."),
        ("something long", 3, "..."),
        // characters, not bytes
        ("αααααα", 5, "αα..."),
        ("αααααα", 6, "αααααα"),
    ] {
        assert_eq!(truncate(s, max), want, "{s} {max}");
    }
}

#[test]
fn width_of_text() {
    assert_eq!((width(""), width("abc")), (0, 21));
    assert_eq!(
        width(&truncate("a long ASCII string to be cut down", 12)),
        12 * 7
    );
    assert_eq!((width_scaled("abc", 1), width_scaled("abc", 3)), (21, 63));
}

#[test]
fn scale_1_is_draw() {
    let (mut a, mut b) = (Canvas::new(25, 16), Canvas::new(25, 16));
    draw(&mut a, 0, 12, "Ab1", WHITE);
    draw_scaled(&mut b, 0, 12, 1, "Ab1", WHITE);
    assert_eq!(a.pixels(), b.pixels());
    assert!(!is_empty(&a));
}

#[test]
fn scale_2_doubles_each_pixel() {
    let (mut a, mut b) = (Canvas::new(21, 13), Canvas::new(42, 26));
    draw(&mut a, 0, 11, "Ab1", WHITE);
    draw_scaled(&mut b, 0, 22, 2, "Ab1", WHITE);
    for y in 0..26 {
        for x in 0..42 {
            assert_eq!(b.get(x, y), a.get(x / 2, y / 2), "{x} {y}");
        }
    }
}

// ---- colours

#[test]
fn palette_numbers() {
    assert_ne!(palette::rgb(66), palette::rgb(67)); // 67 has no name
    assert_eq!(palette::rgb(200), palette::rgb(127));
    assert_eq!(palette::index("DK_wine"), Some(66));
    assert_eq!(palette::index("no such colour"), None);
}

// ---- layout

#[test]
fn columns_and_bars() {
    assert_eq!(
        (col_span(960, 0, 4), col_span(960, 4, 4)),
        ((0, 480), (480, 480))
    );
    assert_eq!(
        (col_span(960, 0, 6), col_span(960, 6, 2)),
        ((0, 720), (720, 240))
    );
    assert_eq!(col_span(960, 0, COLS), (0, 960));
    assert_eq!(
        content(960, 160, 0, 0),
        Area {
            x: 0,
            y: 0,
            w: 960,
            h: 160
        }
    );
    assert_eq!(
        content(960, 160, 18, 20),
        Area {
            x: 0,
            y: 18,
            w: 960,
            h: 122
        }
    );
}

// ---- lists

#[test]
fn kv_rows_end_at_max_y() {
    let mut c = screen();
    let r = |label, value| KvRow {
        label,
        value,
        value_col: T.white,
    };
    draw_kv_rows(
        &mut c,
        &T,
        0,
        960,
        20,
        80,
        45,
        &[r("A", "1"), r("B", "2"), r("C", "3")],
    );
    assert_eq!(
        [19, 39, 59].map(|y| c.get(500, y) != NONE),
        [true, true, false]
    );
}

#[test]
fn list_rows_say_how_many_fit() {
    let mut c = screen();
    assert_eq!(
        draw_list_rows(&mut c, &T, 31, 960, 16, 142, &[row("x"); 10], 0, 0),
        6
    );
    let mut c = screen();
    assert_eq!(
        draw_list_rows(&mut c, &T, 31, 960, 16, 142, &[row("only one")], 0, 0),
        6
    );
    assert_eq!(c.get(10, 31), T.select);
    assert_eq!(
        draw_list_cols(&mut c, &T, 0, 40, 120, 960, &[row("x"); 10], 0, 0),
        8
    );
    assert_eq!(
        draw_list_cols(&mut c, &T, 0, 40, 120, 960, &[row("a"), row("b")], 0, 0),
        8
    );
}

#[test]
fn scrollbars() {
    let mut c = screen();
    draw_scrollbar(&mut c, &T, 31, 142, 960, 5, 6, 0);
    draw_scrollbar_h(&mut c, &T, 0, 960, 160, 4, 8, 0);
    assert!(is_empty(&c), "all fits");
    draw_scrollbar(&mut c, &T, 31, 142, 960, 20, 6, 0);
    assert_eq!((c.get(958, 40), c.get(958, 100)), (T.gray, T.dark_gray));
    draw_scrollbar_h(&mut c, &T, 0, 960, 160, 16, 8, 0);
    assert_eq!((c.get(9, 159), c.get(900, 159)), (T.gray, T.dark_gray));
}

/// Go stops with a panic.
#[test]
fn list_with_a_scroll_below_0() {
    let (mut a, mut b) = (screen(), screen());
    draw_list_rows(&mut a, &T, 0, 960, 16, 160, &[row("x"), row("y")], 9, -2);
    draw_list_rows(&mut b, &T, 32, 960, 16, 160, &[row("x"), row("y")], 9, 0);
    assert_eq!(a.pixels(), b.pixels());
}

// ---- buttons, bars, meters

#[test]
fn bot_strip() {
    let b = |label, state, group| SoftButton {
        label,
        state,
        group,
        ..SoftButton::default()
    };
    let mut all = [SoftButton::default(); 8];
    all[0] = b("CONFIRM?", SoftButtonState::Confirm, 0);
    all[1] = b("OK", SoftButtonState::Neutral, 0);
    all[2] = b("A", SoftButtonState::Neutral, 1);
    all[3] = b("B", SoftButtonState::Neutral, -3); // Go: panic
    let mut c = screen();
    draw_bot_strip(&mut c, &T, 142, 960, 120, 18, &all, "");
    assert_eq!((c.get(10, 144), c.get(130, 144)), (T.accent, T.dark_gray));
    assert_eq!(
        (c.get(130, 142), c.get(250, 142)),
        (T.dark_gray, palette::rgb(16))
    );
}

#[test]
fn bars_with_text() {
    let mut c = screen();
    draw_status_bar(&mut c, &T, 142, 960, 18, "ok", false);
    assert_eq!(c.get(10, 143), T.status_bg);
    draw_status_bar(&mut c, &T, 142, 960, 18, "bad", true);
    assert_eq!(c.get(10, 143), T.off_color);
}

#[test]
fn meters() {
    let (fg, bg) = (rgb(255, 0, 0), rgb(0, 0, 9));
    let mut c = screen();
    draw_meter(&mut c, 0, 0, 100, 10, 0.5, fg, bg);
    assert_eq!((c.get(40, 5), c.get(60, 5)), (fg, bg));
    draw_meter(&mut c, 0, 0, 100, 10, 1.5, fg, bg);
    assert_eq!(c.get(99, 5), fg);
    draw_meter_v(&mut c, 0, 0, 20, 100, 0.25, fg, bg);
    assert_eq!((c.get(5, 5), c.get(5, 95)), (bg, fg));
    draw_meter_v(&mut c, 0, 0, 20, 100, -1.0, fg, bg);
    assert_eq!(c.get(5, 99), bg);
    draw_meter_v(&mut c, 0, 0, 20, 100, 5.0, fg, bg);
    assert_eq!(c.get(5, 0), fg);
}

// ---- knobs

fn knob(value: f64, max: f64) -> Knob<'static> {
    Knob {
        label: "CUTOFF",
        value,
        max,
        ..Knob::default()
    }
}

#[test]
fn arcs() {
    let mut c = Canvas::new(100, 100);
    draw_arc(&mut c, 50, 50, 20, 0.0, WHITE);
    assert!(is_empty(&c));
    draw_arc(&mut c, 50, 50, 20, 1.0, WHITE);
    assert_eq!(c.get(50, 30), WHITE);
}

#[test]
fn knobs() {
    let mut c = Canvas::new(200, 200);
    draw_knob(&mut c, &T, 100, 100, 50, &knob(25.0, 100.0));
    assert_eq!((c.get(100, 150), c.get(150, 100)), (T.dark_gray, T.select));
    let mut c = Canvas::new(200, 200);
    draw_knob_full(&mut c, &T, 100, 100, 50, &knob(0.0, 100.0));
    assert_eq!(c.get(100, 55), T.select);
    let mut c = Canvas::new(30, 100);
    draw_fader(&mut c, &T, 5, 10, 20, 80, &knob(100.0, 100.0));
    assert_eq!(c.get(15, 10), T.white);
}

#[test]
fn envelope() {
    let mut c = Canvas::new(100, 50);
    draw_envelope(&mut c, 0, 0, 100, 50, &[0.5], WHITE);
    assert!(is_empty(&c));
    draw_envelope(&mut c, 0, 0, 100, 50, &[0.0, 1.0, 0.0], WHITE);
    assert_eq!(c.get(50, 0), WHITE);
}

#[test]
fn pad_grid_starts_at_the_bottom() {
    let (on, off, mut calls) = (rgb(0, 255, 0), rgb(0, 0, 0), 0);
    let mut c = Canvas::new(100, 100);
    draw_pad_grid(&mut c, 0, 0, 10, 4, 4, |col, row| {
        calls += 1;
        if (col, row) == (0, 0) { on } else { off }
    });
    assert_eq!((c.get(1, 31), c.get(1, 1), calls), (on, off, 16));
}

#[test]
fn dim() {
    let mut c = Canvas::new(4, 4);
    c.fill(0, 0, 4, 4, rgb(200, 100, 50));
    dim_image(&mut c, 1.0);
    assert_eq!(c.get(1, 1), rgb(200, 100, 50));
    dim_image(&mut c, 0.5);
    assert_eq!(c.get(1, 1), rgb(100, 50, 25));
}

#[test]
fn on_off_box() {
    let mut c = Canvas::new(60, 30);
    let w = draw_on_off_box(&mut c, &T, 5, 5, "On", true);
    assert_eq!(w, width("On") + 8);
    assert_eq!((c.get(5 + w / 2, 6), c.get(5, 5)), (T.white, NONE));
    let mut c = Canvas::new(60, 30);
    let w = draw_on_off_box(&mut c, &T, 5, 5, "Off", false);
    assert_eq!((c.get(5 + w / 2, 5), c.get(7, 7)), (T.white, T.black));
}

#[test]
fn touch_header() {
    let mut c = screen();
    c.fill(0, 0, 960, 160, rgb(200, 200, 200));
    let h = HeaderCol {
        col: 1,
        label: "Loop",
        toggle: true,
        on: true,
        name: "Loop Start",
        value: "1.1.1",
        ..HeaderCol::default()
    };
    draw_touch_header(&mut c, &T, &[h]);
    assert_eq!(c.get(900, 120).r, 80);
    assert!((0..60).any(|y| (120..240).any(|x| c.get(x, y) == T.white)));
    let mut c = screen();
    draw_touch_header(
        &mut c,
        &T,
        &[HeaderCol {
            label: "Punch Out",
            ..HeaderCol::default()
        }],
    );
    assert!((30..60).all(|y| (0..120).all(|x| c.get(x, y).r == 0)));
}

// ---- frames

#[test]
fn white_comes_back_and_the_unseen_part_is_0() {
    let mut c = screen();
    c.fill(0, 0, 960, 160, WHITE);
    let mut frame = new_frame();
    frame.fill(7); // from the frame before
    encode(&c, &mut frame);
    for line in frame.chunks(2048) {
        assert!(line[..1920].iter().all(|b| *b == 255) && line[1920..].iter().all(|b| *b == 0));
    }
    let mut back = screen();
    decode(&frame, &mut back);
    assert_eq!(back.pixels(), c.pixels());
}

#[test]
fn black_on_the_wire() {
    let mut wire = new_frame();
    to_wire(&new_frame(), &mut wire);
    assert!(wire.chunks(4).all(|b| b == [0xe7, 0xf3, 0xe7, 0xff]));
}

#[test]
fn pictures_of_other_sizes() {
    let mut frame = new_frame();
    for (w, h) in [(0, 0), (0, 9), (9, 0), (1, 1), (961, 160), (960, 161)] {
        let mut c = Canvas::new(w, h);
        c.fill(0, 0, i32::MAX, i32::MAX, WHITE);
        encode(&c, &mut frame);
        encode_fit(&c, &mut frame);
        assert_eq!(frame[0] == 255, !c.pixels().is_empty());
        decode(&frame, &mut c);
    }
}

#[test]
fn a_canvas_has_a_largest_size() {
    const MOST: usize = Canvas::MAX_PIXELS;
    let size = |w, h| {
        let c = Canvas::new(w, h);
        assert_eq!(c.pixels().len(), c.width() * c.height());
        (c.width(), c.height())
    };
    assert_eq!(size(MOST, 1), (MOST, 1));
    assert_eq!(size(8192, MOST / 8192), (8192, MOST / 8192));
    for (w, h) in [
        (MOST + 1, 1),
        (1, MOST + 1),
        (8192, MOST / 8192 + 1),
        (1 << 31, 1 << 31),
        (usize::MAX, 1),
        (usize::MAX, 2),
        (0, usize::MAX),
        (usize::MAX, 0),
    ] {
        assert_eq!(size(w, h), (0, 0), "{w} x {h}");
    }
}

// ---- what no recording has. The expected pictures follow from Go's source

#[test]
fn breadcrumb_has_120_letters() {
    let (mut a, mut b) = (screen(), screen());
    draw_breadcrumb_bar(&mut a, &T, 0, 960, &"H".repeat(121), "");
    b.fill(0, 0, 960, 13, T.crumb_bg);
    draw(&mut b, 4, 11, &("H".repeat(117) + "..."), T.crumb_col);
    assert!(a.pixels() == b.pixels());
}

#[test]
fn no_number_is_a_full_ring_and_no_pointer() {
    let ring = |frac| {
        let mut c = Canvas::new(60, 60);
        draw_arc(&mut c, 30, 30, 20, frac, WHITE);
        c
    };
    assert_eq!(ring(f64::NAN).pixels(), ring(1.0).pixels());
    let mut c = Canvas::new(60, 60);
    draw_knob_full(&mut c, &T, 30, 30, 20, &knob(f64::NAN, 100.0));
    assert!(!c.pixels().contains(&T.select));
    assert_eq!((c.get(30, 30), c.get(30, 10)), (NONE, T.dark_gray));
}

#[test]
fn far_away_as_in_go() {
    // text comes in again after 2^26 px
    let (mut a, mut b) = (Canvas::new(40, 20), Canvas::new(40, 20));
    draw(&mut a, (1 << 26) + 3, 12 - (1 << 26), "Far", WHITE);
    draw(&mut b, 3, 12, "Far", WHITE);
    assert_eq!(a.pixels(), b.pixels());
    assert!(!is_empty(&a));
    // a rectangle ends 10^9 px after its start
    let mut c = Canvas::new(10, 1);
    c.fill(5 - 1_000_000_000, 0, i32::MAX, 1, WHITE);
    assert_eq!((c.get(4, 0), c.get(5, 0)), (WHITE, NONE));
}

// ---- never a panic. A debug build also stops at a sum that is too large

#[test]
fn far_away_and_no_numbers() {
    const N: [i32; 9] = [
        i32::MIN,
        i32::MIN + 1,
        -1000,
        -1,
        0,
        1,
        7,
        1 << 26,
        i32::MAX,
    ];
    const F: [f64; 7] = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN,
        -0.0,
        0.5,
    ];
    let mut c = Canvas::new(40, 20);
    let mut icon = Canvas::new(5, 5);
    icon.fill(0, 0, 5, 5, WHITE);
    let r = ListRow {
        icon: Some(&icon),
        ..row("é row")
    };
    let rows = [r; 3];
    let col = Rgba { a: 77, ..WHITE };
    // each argument takes each number while the others take others
    for turn in 0..N.len() * N.len() * 4 {
        let n = |k: usize| N[(turn / N.len().pow((k % 3) as u32) + k * 5) % N.len()];
        let f = |k: usize| F[(turn / 3 + k * 2) % F.len()];
        c.fill(n(0), n(1), n(2), n(3), col);
        c.icon(&icon, n(0), n(1));
        c.set(n(0), n(1), c.get(n(1), n(0)));
        draw(&mut c, n(0), n(1), "text", col);
        draw_scaled(&mut c, n(0), n(1), n(2), "text", col);
        text::draw_basic(&mut c, n(0), n(1), n(2), "text é", col);
        draw_border(&mut c, n(0), n(1), n(2), n(3), col);
        draw_hline(&mut c, n(0), n(1), n(2), col);
        draw_vline(&mut c, n(0), n(1), n(2), col);
        draw_meter(&mut c, n(0), n(1), n(2), n(3), f(0), col, col);
        draw_meter_v(&mut c, n(0), n(1), n(2), n(3), f(0), col, col);
        draw_header(&mut c, &T, n(0), n(1), n(2), "text");
        draw_status_bar(&mut c, &T, n(0), n(1), n(2), "text", true);
        draw_breadcrumb_bar(&mut c, &T, n(0), n(1), "text", "");
        draw_list_rows(&mut c, &T, n(0), n(1), n(2), n(3), &rows, n(4), n(5));
        draw_list_cols(&mut c, &T, n(0), n(1), n(2), n(3), &rows, n(4), n(5));
        draw_scrollbar(&mut c, &T, n(0), n(1), n(2), n(3), n(4), n(5));
        draw_scrollbar_h(&mut c, &T, n(0), n(1), n(2), n(3), n(4), n(5));
        let v = ListView {
            rows: &rows,
            cursor: n(4),
            scroll: n(5),
            ..ListView::default()
        };
        render_list(&mut c, &T, &v, n(0), n(1), n(2), n(3));
        render_list_h(&mut c, &T, &v, n(0), n(1), n(2), n(3), n(6));
        draw_kv_rows(
            &mut c,
            &T,
            n(0),
            n(1),
            n(2),
            n(3),
            n(4),
            &[KvRow::default(); 3],
        );
        let b = SoftButton {
            label: "b",
            group: n(4),
            ..SoftButton::default()
        };
        draw_bot_strip(&mut c, &T, n(0), n(1), n(2), n(3), &[b; 8], "hint");
        draw_pad_grid(&mut c, n(0), n(1), n(2), 3, 3, |_, _| col);
        draw_on_off_box(&mut c, &T, n(0), n(1), "On", false);
        draw_touch_header(
            &mut c,
            &T,
            &[HeaderCol {
                col: n(0),
                label: "l",
                toggle: true,
                name: "n",
                ..HeaderCol::default()
            }],
        );
        draw_arc(&mut c, n(0), n(1), n(2), f(0), col);
        let k = Knob {
            label: "k",
            value: f(0),
            min: f(1),
            max: f(2),
            value_scale: n(4),
            bipolar: turn % 2 == 0,
            ..Knob::default()
        };
        draw_knob(&mut c, &T, n(0), n(1), n(2), &k);
        draw_knob_full(&mut c, &T, n(0), n(1), n(2), &k);
        draw_knob_arc(&mut c, &T, n(0), n(1), n(2), &k);
        draw_fader(&mut c, &T, n(0), n(1), n(2), n(3), &k);
        draw_envelope(&mut c, n(0), n(1), n(2), n(3), &F, col);
        dim_image(&mut c, f(0));
        content(n(0), n(1), n(2), n(3));
        col_span(n(0), n(1), n(2));
    }
    assert_eq!((c.width(), c.height()), (40, 20));
    assert_eq!((FRAME_W, FRAME_H), (960, 160));
}
