//! Shows the own window of one VST3 plugin on the screen in DISPLAY. Push Manager starts it, as user
//! ableton. No sound.
//!
//!     plugin-window BUNDLE.vst3 [--class HEX] [--link SOCKET] [--room "W H SCALE"] [--kind windows]
//!     plugin-window BUNDLE.vst3 --presets FOLDER [--class HEX] [--kind windows] [--most N] [--limit SECONDS]
//!                                                 no window for a user: lists its presets, see collect.rs
//!     plugin-window --watch                       no plugin: only gives the keys to new windows
//!     plugin-window --run PROGRAM ARGUMENTS...    another program (Xvnc) with the same limits
//!     plugin-window --page ADDRESS                stands for a browser, see pages.rs in the daemon
//!
//! Standard output, one line each: `open W H NAME`, `alive` every 2 s from the window's loop,
//! `class HEX` before `open`, `manual`: the state cannot be compared, so a preset goes to Live only when asked.
//! Standard input: `send` gives Live the whole state, `load FILE` takes this state in and gives it to Live,
//! `size W H SCALE` is the room in the page, in real
//! pixels. Its end ends us.
#![deny(unsafe_code)] // allowed only in plugin.rs

#[cfg(target_os = "linux")]
mod collect;
#[cfg(target_os = "linux")]
mod compare;
#[cfg(target_os = "linux")]
mod find;
#[cfg(target_os = "linux")]
mod link;
#[cfg(target_os = "linux")]
mod plugin;
#[cfg(target_os = "linux")]
mod screen;
#[cfg(target_os = "linux")]
mod window;

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Err(e) = window::main(&args) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("only for Linux");
    std::process::exit(1);
}
