//! shared files hook <-> push-manager. layout = hook README. same as the Go code of before.
//!
//! other process writes these files any time: never make a reference into a mapping.
//! keep raw pointers. `seq` and `mode`: AtomicU32::from_ptr on the raw field pointer.
#![forbid(unsafe_code)]

use core::mem::size_of;

pub const SHM_MAGIC: u32 = 0x5055_5348; // "PUSH"
/// updater compares this with the release. layout change => bump.
pub const SHM_VERSION: u32 = 1;
pub const MIRROR_MAGIC: u32 = 0x4D49_5252; // "MIRR"
pub const MIRROR_VERSION: u32 = 1;
pub const MIDI_FILT_MAGIC: u32 = 0x4D46_4C54; // "MFLT"
pub const MIDI_PASS_MAGIC: u32 = 0x5341_504D; // "MPAS"
pub const LIGHTS_MAGIC: u32 = 0x4C49_5445; // "LITE"
pub const LIGHTS_VERSION: u32 = 1;

pub const MODE_PASS: u32 = 0; // Live's screen
pub const MODE_BAR: u32 = 1; // orange bar
pub const MODE_TAKEOVER: u32 = 2; // whole frame ours
/// whole frame ours, but only in hook's first seconds, also while the others wait. then Live's screen again,
/// by itself. older hook: Live's screen.
pub const MODE_SPLASH: u32 = 3;

/// one frame: 1024 px stride x 160 rows x 2 bytes.
pub const FRAME_BYTES: usize = 1024 * 160 * 2;
/// Push 3 sends each frame twice.
pub const TOTAL_BYTES: usize = FRAME_BYTES * 2;

/// framebuf. hook makes it, push-manager writes.
/// no references into it. `mode`: AtomicU32::from_ptr(&raw mut (*p).mode).
#[repr(C)]
pub struct Framebuf {
    pub magic: u32,
    pub version: u32,
    pub mode: u32,
    pub frame_seq: u32,
    pub pixels: [u8; TOTAL_BYTES], // BGR565, no XOR
}

/// mirror. only hook writes. seq odd = frame half written.
/// no references into it. `seq`: AtomicU32::from_ptr(&raw mut (*p).seq).
#[repr(C)]
pub struct Mirror {
    pub magic: u32,
    pub version: u32,
    pub seq: u32,
    pub reserved: u32,
    pub pixels: [u8; FRAME_BYTES], // wire bytes, XOR on
}

/// midiflt. never longer: push-manager cuts file to 16 bytes.
/// no references into it: copy out with ptr::read_volatile.
#[repr(C)]
pub struct MidiFilter {
    pub magic: u32,
    pub enabled: u8,
    pub pass_cc: [u8; 11], // bit n: CC n (0-87) still reaches Live
}

/// midipass. push-manager makes it, hook reads only.
/// no references into it: copy out with ptr::read_volatile.
#[repr(C)]
pub struct MidiPass {
    pub magic: u32,
    pub pads: u8,         // 1: pads, pressure, strip go to Live
    pub pass_hi: [u8; 5], // bit n: CC 88+n reaches Live
    pub reserved: [u8; 6],
}

/// notes, then controllers.
pub const LIGHT_COUNT: usize = 256;

/// lights: what Push3 wants each light to be, also while a hack has the surface. only hook writes.
/// no references into it. each of `all`: one AtomicU32, see light_after.
#[repr(C)]
pub struct Lights {
    pub magic: u32,
    pub version: u32,
    pub pid: u32,                // Push3 that writes here
    pub boot: u32,               // start of boot_id: pid counts only in this boot
    pub all: [u32; LIGHT_COUNT], // 0-127: note n. 128-255: CC n - 128
}

// one light in a word, low byte first: 1 = known, first colour, second colour, channel of the movement
const ONE_SHOTS: core::ops::RangeInclusive<u8> = 1..=5;

/// light `word` after Push3 sent `value` on `channel` (0-15). channel 0: this colour, no movement.
/// other: moves from the colour of now to `value`.
pub fn light_after(word: u32, channel: u8, value: u8) -> u32 {
    let [_, first, second, moves] = word.to_le_bytes();
    let now = if moves == 0 { first } else { second };
    u32::from_le_bytes(match channel {
        0 => [1, value, 0, 0],
        _ => [1, now, value, channel],
    })
}

/// channel and value to send, in this order, for a light that looks like `word`. nothing: not known.
pub fn light_sends(word: u32) -> [Option<(u8, u8)>; 2] {
    match word.to_le_bytes() {
        [0, ..] => [None, None],
        [_, first, _, 0] => [Some((0, first)), None],
        [_, _, second, channel] if ONE_SHOTS.contains(&channel) => [Some((0, second)), None], // over
        [_, first, second, channel] => [Some((0, first)), Some((channel, second))],
    }
}

// size wrong => no build
const _: () = assert!(size_of::<Framebuf>() == 16 + TOTAL_BYTES);
const _: () = assert!(size_of::<Mirror>() == 16 + FRAME_BYTES);
const _: () = assert!(size_of::<MidiFilter>() == 16);
const _: () = assert!(size_of::<MidiPass>() == 16);
const _: () = assert!(size_of::<Lights>() == 16 + 4 * LIGHT_COUNT);

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn sizes() {
        assert_eq!(size_of::<Framebuf>(), 655376);
        assert_eq!(size_of::<Mirror>(), 327696);
        assert_eq!(size_of::<MidiFilter>(), 16);
        assert_eq!(size_of::<MidiPass>(), 16);
        assert_eq!(size_of::<Lights>(), 1040);
    }

    #[test]
    fn a_light_is_sent_again_as_it_looks() {
        let after = |all: &[(u8, u8)]| all.iter().fold(0, |w, (ch, v)| light_after(w, *ch, *v));
        let sends = |all: &[(u8, u8)]| light_sends(after(all));
        assert_eq!(sends(&[]), [None, None], "never lit");
        assert_eq!(sends(&[(0, 0)]), [Some((0, 0)), None], "off is known too");
        assert_eq!(sends(&[(0, 5), (0, 9)]), [Some((0, 9)), None]);
        // pulse and blink: first colour, then second one on channel of the movement
        assert_eq!(sends(&[(0, 5), (8, 9)]), [Some((0, 5)), Some((8, 9))]);
        assert_eq!(sends(&[(0, 5), (15, 9)]), [Some((0, 5)), Some((15, 9))]);
        // channel 0 ends the movement
        assert_eq!(sends(&[(0, 5), (8, 9), (0, 3)]), [Some((0, 3)), None]);
        // next movement starts from where last one ends
        assert_eq!(
            sends(&[(0, 5), (8, 9), (13, 2)]),
            [Some((0, 9)), Some((13, 2))]
        );
        // one shot: over by now
        assert_eq!(sends(&[(0, 5), (3, 9)]), [Some((0, 9)), None]);
        assert_eq!(sends(&[(8, 9)]), [Some((0, 0)), Some((8, 9))]);
    }

    #[test]
    fn offsets() {
        assert_eq!(offset_of!(Framebuf, magic), 0);
        assert_eq!(offset_of!(Framebuf, version), 4);
        assert_eq!(offset_of!(Framebuf, mode), 8);
        assert_eq!(offset_of!(Framebuf, frame_seq), 12);
        assert_eq!(offset_of!(Framebuf, pixels), 16);
        assert_eq!(offset_of!(Mirror, magic), 0);
        assert_eq!(offset_of!(Mirror, version), 4);
        assert_eq!(offset_of!(Mirror, seq), 8);
        assert_eq!(offset_of!(Mirror, reserved), 12);
        assert_eq!(offset_of!(Mirror, pixels), 16);
        assert_eq!(offset_of!(MidiFilter, magic), 0);
        assert_eq!(offset_of!(MidiFilter, enabled), 4);
        assert_eq!(offset_of!(MidiFilter, pass_cc), 5);
        assert_eq!(offset_of!(MidiPass, magic), 0);
        assert_eq!(offset_of!(MidiPass, pads), 4);
        assert_eq!(offset_of!(MidiPass, pass_hi), 5);
        assert_eq!(offset_of!(MidiPass, reserved), 10);
        assert_eq!(offset_of!(Lights, magic), 0);
        assert_eq!(offset_of!(Lights, version), 4);
        assert_eq!(offset_of!(Lights, pid), 8);
        assert_eq!(offset_of!(Lights, boot), 12);
        assert_eq!(offset_of!(Lights, all), 16);
    }

    #[test]
    fn values() {
        assert_eq!(SHM_MAGIC, 0x50555348);
        assert_eq!(MIRROR_MAGIC, 0x4D495252);
        assert_eq!(MIDI_FILT_MAGIC, 0x4D464C54);
        assert_eq!(MIDI_PASS_MAGIC, 0x5341504D);
        assert_eq!(LIGHTS_MAGIC, 0x4C495445);
        assert_eq!((SHM_VERSION, MIRROR_VERSION, LIGHTS_VERSION), (1, 1, 1));
        assert_eq!(
            (MODE_PASS, MODE_BAR, MODE_TAKEOVER, MODE_SPLASH),
            (0, 1, 2, 3)
        );
        assert_eq!((FRAME_BYTES, TOTAL_BYTES), (327680, 655360));
    }
}
