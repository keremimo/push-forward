//! Writes the hook's start picture, hacks/push-display/src/splash.bin: "Push Hack loaded..." in the
//! middle. From the root of the repo:
//!
//!     cargo run -p push-draw --example splash -- hacks/push-display/src/splash.bin
//!
//! `--check` before the file: is it still the same?
#![forbid(unsafe_code)]

use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, encode, new_frame, palette, text};
use std::process::ExitCode;

const TEXT: &str = "Push Hack loaded...";
const SCALE: i32 = 2;

fn splash() -> Box<Frame> {
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    // the last letter has no room after it
    let (w, h) = ((text::width(TEXT) - 1) * SCALE, 13 * SCALE);
    let white = palette::rgb(120);
    text::draw_basic(
        &mut c,
        (FRAME_W as i32 - w) / 2,
        (FRAME_H as i32 - h) / 2,
        SCALE,
        TEXT,
        white,
    );
    let mut frame = new_frame();
    encode(&c, &mut frame);
    frame
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (check, path) = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--check", path] => (true, path),
        [path] if !path.starts_with('-') => (false, path),
        _ => {
            eprintln!("splash [--check] FILE");
            return ExitCode::from(2);
        }
    };
    let done = if check {
        std::fs::read(path).map(|old| old == splash()[..])
    } else {
        std::fs::write(path, &splash()[..]).map(|()| true)
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("{path}: another picture");
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("{path}: {e}");
            ExitCode::from(2)
        }
    }
}
