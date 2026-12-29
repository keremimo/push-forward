//! For tests/hook.sh: push-manager's side, told what to do by the program that plays Push3. One order
//! a line on stdin, one answer a line on stdout. Not for a Push: it takes the screen and the buttons.
//!
//!   hook_side FOLDER
#![forbid(unsafe_code)]

use push_draw::{Frame, new_frame};
use push_screen::{Filter, Lights, Mirror, Pass, Screen};
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// Byte i is i*11 + i/256 + n. tests/hook.c has the same.
fn picture(n: usize) -> Box<Frame> {
    let mut f = new_frame();
    for (i, b) in f.iter_mut().enumerate() {
        *b = (i * 11 + i / 256 + n) as u8;
    }
    f
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(std::env::args().nth(1).ok_or("hook_side FOLDER")?);
    let (screen, mirror) = (
        Screen::at(&dir.join("framebuf")),
        Mirror::at(&dir.join("mirror")),
    );
    let filter = Filter::at(&dir);
    let lights = Lights::at(&dir.join("lights"), "/proc".as_ref());
    let mut frame = new_frame();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let words: Vec<&str> = line.split(' ').collect();
        let number = |i: usize| {
            words
                .get(i)
                .and_then(|w| w.parse::<u32>().ok())
                .unwrap_or(0)
        };
        let ok = match words[0] {
            "connect" => {
                screen.ensure();
                mirror.ensure();
                lights.ensure();
                filter.ensure() && screen.connected() && mirror.connected()
            }
            "recheck" => {
                // each one is a new file
                let old = [screen.recheck(), mirror.recheck(), filter.recheck()];
                old == [true; 3] && lights.recheck()
            }
            "restarted" => {
                let new = screen.recheck() | mirror.recheck() | filter.recheck();
                !new && screen.restarted() && !screen.restarted()
            }
            // picture N in mode M
            "draw" => {
                screen.write(&picture(number(1) as usize))?;
                screen.set_mode(number(2)).is_ok()
            }
            // does the screen show picture N?
            "shows" => mirror.read(&mut frame).is_some() && frame == picture(number(1) as usize),
            // does Live want pad N in colour C?
            "pad" => lights
                .read()
                .is_some_and(|l| l.pad(number(1) as u8) == [Some((0, number(2) as u8)), None]),
            // Push3 has sent no light yet
            "no_lights" => lights.read().is_none(),
            // buttons for us, but for CC A, CC B and maybe the pads
            "hold" => {
                let ccs = 1 << number(1) | 1 << number(2);
                let pads = number(3) == 1;
                filter.set(
                    true,
                    Pass {
                        ccs,
                        pads,
                        region: None,
                    },
                );
                filter.on()
            }
            "live" => {
                filter.set(false, Pass::default());
                screen.set_mode(0).is_ok()
            }
            _ => false,
        };
        println!("{}", if ok { "yes" } else { "no" });
        std::io::stdout().flush()?;
    }
    Ok(())
}
