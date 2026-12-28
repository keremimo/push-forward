//! One block of sound of one device, and where it is in the shared memory.

use crate::class::{Class, Range};
use std::ops::{Index, IndexMut};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The most in one block.
pub const MAX_FRAMES: usize = 4096;
pub const MAX_EVENTS: usize = 256;
pub const MAX_PARAMS: usize = 256;

/// Places in the shared memory, in numbers of 32 bits. The same as in plugin/source/livedevice_ipc.h, a test compares.
pub(crate) mod at {
    use super::{MAX_EVENTS, MAX_FRAMES, MAX_PARAMS};
    pub const MAGIC: usize = 0;
    pub const VERSION: usize = 1;
    pub const REQ: usize = 2;
    pub const DONE: usize = 3;
    pub const FRAMES: usize = 4;
    pub const FLAGS: usize = 5;
    pub const BPM: usize = 6;
    pub const BEAT: usize = 8;
    pub const EVENTS: usize = 10;
    pub const PARAMS: usize = 11;
    pub const LATE: usize = 12;
    pub const ALIVE: usize = 13;
    pub const EVENT: usize = 16;
    pub const PARAM: usize = EVENT + MAX_EVENTS * 2;
    pub const IN: [usize; 2] = [PARAM + MAX_PARAMS * 2, PARAM + MAX_PARAMS * 2 + MAX_FRAMES];
    pub const OUT: [usize; 2] = [IN[1] + MAX_FRAMES, IN[1] + 2 * MAX_FRAMES];
    pub const EVENTS_OUT: usize = OUT[1] + MAX_FRAMES;
    pub const EVENT_OUT: usize = EVENTS_OUT + 16;
    pub const PARAMS_OUT: usize = EVENT_OUT + MAX_EVENTS * 2;
    pub const PARAM_OUT: usize = PARAMS_OUT + 16;
    pub const SIZE: usize = PARAM_OUT + MAX_PARAMS * 2;
}
pub(crate) const MAGIC: u32 = 0x5645_444C; // "LDEV"
pub(crate) const VERSION: u32 = 2;

/// 1 to 3 bytes of MIDI, `at` samples behind the start of the block. One that comes in is never behind its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Midi {
    pub at: usize,
    len: u8,
    bytes: [u8; 3],
}

impl Midi {
    /// None: not 1 to 3 bytes, or no message of a channel.
    pub fn new(at: usize, bytes: &[u8]) -> Option<Self> {
        if !(1..=3).contains(&bytes.len()) || !(0x80..0xF0).contains(&bytes[0]) {
            return None;
        }
        let mut all = [0; 3];
        all[..bytes.len()].copy_from_slice(bytes);
        Some(Self {
            at,
            len: bytes.len() as u8,
            bytes: all,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    fn starts_note(&self) -> bool {
        self.len == 3 && self.bytes[0] & 0xF0 == 0x90 && self.bytes[2] > 0
    }
}

/// When Live plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Time {
    pub playing: bool,
    pub bpm: f64,
    /// Quarter notes since the start of the song.
    pub beat: f64,
}

/// Two sides, `[0]` is left. Each has as many samples as the block has frames.
#[derive(Debug)]
pub struct Audio {
    sides: [Box<[f32]>; 2],
    frames: usize,
}

impl Audio {
    fn new(frames: usize) -> Self {
        let side = || vec![0.; MAX_FRAMES].into_boxed_slice();
        Self {
            sides: [side(), side()],
            frames,
        }
    }

    /// Left and right at once.
    pub fn both_mut(&mut self) -> (&mut [f32], &mut [f32]) {
        let [l, r] = &mut self.sides;
        (&mut l[..self.frames], &mut r[..self.frames])
    }

    fn loudest(&self) -> f32 {
        let all = (0..2).flat_map(|side| &self[side]);
        all.fold(0., |most, v| v.abs().max(most))
    }
}

impl Index<usize> for Audio {
    type Output = [f32];
    fn index(&self, side: usize) -> &[f32] {
        &self.sides[side][..self.frames]
    }
}

impl IndexMut<usize> for Audio {
    fn index_mut(&mut self, side: usize) -> &mut [f32] {
        &mut self.sides[side][..self.frames]
    }
}

/// MIDI that goes out. Only [`Kind::Midi`](crate::Kind) has a way out.
#[derive(Debug)]
pub struct MidiOut(Vec<Midi>);

impl MidiOut {
    /// false: it is no message of a channel, or the block is full.
    pub fn send(&mut self, at: usize, bytes: &[u8]) -> bool {
        match Midi::new(at, bytes) {
            Some(m) if self.0.len() < MAX_EVENTS => {
                self.0.push(m);
                true
            }
            _ => false,
        }
    }

    pub fn sent(&self) -> &[Midi] {
        &self.0
    }
}

/// Parameters that changed on our side, for example on a page of the add-on.
#[derive(Debug)]
pub struct Changed {
    all: Vec<(usize, f32)>,
    /// Not a blank.
    real: Box<[bool]>,
}

impl Changed {
    /// Tells Live, so that Push's device view and automation follow. What Live changed it knows. false: there is no such
    /// parameter, or the block is full.
    pub fn send(&mut self, param: usize, value: f32) -> bool {
        let ok =
            self.all.len() < MAX_PARAMS && self.real.get(param) == Some(&true) && !value.is_nan();
        if ok {
            self.all.push((param, value.clamp(0., 1.)));
        }
        ok
    }

    pub fn sent(&self) -> &[(usize, f32)] {
        &self.all
    }
}

/// What Live gives, and what it gets. Nothing in here takes memory while the sound runs.
#[derive(Debug)]
pub struct Block {
    /// None: Live did not say.
    pub time: Option<Time>,
    pub events: Vec<Midi>,
    /// What changed: number of the parameter, and its value from 0 to 1. See [`Param::value`](crate::Param::value).
    pub params: Vec<(usize, f32)>,
    /// Sound for an effect, else silence.
    pub input: Audio,
    /// Silence at the start.
    pub output: Audio,
    pub midi: MidiOut,
    pub changed: Changed,
}

/// Numbers of one block for the list of devices.
pub(crate) struct Tally {
    pub notes_in: u64,
    pub notes_out: u64,
    pub loud_in: f32,
    pub loud_out: f32,
}

impl Block {
    /// An empty one, for the tests of your add-on.
    pub fn new(class: &Class, frames: usize) -> Self {
        assert!(frames <= MAX_FRAMES);
        Self {
            time: None,
            events: Vec::with_capacity(MAX_EVENTS),
            params: Vec::with_capacity(MAX_PARAMS),
            input: Audio::new(frames),
            output: Audio::new(frames),
            midi: MidiOut(Vec::with_capacity(MAX_EVENTS)),
            changed: Changed {
                all: Vec::with_capacity(MAX_PARAMS),
                real: class
                    .params()
                    .iter()
                    .map(|p| p.range != Range::Blank)
                    .collect(),
            },
        }
    }

    pub fn frames(&self) -> usize {
        self.output.frames
    }

    /// The plugin's half. It waits for us, so nobody else writes there now.
    pub(crate) fn read(&mut self, mem: &[AtomicU32]) {
        let word = |i: usize| mem[i].load(Relaxed);
        let double = |i: usize| f64::from_bits(u64::from(word(i)) | u64::from(word(i + 1)) << 32);
        let frames = Some(word(at::FRAMES) as usize)
            .filter(|&n| n <= MAX_FRAMES)
            .unwrap_or(0);
        (self.input.frames, self.output.frames) = (frames, frames);
        let flags = word(at::FLAGS);
        self.time = (flags & 2 != 0).then(|| Time {
            playing: flags & 1 != 0,
            bpm: double(at::BPM),
            beat: double(at::BEAT),
        });
        self.events.clear();
        for i in 0..(word(at::EVENTS) as usize).min(MAX_EVENTS) {
            let [len, bytes @ ..] = word(at::EVENT + i * 2 + 1).to_le_bytes();
            if (1..=3).contains(&len) {
                let at = (word(at::EVENT + i * 2) as usize).min(frames.saturating_sub(1));
                self.events.push(Midi { at, len, bytes });
            }
        }
        self.params.clear();
        for i in 0..(word(at::PARAMS) as usize).min(MAX_PARAMS) {
            let param = word(at::PARAM + i * 2) as usize;
            let value = f32::from_bits(word(at::PARAM + i * 2 + 1));
            if self.changed.real.get(param) == Some(&true) && !value.is_nan() {
                self.params.push((param, value.clamp(0., 1.)));
            }
        }
        for side in 0..2 {
            for (to, from) in self.input[side].iter_mut().zip(&mem[at::IN[side]..]) {
                *to = f32::from_bits(from.load(Relaxed));
            }
            self.output[side].fill(0.);
        }
        self.midi.0.clear();
        self.changed.all.clear();
    }

    /// Our half.
    pub(crate) fn write(&mut self, mem: &[AtomicU32]) -> Tally {
        let put = |i: usize, v: u32| mem[i].store(v, Relaxed);
        for side in 0..2 {
            for (from, to) in self.output[side].iter_mut().zip(&mem[at::OUT[side]..]) {
                if !from.is_finite() {
                    *from = 0.; // it would stay in Live's mixer
                }
                to.store(from.to_bits(), Relaxed);
            }
        }
        for (i, m) in self.midi.0.iter().enumerate() {
            let [a, b, c] = m.bytes;
            put(at::EVENT_OUT + i * 2, m.at.min(self.output.frames) as u32);
            put(
                at::EVENT_OUT + i * 2 + 1,
                u32::from_le_bytes([m.len, a, b, c]),
            );
        }
        put(at::EVENTS_OUT, self.midi.0.len() as u32);
        for (i, &(param, value)) in self.changed.all.iter().enumerate() {
            put(at::PARAM_OUT + i * 2, param as u32);
            put(at::PARAM_OUT + i * 2 + 1, value.to_bits());
        }
        put(at::PARAMS_OUT, self.changed.all.len() as u32);
        let notes = |all: &[Midi]| all.iter().filter(|m| m.starts_note()).count() as u64;
        Tally {
            notes_in: notes(&self.events),
            notes_out: notes(&self.midi.0),
            loud_in: self.input.loudest(),
            loud_out: self.output.loudest(),
        }
    }
}
