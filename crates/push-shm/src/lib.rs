//! shared files hook <-> push-manager. layout = hook README. same as core/display/shm.go.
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

pub const MODE_PASS: u32 = 0; // Live's screen
pub const MODE_BAR: u32 = 1; // orange bar
pub const MODE_TAKEOVER: u32 = 2; // whole frame ours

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

// size wrong => no build
const _: () = assert!(size_of::<Framebuf>() == 16 + TOTAL_BYTES);
const _: () = assert!(size_of::<Mirror>() == 16 + FRAME_BYTES);
const _: () = assert!(size_of::<MidiFilter>() == 16);
const _: () = assert!(size_of::<MidiPass>() == 16);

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
    }

    #[test]
    fn values() {
        assert_eq!(SHM_MAGIC, 0x50555348);
        assert_eq!(MIRROR_MAGIC, 0x4D495252);
        assert_eq!(MIDI_FILT_MAGIC, 0x4D464C54);
        assert_eq!(MIDI_PASS_MAGIC, 0x5341504D);
        assert_eq!((SHM_VERSION, MIRROR_VERSION), (1, 1));
        assert_eq!((MODE_PASS, MODE_BAR, MODE_TAKEOVER), (0, 1, 2));
        assert_eq!((FRAME_BYTES, TOTAL_BYTES), (327680, 655360));
    }
}
