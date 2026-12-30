//! what of MIDI and LEDs reaches Live while a hack owns the surface.
//! event = snd_seq_event_t, 28 bytes: type 0, flags 1, ext length 16, note 17, CC number 20.
#![forbid(unsafe_code)]

use push_shm::{MIDI_PASS_MAGIC, MidiFilter, MidiPass};

const EVENT: usize = 28; // sizeof snd_seq_event_t
const NOTEON: u8 = 6;
const NOTEOFF: u8 = 7;
const KEYPRESS: u8 = 8;
const UNUSED: u8 = 9;
const CONTROLLER: u8 = 10;
const PGMCHANGE: u8 = 11;
const CHANPRESS: u8 = 12;
const PITCHBEND: u8 = 13;
const LENGTH_VARIABLE: u8 = 0x04; // flags
// touch strip in mod wheel mode sends CC 1, else pitch bend
const STRIP_MOD_CC: u32 = 1;
// a pad's slide in MPE mode, on the pad's own channel. On channel 1 the same number is the fourth encoder
const PAD_SLIDE_CC: u32 = 74;

/// what still reaches Live while the filter is on. copy of the two shared files.
pub struct Pass {
    pub cc: [u8; 11], // CC 0-87
    pub hi: [u8; 5],  // CC 88-127
    pub pads: bool,   // pads, pressure, strip
}

impl Pass {
    /// no midipass, or wrong magic: nothing more passes.
    /// both args: local copies, made with ptr::read_volatile. never references into the shared files.
    pub fn new(filter: &MidiFilter, pass: Option<&MidiPass>) -> Self {
        let pass = pass.filter(|p| p.magic == MIDI_PASS_MAGIC);
        Pass {
            cc: filter.pass_cc,
            hi: pass.map_or([0; 5], |p| p.pass_hi),
            pads: pass.is_some_and(|p| p.pads != 0),
        }
    }
}

fn bit(map: &[u8], n: u32) -> bool {
    map.get(n as usize / 8)
        .is_some_and(|b| (b >> (n % 8)) & 1 != 0)
}

/// button (CC) still Live's, light too.
pub fn cc_passes(p: &Pass, cc: u32) -> bool {
    match cc {
        0..88 => bit(&p.cc, cc),
        88..128 => bit(&p.hi, cc - 88),
        _ => false,
    }
}

// notes below 36 = encoder and knob touches
fn is_pad(note: u8) -> bool {
    (36..=99).contains(&note)
}

// data.control.param. native order, as C memcpy
fn param(event: &[u8; EVENT]) -> u32 {
    u32::from_ne_bytes([event[20], event[21], event[22], event[23]])
}

/// event from Push's hardware: does Live still get it?
pub fn input_passes(p: &Pass, event: &[u8; EVENT]) -> bool {
    match event[0] {
        CONTROLLER => {
            let cc = param(event);
            cc_passes(p, cc)
                || (p.pads && (cc == STRIP_MOD_CC || (cc == PAD_SLIDE_CC && event[16] != 0)))
        }
        NOTEON | NOTEOFF | KEYPRESS => p.pads && is_pad(event[17]),
        CHANPRESS | PITCHBEND => p.pads,
        UNUSED | PGMCHANGE => false,
        _ => true, // SysEx, Active Sensing, clock
    }
}

/// where the event after this one starts. None: C spins here, we stop.
fn next(event: &[u8; EVENT], off: usize) -> Option<usize> {
    let ext = if event[1] & LENGTH_VARIABLE != 0 {
        u32::from_ne_bytes([event[16], event[17], event[18], event[19]])
    } else {
        0
    };
    // C adds in 32 bits, so step wraps. same here.
    let step = (EVENT as u32).wrapping_add(ext) as usize;
    (step != 0).then(|| off.saturating_add(step))
}

/// lights in Push3's write to the sequencer: place in push_shm::Lights, channel, value.
pub fn each_light(buf: &[u8], mut light: impl FnMut(usize, u8, u8)) {
    let mut at = Some(0);
    while let Some(off) = at
        && let Some(event) = buf.get(off..).and_then(|b| b.first_chunk::<EVENT>())
    {
        let channel = event[16] & 15;
        let note = usize::from(event[17]);
        match event[0] {
            NOTEON if note < 128 && event[18] < 128 => light(note, channel, event[18]),
            NOTEOFF if note < 128 => light(note, 0, 0),
            CONTROLLER => {
                let value = u32::from_ne_bytes([event[24], event[25], event[26], event[27]]);
                if let (cc @ 0..128, value @ 0..128) = (param(event), value) {
                    light(128 + cc as usize, channel, value as u8);
                }
            }
            _ => {}
        }
        at = next(event, off);
    }
}

/// Push3's write to the sequencer (LEDs): held note and CC events get type 0.
/// returns how many.
pub fn filter_write(p: &Pass, buf: &mut [u8]) -> usize {
    let mut held = 0;
    let mut at = Some(0);
    while let Some(off) = at
        && let Some(event) = buf
            .get_mut(off..)
            .and_then(|b| b.first_chunk_mut::<EVENT>())
    {
        let hold = match event[0] {
            NOTEON | NOTEOFF => !(p.pads && is_pad(event[17])),
            CONTROLLER => !cc_passes(p, param(event)),
            _ => false,
        };
        if hold {
            event[0] = 0; // SND_SEQ_EVENT_NONE: driver sends no bytes
            held += 1;
        }
        at = next(event, off);
    }
    held
}

#[cfg(test)]
mod tests {
    use super::*;
    use push_shm::{MIDI_FILT_MAGIC, MIDI_PASS_MAGIC};

    fn ev(kind: u8, flags: u8, cc_or_len: u32) -> [u8; 28] {
        let mut b = [0u8; 28];
        b[0] = kind;
        b[1] = flags;
        if kind == 10 {
            b[20..24].copy_from_slice(&cc_or_len.to_ne_bytes());
        }
        if flags & 4 != 0 {
            b[16..20].copy_from_slice(&cc_or_len.to_ne_bytes());
        }
        b
    }

    fn note(kind: u8, n: u8) -> [u8; 28] {
        let mut e = ev(kind, 0, 0);
        e[17] = n;
        e
    }

    fn filt() -> MidiFilter {
        let mut f = MidiFilter {
            magic: MIDI_FILT_MAGIC,
            enabled: 1,
            pass_cc: [0; 11],
        };
        f.pass_cc[85 / 8] |= 1 << (85 % 8);
        f.pass_cc[86 / 8] |= 1 << (86 % 8);
        f
    }

    const SYSEX: &[u8; 6] = b"\xf0\x00\x21\x1d\x06\xf7";

    #[test]
    fn led_writes() {
        let p = Pass::new(&filt(), None);
        let mut b = Vec::new();
        b.extend(ev(6, 0, 0)); // note on  -> held
        b.extend(ev(10, 0, 85)); // CC 85    -> passed
        b.extend(ev(130, 4, 6)); // SysEx, 6 payload bytes
        b.extend(SYSEX);
        b.extend(ev(10, 0, 20)); // CC 20    -> held
        b.extend(ev(7, 0, 0)); // note off -> held
        // C calls it twice; second time finds nothing new
        let held = filter_write(&p, &mut b) + filter_write(&p, &mut b);
        for (at, want) in [0, 28, 56, 90, 118].into_iter().zip([0, 10, 130, 0, 0]) {
            assert_eq!(b[at], want, "event at {at}");
        }
        assert_eq!(&b[84..90], SYSEX, "SysEx payload changed");
        assert_eq!(held, 3);
    }

    #[test]
    fn lights_in_a_write() {
        let mut b = Vec::new();
        let mut pad = note(6, 60);
        (pad[16], pad[18]) = (8, 21);
        b.extend(pad); // pad 60, pulse, colour 21
        b.extend(ev(130, 4, 6)); // SysEx between
        b.extend(SYSEX);
        let mut cc = ev(10, 0, 110);
        cc[24..28].copy_from_slice(&127i32.to_ne_bytes());
        b.extend(cc);
        let mut off = note(7, 36);
        off[18] = 64; // note off has a velocity too, light is off
        b.extend(off);
        for (n, value) in [(200, 1), (20, 128), (20, -1)] {
            let mut bad = ev(10, 0, n);
            bad[24..28].copy_from_slice(&i32::to_ne_bytes(value));
            b.extend(bad); // no such controller, no such value
        }
        b.extend(note(8, 60)); // pressure: no light
        b.extend([6; 20]); // cut short
        let mut got = Vec::new();
        each_light(&b, |place, channel, value| {
            got.push((place, channel, value))
        });
        assert_eq!(got, [(60, 8, 21), (128 + 110, 0, 127), (36, 0, 0)]);
    }

    #[test]
    fn midipass() {
        let f = filt();
        let mut mp = MidiPass {
            magic: MIDI_PASS_MAGIC,
            pads: 0,
            pass_hi: [0; 5],
            reserved: [0; 6],
        };
        let mut p = Vec::new();
        p.extend(note(6, 60)); // pad note: passed with pads on
        p.extend(note(6, 3)); // knob touch note: held
        p.extend(ev(10, 0, 118)); // Delete (118): passed with its bit
        p.extend(ev(10, 0, 110)); // Device View (110): held
        let mut p2 = p.clone();
        assert_eq!(filter_write(&Pass::new(&f, Some(&mp)), &mut p), 4); // pads off, no bits: all held
        for i in 0..4 {
            assert_eq!(p[i * 28], 0, "midipass off: event {i} passed");
        }
        mp.pads = 1;
        mp.pass_hi[(118 - 88) / 8] |= 1 << ((118 - 88) % 8);
        let pass = Pass::new(&f, Some(&mp));
        assert_eq!(filter_write(&pass, &mut p2), 2);
        for (i, want) in [6, 0, 10, 0].into_iter().enumerate() {
            assert_eq!(p2[i * 28], want, "midipass on: event {i}");
        }
        assert!(
            cc_passes(&pass, 118)
                && !cc_passes(&pass, 110)
                && cc_passes(&pass, 85)
                && !cc_passes(&pass, 200)
        );
        // input from Push's hardware, pads on
        let input = [
            (6, 60, true),
            (7, 60, true),
            (8, 60, true),
            (6, 12, false),
            (6, 3, false),
            (10, 1, true),
            (10, 20, false),
            (10, 118, true),
            (12, 0, true),
            (13, 0, true),
            (11, 0, false),
            (130, 0, true),
        ];
        for (kind, n, want) in input {
            let mut e = ev(kind, 0, n);
            if (6..=8).contains(&kind) {
                e[17] = n as u8;
            }
            assert_eq!(input_passes(&pass, &e), want, "input type {kind} n {n}");
        }
        // CC 74: a pad's slide on the pad's channel, the fourth encoder on channel 1
        let cc_on = |cc, channel| {
            let mut e = ev(10, 0, cc);
            e[16] = channel;
            e
        };
        assert!(input_passes(&pass, &cc_on(74, 3)), "a pad's slide held");
        assert!(
            !input_passes(&pass, &cc_on(74, 0)),
            "the fourth encoder reached Live"
        );
        assert!(
            !input_passes(&pass, &cc_on(20, 3)),
            "CC 20 on a pad's channel passed"
        );
        mp.pads = 0; // strip, mod wheel and pads stay the hack's
        let pass = Pass::new(&f, Some(&mp));
        assert!(
            !input_passes(&pass, &cc_on(74, 3)),
            "a pad's slide passed with pads off"
        );
        assert!(
            !input_passes(&pass, &ev(10, 0, 1)),
            "CC 1 passed with pads off"
        );
        assert!(
            !input_passes(&pass, &ev(13, 0, 0)),
            "pitch bend passed with pads off"
        );
        mp.magic = 0; // file not ours yet
        mp.pads = 1;
        let pass = Pass::new(&f, Some(&mp));
        assert!(
            !pass.pads && !cc_passes(&pass, 118),
            "midipass without magic passed"
        );
        assert!(cc_passes(&pass, 85));
    }

    #[test]
    fn edges() {
        let all = Pass {
            cc: [0xFF; 11],
            hi: [0xFF; 5],
            pads: true,
        };
        for cc in [0, 87, 88, 127] {
            assert!(cc_passes(&all, cc), "{cc}");
        }
        for cc in [128, u32::MAX] {
            assert!(!cc_passes(&all, cc), "{cc}");
        }
        for (n, want) in [(35, false), (36, true), (99, true), (100, false)] {
            assert_eq!(input_passes(&all, &note(6, n)), want, "note {n}");
        }
        assert!(!input_passes(&all, &ev(9, 0, 0)));
    }

    const NONE: Pass = Pass {
        cc: [0; 11],
        hi: [0; 5],
        pads: false,
    };

    // length from outside: huge one ends the walk, nothing outside the slice
    #[test]
    fn huge_length() {
        let mut all = [0x55u8; 128];
        all[32..116].fill(0);
        all[32..60].copy_from_slice(&ev(6, 4, 0xFFFF_FFFF));
        let before = all;
        filter_write(&NONE, &mut all[32..116]);
        assert_eq!(all[32], 0);
        assert_eq!(all[..32], before[..32]);
        assert_eq!(all[33..], before[33..]);
    }

    // C adds 28 + length in 32 bits: step wraps. keep the same steps.
    #[test]
    fn length_wraps_as_c() {
        // 28 + 0xFFFFFFFF = 27: next event at 27
        let mut b = vec![0u8; 27 + 28];
        b[..28].copy_from_slice(&ev(6, 4, u32::MAX));
        b[27] = 6;
        assert_eq!(filter_write(&NONE, &mut b), 2);
        assert_eq!(b[27], 0);
        // 28 + 0xFFFFFFE4 = 0: C never ends, here stop
        let mut b = vec![0u8; 56];
        b[..28].copy_from_slice(&ev(6, 4, 0xFFFF_FFE4));
        b[28] = 6;
        assert_eq!(filter_write(&NONE, &mut b), 1);
        assert_eq!((b[0], b[28]), (0, 6));
    }

    #[test]
    fn short_writes() {
        for n in 0..28 {
            let mut b = vec![6u8; n];
            assert_eq!(filter_write(&NONE, &mut b), 0);
            assert!(b.iter().all(|&x| x == 6));
        }
    }
}
