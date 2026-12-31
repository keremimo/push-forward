//! what of MIDI and LEDs reaches Live while a hack owns the surface.
//! event = snd_seq_event_t, 28 bytes: type 0, flags 1, channel or ext length 16, note 17, velocity 18,
//! CC number 20.
#![forbid(unsafe_code)]

use push_shm::{MIDI_PASS_MAGIC, MidiFilter, MidiPass, Region};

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
// MPE: finger moves up or down on its pad. on channel 1 this number is encoder 4
const SLIDE_CC: u32 = 74;

/// what still reaches Live while the filter is on. copy of the two shared files.
pub struct Pass {
    pub cc: [u8; 11], // CC 0-87
    pub hi: [u8; 5],  // CC 88-127
    pub pads: bool,   // pads, pressure, slide, strip
    /// these pads stay the hack's. Live gets the other pads, their pressure, and the strip.
    /// counts only with pads off: pads on gives Live all, as ever.
    pub region: Option<Region>,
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
            region: pass.and_then(|p| Region::read(p.region)),
        }
    }

    /// the region, if it counts.
    fn split(&self) -> Option<Region> {
        self.region.filter(|_| !self.pads)
    }
}

/// pads that are down, by who got the press. kept also while the filter is off, so that a release
/// goes where its press went, whatever the lists say by then: no note of Live hangs, none ends that
/// never began.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Held {
    /// bit note - 36: Live got the press.
    pub live: u64,
    /// bit note - 36: press held back, pad is the hack's.
    pub ours: u64,
    /// bit channel, 1-15: a held back press came on it. MPE gives each finger a channel: its bend,
    /// slide and pressure come on it, the first ones just before the press.
    pub chans: u16,
}

impl Held {
    fn press(&mut self, bit: u64, channel: u8, to_live: bool) {
        if to_live {
            self.live |= bit;
            self.ours &= !bit;
            // the channel carries a note of Live now. a lost release must not keep it from Live
            self.chans &= !(1 << channel);
            if self.ours == 0 {
                self.chans = 0; // as in `release`
            }
        } else {
            self.ours |= bit;
            self.live &= !bit;
            if channel != 0 {
                self.chans |= 1 << channel;
            }
        }
    }

    fn release(&mut self, bit: u64, channel: u8) {
        if self.ours & bit != 0 {
            self.chans &= !(1 << channel);
        }
        self.live &= !bit;
        self.ours &= !bit;
        if self.ours == 0 {
            self.chans = 0; // no pad of ours down: no channel is ours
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

/// event from Push's hardware: does Live get it? `p` None: filter off, Live gets all. `held` is kept
/// either way.
///
/// a pad that is down: its release and its pressure go where the press went, also when the lists
/// changed since. so a pad of Live that is held while a hack takes the pads does not sound on, and a
/// pad of the hack that is held while Live gets the pads ends nothing in Live. a finger of the hack
/// keeps its MPE channel until it lifts.
///
/// else, no region: as the hook did before regions, and slide goes with the pads. with a region:
/// - pad outside: Live's, with its pressure. inside: the hack's.
/// - strip: Live's.
/// - bend, pressure and slide on a channel above 1 (MPE): Live's, unless a finger of ours has the
///   channel.
/// - one pressure for all pads (channel 1): Live's, unless only fingers of ours are down.
pub fn input(p: Option<&Pass>, held: &mut Held, event: &[u8; EVENT]) -> bool {
    let (kind, channel, note) = (event[0], event[16] & 15, event[17]);
    let split = p.and_then(Pass::split);
    match kind {
        NOTEON | NOTEOFF | KEYPRESS if is_pad(note) => {
            let bit = 1u64 << (note - 36);
            // a new press, or a pad whose press we never saw
            let new = match (p, split) {
                (None, _) => true,
                (Some(_), Some(region)) => !region.has(note),
                (Some(p), None) => p.pads,
            };
            if kind == NOTEON && event[18] != 0 {
                held.press(bit, channel, new);
                return new;
            }
            let to_live = p.is_none() || held.live & bit != 0 || (held.ours & bit == 0 && new);
            if kind != KEYPRESS {
                held.release(bit, channel);
            }
            to_live
        }
        // touch of a knob or encoder: no pad
        NOTEON | NOTEOFF | KEYPRESS => p.is_none(),
        CHANPRESS | PITCHBEND => match (p, split) {
            (None, _) => true,
            // channel 1 is never in `chans`
            (Some(p), None) => p.pads && held.chans & (1 << channel) == 0,
            (Some(_), Some(_)) if channel == 0 => {
                kind == PITCHBEND || held.live != 0 || held.ours == 0
            }
            (Some(_), Some(_)) => held.chans & (1 << channel) == 0,
        },
        CONTROLLER => {
            let Some(p) = p else { return true };
            let cc = param(event);
            let slide = channel != 0 && cc == SLIDE_CC;
            if slide && held.chans & (1 << channel) != 0 {
                return false; // finger of ours
            }
            match split {
                Some(_) => slide || cc_passes(p, cc) || cc == STRIP_MOD_CC,
                None => cc_passes(p, cc) || (p.pads && (slide || cc == STRIP_MOD_CC)),
            }
        }
        UNUSED | PGMCHANGE => p.is_none(),
        _ => true, // SysEx, Active Sensing, clock
    }
}

/// light of this pad is Live's.
fn pad_light_passes(p: &Pass, note: u8) -> bool {
    is_pad(note) && (p.pads || p.split().is_some_and(|r| !r.has(note)))
}

/// the rule before regions, filter on, and slide goes with the pads. tests: with no region, `input` must give the same, but for
/// what belongs to a pad that is down.
#[cfg(test)]
pub(crate) fn before_regions(p: &Pass, event: &[u8; EVENT]) -> bool {
    match event[0] {
        CONTROLLER => {
            let cc = param(event);
            let slide = event[16] & 15 != 0 && cc == SLIDE_CC;
            cc_passes(p, cc) || (p.pads && (slide || cc == STRIP_MOD_CC))
        }
        NOTEON | NOTEOFF | KEYPRESS => p.pads && is_pad(event[17]),
        CHANPRESS | PITCHBEND => p.pads,
        UNUSED | PGMCHANGE => false,
        _ => true,
    }
}

/// what belongs to a pad that is down goes where its press went: Some(does Live get it). None: the
/// lists decide. tests: this is all that differs from `before_regions` when there is no region.
#[cfg(test)]
pub(crate) fn of_a_held_pad(held: &Held, event: &[u8; EVENT]) -> Option<bool> {
    let (kind, channel, note) = (event[0], event[16] & 15, event[17]);
    match kind {
        NOTEON if event[18] != 0 => None,
        NOTEON | NOTEOFF | KEYPRESS if is_pad(note) => {
            let bit = 1u64 << (note - 36);
            match (held.live & bit != 0, held.ours & bit != 0) {
                (true, _) => Some(true),
                (false, true) => Some(false),
                (false, false) => None,
            }
        }
        CHANPRESS | PITCHBEND if held.chans & (1 << channel) != 0 => Some(false),
        CONTROLLER if param(event) == SLIDE_CC && held.chans & (1 << channel) != 0 => Some(false),
        _ => None,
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
            NOTEON | NOTEOFF => !pad_light_passes(p, event[17]),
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
            region: [0; 5],
            reserved: 0,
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
            assert_eq!(live(&pass, &e), want, "input type {kind} n {n}");
        }
        // CC 74: a pad's slide on the pad's channel, encoder 4 on channel 1
        assert!(live(&pass, &on(CONTROL, 3, 74, 30)), "a pad's slide held");
        assert!(
            !live(&pass, &on(CONTROL, 0, 74, 30)),
            "encoder 4 reached Live"
        );
        assert!(
            !live(&pass, &on(CONTROL, 3, 20, 30)),
            "CC 20 on a pad's channel passed"
        );
        mp.pads = 0; // strip, mod wheel and pads stay the hack's
        let pass = Pass::new(&f, Some(&mp));
        assert!(
            !live(&pass, &on(CONTROL, 3, 74, 30)),
            "a pad's slide passed with pads off"
        );
        assert!(!live(&pass, &ev(10, 0, 1)), "CC 1 passed with pads off");
        assert!(
            !live(&pass, &ev(13, 0, 0)),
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
            region: None,
        };
        for cc in [0, 87, 88, 127] {
            assert!(cc_passes(&all, cc), "{cc}");
        }
        for cc in [128, u32::MAX] {
            assert!(!cc_passes(&all, cc), "{cc}");
        }
        for (n, want) in [(35, false), (36, true), (99, true), (100, false)] {
            assert_eq!(live(&all, &note(6, n)), want, "note {n}");
        }
        assert!(!live(&all, &ev(9, 0, 0)));
    }

    const NONE: Pass = Pass {
        cc: [0; 11],
        hi: [0; 5],
        pads: false,
        region: None,
    };

    // --- a region of pads ---

    /// one event, nothing held before.
    fn live(p: &Pass, event: &[u8; 28]) -> bool {
        input(Some(p), &mut Held::default(), event)
    }

    /// the 4 x 4 pads at the bottom right: notes 40-43, 48-51, 56-59, 64-67.
    const REGION: Pass = Pass {
        cc: [0; 11],
        hi: [0; 5],
        pads: false,
        region: Some(Region {
            column: 4,
            row: 0,
            width: 4,
            height: 4,
        }),
    };

    /// kind on channel (0-15). note events: note and velocity. controller: number and value.
    fn on(kind: u8, channel: u8, a: u8, b: u8) -> [u8; 28] {
        let mut e = ev(kind, 0, u32::from(a));
        e[16] = channel;
        match kind {
            6..=8 => (e[17], e[18]) = (a, b),
            _ => e[24..28].copy_from_slice(&i32::from(b).to_ne_bytes()),
        }
        e
    }

    const PRESS: u8 = 6;
    const RELEASE: u8 = 7;
    const PRESSURE: u8 = 8;
    const CONTROL: u8 = 10;
    const CHANNEL_PRESSURE: u8 = 12;
    const BEND: u8 = 13;

    /// each event through the hook, in order: does Live get it?
    fn play(p: Option<&Pass>, held: &mut Held, all: &[[u8; 28]]) -> Vec<bool> {
        all.iter().map(|e| input(p, held, e)).collect()
    }

    #[test]
    fn pads_outside_of_the_region_reach_live() {
        let mut held = Held::default();
        let got = play(
            Some(&REGION),
            &mut held,
            &[
                on(PRESS, 0, 36, 90),    // bottom left: Live's
                on(PRESS, 0, 40, 90),    // in the region: ours
                on(PRESS, 0, 99, 90),    // top right: Live's
                on(PRESSURE, 0, 36, 50), // pressure goes with its pad
                on(PRESSURE, 0, 40, 50),
                on(RELEASE, 0, 36, 0),
                on(RELEASE, 0, 40, 0),
                on(PRESS, 0, 99, 0), // a press with velocity 0 is a release
                on(PRESS, 0, 3, 90), // touch of a knob: no pad, held back as ever
            ],
        );
        assert_eq!(
            got,
            [true, false, true, true, false, true, false, true, false]
        );
        assert_eq!(held, Held::default(), "all pads are up again");
    }

    #[test]
    fn a_release_goes_where_its_press_went() {
        // pad 40 goes down while Live has all, then the region comes: Live must get the release
        let mut held = Held::default();
        assert_eq!(play(None, &mut held, &[on(PRESS, 0, 40, 90)]), [true]);
        let got = play(
            Some(&REGION),
            &mut held,
            &[
                on(PRESSURE, 0, 40, 60), // still Live's note
                on(RELEASE, 0, 40, 0),
                on(PRESS, 0, 40, 90), // from now on it is ours
                on(PRESSURE, 0, 40, 60),
                on(RELEASE, 0, 40, 0),
            ],
        );
        assert_eq!(got, [true, true, false, false, false]);

        // the other way: a pad that is ours goes down, the region goes away, the filter stays on
        let mut held = Held::default();
        assert_eq!(
            play(Some(&REGION), &mut held, &[on(PRESS, 0, 40, 90)]),
            [false]
        );
        assert_ne!(held.ours, 0);
        assert_eq!(
            play(Some(&NONE), &mut held, &[on(RELEASE, 0, 40, 0)]),
            [false]
        );
        assert_eq!(held, Held::default());

        // a pad of ours held when the region grows over a pad of Live's that is down
        let mut held = Held::default();
        assert_eq!(
            play(Some(&NONE), &mut held, &[on(PRESS, 0, 36, 90)]),
            [false]
        );
        // 36 is outside the region, but Live never got its press: no release for Live
        assert_eq!(
            play(Some(&REGION), &mut held, &[on(RELEASE, 0, 36, 0)]),
            [false]
        );
    }

    // the player holds a chord beside the touchpad and opens Home: Home takes all pads
    #[test]
    fn a_pad_of_live_does_not_sound_on_when_a_hack_takes_all_pads() {
        let mut held = Held::default();
        assert_eq!(
            play(Some(&REGION), &mut held, &[on(PRESS, 0, 36, 90)]),
            [true]
        );
        let got = play(
            Some(&NONE),
            &mut held,
            &[
                on(PRESSURE, 0, 36, 50), // still Live's note
                on(RELEASE, 0, 36, 0),
                on(PRESS, 0, 36, 90), // from now on the hack's
                on(PRESSURE, 0, 36, 50),
                on(RELEASE, 0, 36, 0),
            ],
        );
        assert_eq!(got, [true, true, false, false, false]);
        assert_eq!(held, Held::default());

        // no region at all: Live had all, then a hack takes all. this note hung before
        let mut held = Held::default();
        play(
            None,
            &mut held,
            &[on(PRESS, 0, 60, 90), on(PRESS, 0, 61, 90)],
        );
        let got = play(
            Some(&NONE),
            &mut held,
            &[on(RELEASE, 0, 60, 0), on(PRESS, 0, 61, 0)],
        );
        assert_eq!(got, [true, true]);
        assert_eq!(held, Held::default());

        // the hack left the pads to Live, and takes them back
        let pads = Pass { pads: true, ..NONE };
        let mut held = Held::default();
        play(Some(&pads), &mut held, &[on(PRESS, 0, 60, 90)]);
        assert_eq!(
            play(Some(&NONE), &mut held, &[on(RELEASE, 0, 60, 0)]),
            [true]
        );
    }

    // a finger is on the touchpad when Live gets all pads: the region stays written, pads goes on
    #[test]
    fn a_pad_of_the_hack_that_is_held_ends_nothing_in_live() {
        let mut all = Pass {
            pads: true,
            ..REGION
        };
        all.cc[74 / 8] |= 1 << (74 % 8);
        let mut held = Held::default();
        play(Some(&REGION), &mut held, &[on(PRESS, 5, 40, 90)]);
        let got = play(
            Some(&all),
            &mut held,
            &[
                on(PRESSURE, 5, 40, 9),
                on(BEND, 5, 0, 30),
                on(CHANNEL_PRESSURE, 5, 0, 30),
                on(CONTROL, 5, 74, 30), // slide. the list has number 74: encoder 4 is Live's
                on(BEND, 6, 0, 30),     // a channel of Live
                on(RELEASE, 5, 40, 0),
                on(BEND, 5, 0, 30), // the finger is gone: the channel is Live's again
                on(CONTROL, 5, 74, 30),
            ],
        );
        assert_eq!(got, [false, false, false, false, true, false, true, true]);
        assert_eq!(held, Held::default());

        // the same pad again without a release, now Live's: no finger of ours is left
        let mut held = Held::default();
        play(Some(&REGION), &mut held, &[on(PRESS, 5, 40, 90)]);
        assert_eq!(play(Some(&all), &mut held, &[on(PRESS, 6, 40, 90)]), [true]);
        assert_eq!((held.ours, held.chans), (0, 0));
    }

    #[test]
    fn a_release_without_a_press_goes_by_the_region() {
        let mut held = Held::default();
        let got = play(
            Some(&REGION),
            &mut held,
            &[
                on(RELEASE, 0, 36, 0),
                on(RELEASE, 0, 40, 0),
                on(PRESSURE, 0, 36, 9),
                on(PRESSURE, 0, 40, 9),
            ],
        );
        assert_eq!(got, [true, false, true, false]);
        assert_eq!(held, Held::default());
    }

    // MPE: each finger has a channel. Its bend and slide come just before its press.
    #[test]
    fn a_touchpad_finger_keeps_its_channel_from_live() {
        let mut held = Held::default();
        let got = play(
            Some(&REGION),
            &mut held,
            &[
                on(PRESS, 5, 40, 90),           // ours, on channel 6
                on(BEND, 5, 0, 30),             // its finger moves sideways
                on(CONTROL, 5, 74, 80),         // and up
                on(CHANNEL_PRESSURE, 5, 0, 70), // and presses
                on(BEND, 6, 0, 30),             // another channel: not ours
                on(RELEASE, 5, 40, 0),
            ],
        );
        assert_eq!(got, [false, false, false, false, true, false]);
        assert_eq!(held, Held::default());
    }

    #[test]
    fn bend_before_the_press_of_a_pad_of_live_passes() {
        let mut held = Held::default();
        // a touchpad finger had channel 6 and is gone
        play(
            Some(&REGION),
            &mut held,
            &[on(PRESS, 5, 40, 90), on(RELEASE, 5, 40, 0)],
        );
        // now a pad of Live gets that channel: all of it must reach Live, in this order
        let got = play(
            Some(&REGION),
            &mut held,
            &[
                on(BEND, 5, 0, 12),
                on(CONTROL, 5, 74, 64),
                on(PRESS, 5, 36, 100),
                on(CHANNEL_PRESSURE, 5, 0, 40),
                on(BEND, 5, 0, 20),
                on(RELEASE, 5, 36, 0),
            ],
        );
        assert_eq!(got, [true; 6]);
    }

    #[test]
    fn a_channel_never_stays_ours_by_mistake() {
        // the release of the touchpad finger got lost: a press of Live's on that channel frees it
        let mut held = Held::default();
        play(Some(&REGION), &mut held, &[on(PRESS, 5, 40, 90)]);
        let got = play(
            Some(&REGION),
            &mut held,
            &[
                on(PRESS, 5, 36, 90),
                on(BEND, 5, 0, 9),
                on(CONTROL, 5, 74, 9),
            ],
        );
        assert_eq!(got, [true, true, true]);
        // and when no pad of ours is down, no channel is ours
        let mut held = Held {
            chans: 0xFFFE,
            ..Held::default()
        };
        play(Some(&REGION), &mut held, &[on(RELEASE, 0, 40, 0)]);
        assert_eq!(held.chans, 0);
    }

    #[test]
    fn the_touch_strip_stays_lives() {
        let mut held = Held::default();
        let mut region = REGION;
        region.cc[85 / 8] |= 1 << (85 % 8);
        let got = play(
            Some(&region),
            &mut held,
            &[
                on(PRESS, 0, 40, 90),  // a touchpad finger is down, on the channel of the strip
                on(BEND, 0, 0, 50),    // strip as pitch bend
                on(CONTROL, 0, 1, 50), // strip as mod wheel
                on(CONTROL, 0, 74, 1), // encoder 4: a button of ours, as ever
                on(CONTROL, 0, 85, 127), // Play is in the list
                on(CONTROL, 3, 85, 127), // the list counts on every channel, as ever
                on(CONTROL, 3, 20, 127),
            ],
        );
        assert_eq!(got, [false, true, true, false, true, true, false]);
    }

    // one pressure for all pads (no MPE, no pressure for each pad): it comes on channel 1
    #[test]
    fn mono_pressure_is_lives_while_a_pad_of_live_is_down() {
        let mut held = Held::default();
        let pressure = on(CHANNEL_PRESSURE, 0, 0, 60);
        let got = play(
            Some(&REGION),
            &mut held,
            &[
                pressure,             // no pad down: Live's
                on(PRESS, 0, 40, 90), // only a touchpad finger
                pressure,
                on(PRESS, 0, 36, 90), // and a pad of Live
                pressure,
                on(RELEASE, 0, 40, 0),
                pressure,
            ],
        );
        assert_eq!(got, [true, false, false, true, true, false, true]);
    }

    #[test]
    fn lights_of_the_region_are_held_back() {
        let mut b = Vec::new();
        b.extend(note(6, 36)); // Live's pad: its light passes
        b.extend(note(6, 40)); // ours
        b.extend(note(7, 67)); // ours, light off
        b.extend(note(6, 68)); // above the region
        b.extend(note(6, 3)); // no pad
        b.extend(ev(10, 0, 110)); // a button
        assert_eq!(filter_write(&REGION, &mut b), 4);
        let kinds: Vec<u8> = b.chunks(28).map(|e| e[0]).collect();
        assert_eq!(kinds, [6, 0, 0, 6, 0, 0]);
    }

    #[test]
    fn pads_on_gives_live_all_pads_also_with_a_region() {
        let all = Pass {
            pads: true,
            ..REGION
        };
        assert!(live(&all, &on(PRESS, 0, 40, 90)));
        assert!(live(&all, &on(BEND, 5, 0, 1)));
        let mut b = note(6, 40).to_vec();
        assert_eq!(filter_write(&all, &mut b), 0);
    }

    #[test]
    fn a_region_is_read_from_midipass() {
        let mut mp = MidiPass {
            magic: MIDI_PASS_MAGIC,
            pads: 0,
            pass_hi: [0; 5],
            region: [0xA5, 4, 0, 4, 4],
            reserved: 0,
        };
        assert_eq!(Pass::new(&filt(), Some(&mp)).region, REGION.region);
        mp.region[0] = 0; // the bytes of an older push-manager
        assert_eq!(Pass::new(&filt(), Some(&mp)).region, None);
        mp.region = [0xA5, 6, 0, 4, 4]; // not inside the pads
        assert_eq!(Pass::new(&filt(), Some(&mp)).region, None);
        mp.region = [0xA5, 4, 0, 4, 4];
        mp.magic = 0; // file not ours yet
        assert_eq!(Pass::new(&filt(), Some(&mp)).region, None);
        assert_eq!(Pass::new(&filt(), None).region, None);
    }

    /// every kind, on some channels, with notes and numbers at all edges.
    fn many() -> Vec<[u8; 28]> {
        let mut all = Vec::new();
        for kind in [0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 36, 130, 255] {
            for channel in [0, 1, 5, 15, 16, 255] {
                for a in [0, 1, 35, 36, 40, 67, 74, 85, 99, 100, 127, 200] {
                    for b in [0, 1, 127] {
                        all.push(on(kind, channel, a, b));
                    }
                }
            }
        }
        all
    }

    // with no region, and lists that stay as they are, the hook must decide as before
    #[test]
    fn no_region_decides_as_before() {
        let mut cc = filt().pass_cc;
        cc[74 / 8] |= 1 << (74 % 8);
        for pads in [false, true] {
            let p = Pass {
                cc,
                hi: [0x40, 0, 0, 0, 1],
                pads,
                region: None,
            };
            let mut held = Held::default();
            for (n, event) in many().iter().enumerate() {
                assert_eq!(
                    input(Some(&p), &mut held, event),
                    before_regions(&p, event),
                    "pads {pads}, event {n}: {event:?}"
                );
            }
        }
    }

    #[test]
    fn filter_off_passes_all_and_still_notes_the_pads() {
        let mut held = Held::default();
        for event in many() {
            assert!(input(None, &mut held, &event), "{event:?}");
        }
        let mut held = Held::default();
        play(None, &mut held, &[on(PRESS, 3, 36, 1), on(PRESS, 0, 99, 1)]);
        assert_eq!((held.live, held.ours, held.chans), (1 | 1 << 63, 0, 0));
        play(
            None,
            &mut held,
            &[on(RELEASE, 3, 36, 0), on(PRESS, 0, 99, 0)],
        );
        assert_eq!(held, Held::default());
    }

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
