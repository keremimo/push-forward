//! The picture of the layout: the part of the plugin's window, the pointer, and our few words over it.

use super::state::Shot;
use crate::strip;
use push_draw::text::{draw, width};
use push_draw::widgets::{SoftButton, SoftButtonState as Look, Theme, draw_bot_strip};
use push_draw::{Canvas, FRAME_H, FRAME_W, Rgba};

const W: i32 = FRAME_W as i32;
const H: i32 = FRAME_H as i32;
/// Height of the names, and of a line over the picture.
const BAR: i32 = 18;
/// Below one button.
const COL: i32 = W / 8;
/// From one line of text to the next.
const LINE: i32 = 18;

const BLACK: Rgba = color(0, 0, 0);
const WHITE: Rgba = color(255, 255, 255);
const DARK: Rgba = color(30, 30, 30);
const AMBER: Rgba = color(255, 170, 0);

const fn color(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

/// The pointer, its tip at `x`, `y`. `down`: the mouse button is held.
fn arrow(c: &mut Canvas, x: i32, y: i32, down: bool) {
    const SHAPE: [&[u8]; 13] = [
        b"#",
        b"##",
        b"#.#",
        b"#..#",
        b"#...#",
        b"#....#",
        b"#.....#",
        b"#......#",
        b"#.......#",
        b"#....#####",
        b"#..#..#",
        b"#.# #..#",
        b"##   ##",
    ];
    let inside = if down { AMBER } else { WHITE };
    for (dy, row) in (0..).zip(SHAPE) {
        for (dx, sign) in (0..).zip(row) {
            let (x, y) = (x.saturating_add(dx), y.saturating_add(dy));
            match sign {
                b'#' => c.set(x, y, BLACK),
                b'.' => c.set(x, y, inside),
                _ => {}
            }
        }
    }
}

/// `pixels`: the window's picture, as strip.rs has it. Not whole: black.
pub(super) fn paint(c: &mut Canvas, shot: &Shot, pixels: &[u8]) {
    if shot.count.is_some() && pixels.len() == strip::PIXELS {
        // X has blue first
        for (to, from) in c.pixels_mut().iter_mut().zip(pixels.chunks_exact(4)) {
            *to = color(from[2], from[1], from[0]);
        }
    } else {
        c.fill(0, 0, W, H, BLACK);
    }
    let lines: Vec<&str> = shot.line.lines().collect();
    let top = (H - lines.len() as i32 * LINE) / 2 + 12;
    for (i, line) in (0..).zip(&lines) {
        draw(c, (W - width(line)) / 2, top + i * LINE, line, WHITE);
    }
    if !shot.notice.is_empty() {
        c.fill(0, 0, W, BAR, DARK);
        draw(
            c,
            (W - width(&shot.notice)) / 2,
            BAR - 4,
            &shot.notice,
            WHITE,
        );
    }
    if shot.names {
        names(c, shot);
    }
    // last: our words never hide where the mouse is
    if let Some((x, y)) = shot.pointer {
        arrow(c, x, y, shot.down);
    }
}

/// What the buttons below the screen do.
fn names(c: &mut Canvas, shot: &Shot) {
    let on = |on: bool| if on { Look::On } else { Look::Neutral };
    let zoom = match shot.zoom {
        200 => "Zoom 2x",
        50 => "Zoom 0.5x",
        _ => "Zoom 1x",
    };
    let taps = match shot.taps {
        None => ("", Look::Neutral),
        Some(taps) => (if taps { "Tap on" } else { "Tap off" }, on(taps)),
    };
    let names = [
        ("Click", Look::Neutral),
        taps,
        (zoom, Look::Neutral),
        (if shot.held { "Holding" } else { "Hold" }, on(shot.held)),
        ("", Look::Neutral),
        ("", Look::Neutral),
        ("", Look::Neutral),
        ("Live", Look::Neutral),
    ];
    let soft = names.map(|(label, state)| SoftButton {
        label,
        state,
        ..Default::default()
    });
    draw_bot_strip(c, &Theme::DEFAULT, H - BAR, W, COL, BAR, &soft, "");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Canvas {
        Canvas::new(FRAME_W, FRAME_H)
    }

    /// A picture of one colour, as X gives it: blue, green, red, nothing.
    fn window(blue: u8, green: u8, red: u8) -> Vec<u8> {
        [blue, green, red, 0].repeat(strip::PIXELS / 4)
    }

    fn shot() -> Shot {
        Shot {
            zoom: 100,
            ..Shot::default()
        }
    }

    #[test]
    fn the_windows_colours_and_the_pointer_on_them() {
        let mut c = canvas();
        let now = Shot {
            pointer: Some((100, 50)),
            count: Some(2),
            ..shot()
        };
        paint(&mut c, &now, &window(10, 20, 30));
        assert_eq!(c.get(0, 0), color(30, 20, 10));
        assert_eq!(c.get(959, 159), color(30, 20, 10));
        // its tip has an edge, and it is white inside
        assert_eq!(c.get(100, 50), BLACK);
        assert_eq!(c.get(101, 53), WHITE);
        assert_eq!(c.get(99, 50), color(30, 20, 10));
        // with the mouse button down it says so
        paint(&mut c, &Shot { down: true, ..now }, &window(10, 20, 30));
        assert_eq!(c.get(101, 53), AMBER);
    }

    #[test]
    fn a_pointer_at_the_edge_or_outside_breaks_nothing() {
        let mut c = canvas();
        for at in [(-5, -5), (i32::MAX, i32::MAX), (i32::MIN, 0), (958, 158)] {
            let now = Shot {
                pointer: Some(at),
                count: Some(2),
                ..shot()
            };
            paint(&mut c, &now, &window(1, 2, 3));
        }
        // what is on the screen of the last one is drawn: the two rows of its tip
        assert_eq!(c.get(958, 158), BLACK);
        assert_eq!((c.get(958, 159), c.get(959, 159)), (BLACK, BLACK));
        assert_eq!(
            (c.get(957, 158), c.get(959, 158)),
            (color(3, 2, 1), color(3, 2, 1))
        );
    }

    #[test]
    fn the_pointer_shows_over_our_words() {
        let mut c = canvas();
        for at in [(100, 2), (100, H - 12)] {
            let now = Shot {
                notice: "Close the plugin's menu first.".into(),
                names: true,
                pointer: Some(at),
                count: Some(2),
                ..shot()
            };
            paint(&mut c, &now, &window(0, 0, 200));
            assert_eq!(c.get(at.0, at.1), BLACK, "{at:?}");
            assert_eq!(c.get(at.0 + 1, at.1 + 3), WHITE, "{at:?}");
        }
    }

    #[test]
    fn no_picture_is_black_with_the_line_in_the_middle() {
        let mut c = canvas();
        // one before must not shine through
        paint(
            &mut c,
            &Shot {
                count: Some(2),
                ..shot()
            },
            &window(9, 9, 9),
        );
        let now = Shot {
            line: "Opening the plugin's window...\nsecond line".into(),
            ..shot()
        };
        // a picture that is not whole is none
        paint(&mut c, &now, &window(9, 9, 9)[4..]);
        assert_eq!(c.get(0, 0), BLACK);
        let lit = |c: &Canvas, rows: std::ops::Range<i32>| {
            let all = rows.flat_map(|y| (0..W).map(move |x| (x, y)));
            all.filter(|(x, y)| c.get(*x, *y) != BLACK).count()
        };
        assert!(lit(&c, 60..100) > 100, "two lines around the middle");
        assert_eq!(lit(&c, 0..50) + lit(&c, 110..H), 0);
        // and the same number of pixels left and right of the middle: it is centred
        let left = (0..W / 2).flat_map(|x| (60..100).map(move |y| (x, y)));
        let left = left.filter(|(x, y)| c.get(*x, *y) != BLACK).count();
        assert!(left > 0 && left < lit(&c, 60..100));
    }

    #[test]
    fn the_notice_is_at_the_top_and_the_names_at_the_bottom() {
        let mut c = canvas();
        let now = Shot {
            notice: "Close the plugin's menu first.".into(),
            names: true,
            taps: Some(true),
            held: true,
            count: Some(2),
            ..shot()
        };
        paint(&mut c, &now, &window(0, 0, 200));
        let red = color(200, 0, 0);
        assert_eq!(c.get(5, 5), DARK, "the bar of the notice");
        assert_eq!(c.get(5, BAR + 1), red, "below it the window");
        assert_eq!(c.get(5, H - BAR - 1), red);
        assert_ne!(c.get(5, H - 2), red, "the names cover the window");
        // without both, the window has the whole screen
        paint(
            &mut c,
            &Shot {
                count: Some(2),
                ..shot()
            },
            &window(0, 0, 200),
        );
        assert_eq!((c.get(5, 5), c.get(5, H - 2)), (red, red));
    }

    #[test]
    fn all_names_fit_below_their_button() {
        for zoom in [100, 200, 50] {
            let label = match zoom {
                200 => "Zoom 2x",
                50 => "Zoom 0.5x",
                _ => "Zoom 1x",
            };
            assert!(width(label) < COL);
        }
        for label in ["Click", "Tap off", "Holding", "Live"] {
            assert!(width(label) < COL, "{label}");
        }
    }
}
