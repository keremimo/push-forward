//! Three devices in Live: a sine for each note, a gain, and one that doubles notes for another track.
//!
//! On the Push, as root: `devices`. In a test, with other places: `devices -vst3 FOLDER -socket FILE -racks FOLDER
//! -memory FOLDER`. `-stats`: prints what the devices did, each second.

use push_device::{Block, Class, Config, Kind, Param, Provider, Sound, State, start};
use std::f64::consts::TAU;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

const SHIFTS: [i32; 3] = [-12, 7, 12];

fn classes() -> Vec<Class> {
    let device = |kind, id, name, params, banks: &[&[usize]]| {
        Class::new("push-hack-ldexample", kind, id, name, params, banks)
    };
    vec![
        device(
            Kind::Instrument,
            "sine",
            "Example Sine",
            vec![
                Param::float("Level", 0., 1., 0.5).unit("%"),
                Param::int("Octave", -2, 2, 0),
                Param::float("Release", 0., 1., 0.2).unit("%"),
            ],
            &[&[0, 1], &[2]], // Push shows them as Bank 1 and Bank 2
        ),
        device(
            Kind::Effect,
            "gain",
            "Example Gain",
            vec![Param::float("In>Out", 0., 1., 1.).unit("%")],
            &[],
        ),
        device(
            Kind::Midi,
            "octave",
            "Example Octave",
            vec![Param::list("Shift", &["-12", "+7", "+12"], 1)],
            &[],
        ),
    ]
}

/// The parameters of one device, for its sound and for what Live saves.
struct Values(Box<[AtomicU32]>);

impl Values {
    fn new(c: &Class) -> Arc<Self> {
        let start = c
            .params()
            .iter()
            .map(|p| AtomicU32::new((p.start as f32).to_bits()));
        Arc::new(Self(start.collect()))
    }
    fn get(&self, i: usize) -> f32 {
        f32::from_bits(self.0[i].load(Relaxed))
    }
    fn take(&self, b: &Block) {
        for &(i, v) in &b.params {
            self.0[i].store(v.to_bits(), Relaxed);
        }
    }
}

/// Live also sends the values of a Set to the device, so this is only an example.
struct Saved(Arc<Values>);

impl State for Saved {
    fn save(&mut self) -> String {
        let all = (0..self.0.0.len()).map(|i| self.0.get(i).to_string());
        all.collect::<Vec<_>>().join(" ")
    }
    fn load(&mut self, state: &str) -> Result<(), String> {
        for (to, v) in self.0.0.iter().zip(state.split(' ')) {
            let v: f32 = v.parse().map_err(|_| format!("{v:?} is no number"))?;
            to.store(v.to_bits(), Relaxed);
        }
        Ok(())
    }
}

struct Sine {
    values: Arc<Values>,
    note: i32,
    held: bool,
    phase: f64,
    loud: f64,
}

impl Sound for Sine {
    fn process(&mut self, b: &mut Block) {
        self.values.take(b);
        for m in &b.events {
            if let &[kind, note, velocity] = m.bytes() {
                match kind & 0xF0 {
                    0x90 if velocity > 0 => (self.note, self.held) = (i32::from(note), true),
                    0x80 | 0x90 if i32::from(note) == self.note => self.held = false,
                    _ => {}
                }
            }
        }
        if !self.held && self.loud < 1e-5 {
            return; // silence is there already
        }
        let level = f64::from(self.values.get(0));
        let octave = (self.values.get(1) * 4.).round() as i32 - 2;
        let release = f64::from(self.values.get(2));
        let step = TAU * 440. * (f64::from(self.note + 12 * octave - 69) / 12.).exp2() / 44100.;
        let fall = (-1. / (44100. * (0.01 + release))).exp();
        let (left, right) = b.output.both_mut();
        for (l, r) in left.iter_mut().zip(right) {
            self.loud = if self.held {
                self.loud + (1. - self.loud) * 0.01
            } else {
                self.loud * fall
            };
            *l = (self.phase.sin() * self.loud * level * 0.5) as f32;
            *r = *l;
            self.phase = (self.phase + step) % TAU;
        }
    }
}

struct Gain(Arc<Values>);

impl Sound for Gain {
    fn process(&mut self, b: &mut Block) {
        self.0.take(b);
        for side in 0..2 {
            for (to, from) in b.output[side].iter_mut().zip(&b.input[side]) {
                *to = from * self.0.get(0);
            }
        }
    }
}

struct Octave(Arc<Values>);

impl Sound for Octave {
    fn process(&mut self, b: &mut Block) {
        self.0.take(b);
        let shift = SHIFTS[(self.0.get(0) * 2.).round() as usize];
        for m in &b.events {
            if let &[kind @ 0x80..=0x9F, note, velocity] = m.bytes() {
                b.midi.send(m.at, m.bytes());
                if let Ok(note @ 0..=127) = u8::try_from(i32::from(note) + shift) {
                    b.midi.send(m.at, &[kind, note, velocity]);
                }
            }
        }
    }
}

struct Example;

impl Provider for Example {
    fn open(&self, c: &Class) -> io::Result<(Box<dyn Sound>, Box<dyn State>)> {
        let values = Values::new(c);
        let saved = Box::new(Saved(values.clone()));
        let sound: Box<dyn Sound> = match c.id.as_str() {
            "sine" => Box::new(Sine {
                values,
                note: 69,
                held: false,
                phase: 0.,
                loud: 0.,
            }),
            "gain" => Box::new(Gain(values)),
            _ => Box::new(Octave(values)),
        };
        Ok((sound, saved))
    }
}

fn main() -> io::Result<()> {
    let mut c = Config::new("ldexample", "PushHackExample", "Push Hack Example");
    let mut stats = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "-stats" {
            stats = true;
            continue;
        }
        let to = args.next().unwrap_or_default().into();
        match a.as_str() {
            "-vst3" => c.plugins = to,
            "-socket" => c.socket = to,
            "-racks" => c.racks = to,
            "-memory" => c.memory = to,
            _ => return Err(io::Error::other(format!("what is {a}?"))),
        }
    }
    let server = start(&c, classes(), Example)?;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if stats {
            println!("{}", server.devices());
        }
    }
}
