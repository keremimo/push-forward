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
const RED: Rgba = color(255, 90, 70);
const BLUE: Rgba = color(90, 170, 255);

const fn color(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

/// The pointer, its tip at `x`, `y`, filled with `inside`.
fn arrow(c: &mut Canvas, x: i32, y: i32, inside: Rgba) {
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

/// The window's picture, with the left top of its part for the screen at `at`. The picture has more
/// on each side, so the screen can be a little away from the part that the picture was made for. What
/// the picture does not have is black, until the next one comes.
fn picture(c: &mut Canvas, pixels: &[u8], at: (i32, i32)) {
    let (wide, high) = (strip::WIDE as i64, strip::HIGH as i64);
    // the place in the picture of the screen's first pixel
    let left = strip::MORE.0 as i64 - i64::from(at.0);
    let top = strip::MORE.1 as i64 - i64::from(at.1);
    // the columns of the screen that the picture has
    let from = (-left).clamp(0, W.into()) as usize;
    let to = (wide - left).clamp(0, W.into()) as usize;
    for (y, row) in (0..).zip(c.pixels_mut().chunks_exact_mut(FRAME_W)) {
        let line = top + y;
        if line < 0 || line >= high || from >= to {
            row.fill(BLACK);
            continue;
        }
        row[..from].fill(BLACK);
        row[to..].fill(BLACK);
        let start = (line * wide + left) as usize + from;
        let has = &pixels[start * 4..(start + to - from) * 4];
        // X has blue first
        for (to, from) in row[from..to].iter_mut().zip(has.chunks_exact(4)) {
            *to = color(from[2], from[1], from[0]);
        }
    }
}

/// `pixels`: the window's picture, as strip.rs has it. Not whole: black.
pub(super) fn paint(c: &mut Canvas, shot: &Shot, pixels: &[u8]) {
    if shot.count.is_some() && pixels.len() == strip::PIXELS {
        picture(c, pixels, shot.at);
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
        // what the mouse does now: the wheel, a button, nothing
        let inside = match (shot.wheel, shot.down, shot.right) {
            (true, ..) => BLUE,
            (_, true, _) => AMBER,
            (.., true) => RED,
            _ => WHITE,
        };
        arrow(c, x, y, inside);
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
    let names = [
        ("Click", Look::Neutral),
        ("Right", Look::Neutral),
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

    /// A picture in which each pixel says where it is: blue the column, green the row, as far as a
    /// byte counts. `at` reads the one for a place of the screen's part.
    fn places() -> Vec<u8> {
        let all = (0..strip::HIGH).flat_map(|y| (0..strip::WIDE).map(move |x| (x, y)));
        all.flat_map(|(x, y)| [x as u8, y as u8, 7, 0]).collect()
    }

    fn of_place(x: i32, y: i32) -> Rgba {
        let (x, y) = (x + strip::MORE.0 as i32, y + strip::MORE.1 as i32);
        color(7, y as u8, x as u8)
    }

    #[test]
    fn a_picture_of_another_part_goes_where_its_part_is() {
        let mut c = canvas();
        let shot = |at| Shot {
            count: Some(2),
            at,
            ..shot()
        };
        // of the part that the player is at: the screen shows the middle of it
        paint(&mut c, &shot((0, 0)), &places());
        assert_eq!(c.get(0, 0), of_place(0, 0));
        assert_eq!(c.get(959, 159), of_place(959, 159));
        // the player went 30 right and 20 down since: the picture is 30 left and 20 up, and what
        // it has more than the screen comes into sight
        paint(&mut c, &shot((-30, -20)), &places());
        assert_eq!(c.get(0, 0), of_place(30, 20));
        assert_eq!(c.get(959, 159), of_place(989, 179));
        // the other way
        paint(&mut c, &shot((64, 48)), &places());
        assert_eq!(c.get(0, 0), of_place(-64, -48));
        // further than it has more: black there, the rest is real
        paint(&mut c, &shot((-70, 50)), &places());
        assert_eq!(
            (c.get(953, 80), c.get(954, 80)),
            (of_place(1023, 30), BLACK)
        );
        assert_eq!((c.get(100, 1), c.get(100, 2)), (BLACK, of_place(170, -48)));
        // far away, and numbers that say nothing: all black, nothing breaks
        for at in [
            (2000, 0),
            (0, -300),
            (i32::MAX, i32::MIN),
            (i32::MIN, i32::MAX),
        ] {
            paint(&mut c, &shot(at), &places());
            assert_eq!(
                (c.get(0, 0), c.get(480, 80), c.get(959, 159)),
                (BLACK, BLACK, BLACK)
            );
        }
    }

    #[test]
    fn the_pointer_says_what_the_mouse_does() {
        let mut c = canvas();
        let now = Shot {
            pointer: Some((100, 50)),
            count: Some(2),
            ..shot()
        };
        let mut inside = |shot: Shot| {
            paint(&mut c, &shot, &window(10, 20, 30));
            c.get(101, 53)
        };
        assert_eq!(inside(now.clone()), WHITE);
        let right = Shot {
            right: true,
            ..now.clone()
        };
        assert_eq!(inside(right.clone()), RED);
        // both buttons: the left one is the one that drags
        assert_eq!(
            inside(Shot {
                down: true,
                ..right
            }),
            AMBER
        );
        // the stick is the wheel: nothing else counts, the pointer stands
        let wheel = Shot {
            wheel: true,
            down: true,
            ..now
        };
        assert_eq!(inside(wheel), BLUE);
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
        for label in ["Click", "Right", "Holding", "Live"] {
            assert!(width(label) < COL, "{label}");
        }
    }
}
