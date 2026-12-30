//! A part of a plugin's window for the screen of the Push, in one file. The window's program of Push
//! Manager writes it (hacks/push-manager/window, which builds this file too). Who shows the window reads
//! it: Push Manager, or the add-on that shows a plugin's window (`push_app::window`). So all have one
//! layout.
//!
//! The screen shows 960 x 160 pixels. The picture has 64 more on the left and on the right, and 48
//! more above and below: 1088 x 256. The player moves the part faster than a picture comes. So Push
//! Manager moves the picture that it has on the screen at once, and what comes into sight there is
//! real, not black.
//!
//! The head, all u32 little-endian: "STR2". A count, odd while a picture is written. Left and top
//! of the part in the window that the screen shows (i32). Zoom in percent. Width and height of the
//! window. 1: something lies over the window (a menu of the plugin). Then the pixels as X has them:
//! blue, green, red, and one byte that says nothing.
//!
//! Read and written with calls, never mapped: a file that somebody made shorter gives a short
//! answer, it does not end the reader.
#![allow(dead_code)] // each of the two programs uses a part

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

/// Of the screen.
pub const WIDTH: usize = 960;
pub const HEIGHT: usize = 160;
/// What the picture has more than the screen, on each side: left and right, above and below.
pub const MORE: (usize, usize) = (64, 48);
/// Of the picture.
pub const WIDE: usize = WIDTH + 2 * MORE.0;
pub const HIGH: usize = HEIGHT + 2 * MORE.1;
/// "STR2". "STRP" was a picture of the size of the screen: a program of another version is no picture.
const MAGIC: u32 = 0x3252_5453;
pub const HEAD: usize = 32;
pub const PIXELS: usize = WIDE * HIGH * 4;
/// Of the whole file.
pub const SIZE: u64 = (HEAD + PIXELS) as u64;
/// Percent. The first one is the start.
pub const ZOOMS: [u32; 3] = [100, 200, 50];

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Head {
    /// Another one for each picture, always even.
    pub count: u32,
    /// Left and top of the part that the screen shows, in pixels of the window.
    pub x: i32,
    pub y: i32,
    pub zoom: u32,
    /// Of the window.
    pub width: u32,
    pub height: u32,
    /// Something lies over the window.
    pub over: bool,
}

impl Head {
    fn write(self, count: u32) -> [u8; HEAD] {
        let all = [
            MAGIC,
            count,
            self.x as u32,
            self.y as u32,
            self.zoom,
            self.width,
            self.height,
            self.over.into(),
        ];
        let mut bytes = [0; HEAD];
        for (to, n) in bytes.chunks_exact_mut(4).zip(all) {
            to.copy_from_slice(&n.to_le_bytes());
        }
        bytes
    }

    /// None: no picture is whole there now.
    fn read(bytes: &[u8; HEAD]) -> Option<Head> {
        let n = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let head = Head {
            count: n(4),
            x: n(8) as i32,
            y: n(12) as i32,
            zoom: n(16),
            width: n(20),
            height: n(24),
            over: n(28) == 1,
        };
        (n(0) == MAGIC && head.count.is_multiple_of(2) && ZOOMS.contains(&head.zoom))
            .then_some(head)
    }
}

/// The part of the window that the screen shows of a strip at `x`, `y`: left, top, width, height.
pub fn part(x: i32, y: i32, zoom: u32) -> (i32, i32, i32, i32) {
    let zoom = zoom.clamp(1, 1600) as i32;
    (x, y, WIDTH as i32 * 100 / zoom, HEIGHT as i32 * 100 / zoom)
}

/// The part of the window that the picture of a strip at `x`, `y` has: `part` and more on each side.
pub fn around(x: i32, y: i32, zoom: u32) -> (i32, i32, i32, i32) {
    let zoom = zoom.clamp(1, 1600) as i32;
    let side = |pixels: usize| pixels as i32 * 100 / zoom;
    (
        x.saturating_sub(side(MORE.0)),
        y.saturating_sub(side(MORE.1)),
        side(WIDE),
        side(HIGH),
    )
}

/// The picture of the strip at `x`, `y`, out of a picture `from` that has the part `got` (left, top,
/// width, height) of the window. What `from` does not have is black. Smaller than the window: each
/// pixel is the mean of those it stands for. Larger: the nearest one.
pub fn scale(
    (x, y, zoom): (i32, i32, u32),
    from: &[u8],
    got: (i32, i32, i32, i32),
    to: &mut Vec<u8>,
) {
    to.clear();
    to.resize(PIXELS, 0);
    let (left, top, width, height) = got;
    if width <= 0
        || height <= 0
        || from.len()
            < (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4)
    {
        return;
    }
    let zoom = zoom.clamp(1, 1600) as i64;
    // pixels of the window that one of ours stands for, each way
    let block = (100 / zoom).max(1);
    // the first of them, for our pixel `at` of a side that starts at `start` of the window, `more`
    // pixels into the picture. Left of the start it counts down: never towards 0
    let first = move |start: i32, at: i64, more: usize| {
        i64::from(start) + ((at - more as i64) * 100).div_euclid(zoom)
    };
    // place in `from`. None: outside
    let across = |wx: i64| {
        (wx >= left.into() && wx < i64::from(left) + i64::from(width))
            .then(|| (wx - i64::from(left)) as usize)
    };
    let down = |wy: i64| {
        (wy >= top.into() && wy < i64::from(top) + i64::from(height))
            .then(|| (wy - i64::from(top)) as usize)
    };
    let columns: Vec<Option<usize>> = (0..WIDE as i64)
        .flat_map(|dx| (0..block).map(move |n| (dx, n)))
        .map(|(dx, n)| across(first(x, dx, MORE.0) + n))
        .collect();
    let block = block as usize;
    let row = width as usize * 4;
    for dy in 0..HIGH {
        let lines: Vec<&[u8]> = (0..block as i64)
            .filter_map(|n| down(first(y, dy as i64, MORE.1) + n))
            .map(|line| &from[line * row..(line + 1) * row])
            .collect();
        if lines.is_empty() {
            continue;
        }
        let out = &mut to[dy * WIDE * 4..(dy + 1) * WIDE * 4];
        if block == 1 {
            for (pixel, column) in out.chunks_exact_mut(4).zip(&columns) {
                if let Some(column) = column {
                    pixel[..3].copy_from_slice(&lines[0][column * 4..column * 4 + 3]);
                }
            }
            continue;
        }
        // what is outside counts as black: an edge gets darker, it never gets the colour of nothing
        let all = (block * block) as u32;
        for (pixel, columns) in out.chunks_exact_mut(4).zip(columns.chunks_exact(block)) {
            let mut sum = [0u32; 3];
            for line in &lines {
                for column in columns.iter().flatten() {
                    for (sum, byte) in sum.iter_mut().zip(&line[column * 4..column * 4 + 3]) {
                        *sum += u32::from(*byte);
                    }
                }
            }
            for (to, sum) in pixel.iter_mut().zip(sum) {
                *to = (sum / all) as u8;
            }
        }
    }
}

/// Writes one picture. `pixels`: `PIXELS` bytes.
pub fn show(file: &File, head: Head, pixels: &[u8]) -> io::Result<()> {
    if pixels.len() != PIXELS {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let count = head.count & !1;
    file.write_all_at(&head.write(count.wrapping_sub(1)), 0)?;
    file.write_all_at(pixels, HEAD as u64)?;
    file.write_all_at(&head.write(count), 0)
}

/// Only the head again: the picture stays, what is said about it changes.
pub fn tell(file: &File, head: Head) -> io::Result<()> {
    file.write_all_at(&head.write(head.count & !1), 0)
}

/// The head of the picture that is there. None: none is whole now.
pub fn head(file: &File) -> Option<Head> {
    let mut bytes = [0; HEAD];
    file.read_exact_at(&mut bytes, 0).ok()?;
    Head::read(&bytes)
}

/// The picture that is there, into `pixels`. None: none, or a new one came while we read.
pub fn read(file: &File, pixels: &mut Vec<u8>) -> Option<Head> {
    let before = head(file)?;
    pixels.resize(PIXELS, 0);
    file.read_exact_at(pixels, HEAD as u64).ok()?;
    (head(file)? == before).then_some(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of the whole window: each pixel has its place in it, blue = column, green = row.
    fn window(width: i32, height: i32) -> Vec<u8> {
        let all = (0..height).flat_map(|y| (0..width).map(move |x| [x as u8, y as u8, 7, 0]));
        all.flatten().collect()
    }

    /// A pixel of the screen's part of the picture. Below 0 and from 960 or 160 on: of what the
    /// picture has more.
    fn at(strip: &[u8], x: i32, y: i32) -> [u8; 3] {
        let (x, y) = (x + MORE.0 as i32, y + MORE.1 as i32);
        let at = (y as usize * WIDE + x as usize) * 4;
        [strip[at], strip[at + 1], strip[at + 2]]
    }

    /// Tests run at the same time: each gets a file of its own.
    fn file() -> File {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("strip-test-{}-{n}", std::process::id()));
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        file
    }

    #[test]
    fn the_part_of_each_zoom() {
        assert_eq!(part(10, 20, 100), (10, 20, 960, 160));
        assert_eq!(part(10, 20, 200), (10, 20, 480, 80));
        assert_eq!(part(-5, 0, 50), (-5, 0, 1920, 320));
        assert_eq!(part(0, 0, 0).2, 96000, "a zoom of nothing breaks nothing");
    }

    #[test]
    fn the_picture_has_more_than_the_screen_on_each_side() {
        assert_eq!((WIDE, HIGH), (1088, 256));
        assert_eq!(around(100, 200, 100), (36, 152, 1088, 256));
        assert_eq!(around(100, 200, 200), (68, 176, 544, 128));
        assert_eq!(around(100, 200, 50), (-28, 104, 2176, 512));
        assert_eq!(around(i32::MIN, i32::MIN, 0).0, i32::MIN, "nothing breaks");
        // and these pixels are the ones beside the screen's
        let from = window(250, 250);
        let mut strip = Vec::new();
        scale((100, 60, 100), &from, (0, 0, 250, 250), &mut strip);
        assert_eq!(at(&strip, 0, 0), [100, 60, 7]);
        assert_eq!(at(&strip, -1, -1), [99, 59, 7]);
        assert_eq!(at(&strip, -64, -48), [36, 12, 7]);
        assert_eq!(at(&strip, 149, 189), [249, 249, 7]);
        assert_eq!(at(&strip, 150, 189), [0, 0, 0], "the window ends there");
        scale((100, 60, 200), &from, (0, 0, 250, 250), &mut strip);
        assert_eq!(at(&strip, 0, 0), [100, 60, 7]);
        assert_eq!(
            (at(&strip, -1, 0), at(&strip, -2, 0)),
            ([99, 60, 7], [99, 60, 7])
        );
        assert_eq!(at(&strip, -3, -3), [98, 58, 7]);
        assert_eq!(at(&strip, -64, -48), [68, 36, 7]);
        scale((100, 60, 50), &from, (0, 0, 250, 250), &mut strip);
        assert_eq!(at(&strip, 0, 0), [100, 60, 7]);
        // columns 98 and 99, rows 58 and 59
        assert_eq!(at(&strip, -1, -1), [98, 58, 7]);
        assert_eq!(at(&strip, -50, -30), [0, 0, 7]);
        assert_eq!(at(&strip, -51, -30), [0, 0, 0], "left of the window");
    }

    #[test]
    fn as_large_as_the_window_is_a_copy() {
        let from = window(200, 100);
        let mut strip = Vec::new();
        scale((3, 5, 100), &from, (0, 0, 200, 100), &mut strip);
        assert_eq!(strip.len(), PIXELS);
        assert_eq!(at(&strip, 0, 0), [3, 5, 7]);
        assert_eq!(at(&strip, 196, 94), [199, 99, 7]);
        // beside and below the window there is nothing
        assert_eq!(at(&strip, 197, 0), [0, 0, 0]);
        assert_eq!(at(&strip, 0, 95), [0, 0, 0]);
        assert_eq!(at(&strip, 959, 159), [0, 0, 0]);
    }

    #[test]
    fn a_strip_that_starts_before_the_window_is_black_there() {
        let from = window(200, 100);
        let mut strip = Vec::new();
        scale((-10, -4, 100), &from, (0, 0, 200, 100), &mut strip);
        assert_eq!(at(&strip, 9, 4), [0, 0, 0]);
        assert_eq!(at(&strip, 10, 3), [0, 0, 0]);
        assert_eq!(at(&strip, 10, 4), [0, 0, 7]);
        assert_eq!(at(&strip, 11, 6), [1, 2, 7]);
    }

    #[test]
    fn the_picture_can_be_a_part_of_the_window_only() {
        // what X gave: the part 50, 20 with 100 x 30 pixels, with the window's own numbers in it
        let whole = window(200, 100);
        let mut from = Vec::new();
        for y in 20..50 {
            from.extend_from_slice(&whole[(y * 200 + 50) * 4..(y * 200 + 150) * 4]);
        }
        let mut strip = Vec::new();
        scale((40, 10, 100), &from, (50, 20, 100, 30), &mut strip);
        assert_eq!(at(&strip, 9, 10), [0, 0, 0]);
        assert_eq!(at(&strip, 10, 9), [0, 0, 0]);
        assert_eq!(at(&strip, 10, 10), [50, 20, 7]);
        assert_eq!(at(&strip, 109, 39), [149, 49, 7]);
        assert_eq!(at(&strip, 110, 39), [0, 0, 0]);
        assert_eq!(at(&strip, 109, 40), [0, 0, 0]);
    }

    #[test]
    fn twice_as_large_repeats_each_pixel() {
        let from = window(200, 100);
        let mut strip = Vec::new();
        scale((10, 20, 200), &from, (0, 0, 200, 100), &mut strip);
        for (x, y, is) in [
            (0, 0, [10, 20, 7]),
            (1, 1, [10, 20, 7]),
            (2, 0, [11, 20, 7]),
        ] {
            assert_eq!(at(&strip, x, y), is, "{x} {y}");
        }
        assert_eq!(at(&strip, 379, 159), [199, 99, 7]);
        assert_eq!(at(&strip, 380, 159), [0, 0, 0]);
    }

    #[test]
    fn half_as_large_is_the_mean_of_four() {
        let from = window(200, 100);
        let mut strip = Vec::new();
        scale((0, 0, 50), &from, (0, 0, 200, 100), &mut strip);
        // columns 0 and 1, rows 0 and 1: blue 0 0 1 1, green 0 1 0 1
        assert_eq!(at(&strip, 0, 0), [0, 0, 7]);
        assert_eq!(at(&strip, 5, 3), [10, 6, 7]);
        assert_eq!(at(&strip, 99, 49), [198, 98, 7]);
        assert_eq!(at(&strip, 100, 49), [0, 0, 0]);
        // an odd start: half of the four is outside of the window, and counts as black
        scale((-1, 0, 50), &from, (0, 0, 200, 100), &mut strip);
        assert_eq!(at(&strip, 0, 0), [0, 0, 3]);
    }

    #[test]
    fn a_picture_that_is_too_short_is_black_and_breaks_nothing() {
        let mut strip = vec![9; 5];
        scale((0, 0, 100), &[1, 2, 3], (0, 0, 200, 100), &mut strip);
        assert_eq!(strip, vec![0; PIXELS]);
        scale((0, 0, 100), &[], (0, 0, 0, 0), &mut strip);
        scale((0, 0, 100), &[], (0, 0, -3, 7), &mut strip);
        scale(
            (i32::MAX, i32::MIN, 50),
            &window(4, 4),
            (i32::MAX - 2, i32::MIN, 4, 4),
            &mut strip,
        );
        assert_eq!(strip.len(), PIXELS);
    }

    #[test]
    fn a_picture_is_read_as_it_was_written() {
        let file = file();
        assert_eq!(head(&file), None, "an empty file has none");
        let mut pixels = Vec::new();
        assert_eq!(read(&file, &mut pixels), None);
        let said = Head {
            count: 6,
            x: -3,
            y: 40,
            zoom: 50,
            width: 1190,
            height: 740,
            over: true,
        };
        let picture: Vec<u8> = (0..PIXELS).map(|n| n as u8).collect();
        show(&file, said, &picture).unwrap();
        assert_eq!(file.metadata().unwrap().len(), SIZE);
        assert_eq!(head(&file), Some(said));
        assert_eq!(read(&file, &mut pixels), Some(said));
        assert_eq!(pixels, picture);
        // only what is said about it
        tell(
            &file,
            Head {
                over: false,
                ..said
            },
        )
        .unwrap();
        assert_eq!(
            read(&file, &mut pixels),
            Some(Head {
                over: false,
                ..said
            })
        );
        assert_eq!(pixels, picture);
        assert!(
            show(&file, said, &picture[1..]).is_err(),
            "not a whole picture"
        );
    }

    #[test]
    fn a_picture_that_is_being_written_is_not_read() {
        let file = file();
        let picture = vec![5; PIXELS];
        let said = Head {
            count: 2,
            zoom: 100,
            ..Head::default()
        };
        show(&file, said, &picture).unwrap();
        // the writer has begun the next one
        file.write_all_at(&said.write(3), 0).unwrap();
        let mut pixels = Vec::new();
        assert_eq!(head(&file), None);
        assert_eq!(read(&file, &mut pixels), None);
        // an odd count that somebody asks for is made even
        show(&file, Head { count: 9, ..said }, &picture).unwrap();
        assert_eq!(head(&file).map(|h| h.count), Some(8));
    }

    #[test]
    fn a_file_that_is_not_ours_or_cut_is_no_picture() {
        let file = file();
        let said = Head {
            count: 2,
            zoom: 100,
            ..Head::default()
        };
        show(&file, said, &vec![1; PIXELS]).unwrap();
        let mut pixels = Vec::new();
        // a zoom that we do not have
        file.write_all_at(&Head { zoom: 33, ..said }.write(2), 0)
            .unwrap();
        assert_eq!(read(&file, &mut pixels), None);
        file.write_all_at(&said.write(2), 0).unwrap();
        assert!(read(&file, &mut pixels).is_some());
        // somebody made it shorter
        file.set_len(SIZE - 1).unwrap();
        assert_eq!(read(&file, &mut pixels), None);
        file.set_len(3).unwrap();
        assert_eq!(head(&file), None);
        file.set_len(SIZE).unwrap();
        file.write_all_at(b"nope", 0).unwrap();
        assert_eq!(head(&file), None);
    }
}
