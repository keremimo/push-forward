//! MIDI of the Push: what comes in from its buttons and pads, what we send to its lights, and the last
//! events for the web page. As Go's midi.go.

use super::{Push, lock};
use push_midi::buttons::*;
use push_midi::{Addr, Caps, Event, Got, Names, Out, Port, Source, Stop, find, kind, listen, raw};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Buttons, pads and lights of the Push.
pub const LIVE_PORT: &str = "Ableton Push 3 Live Port";
/// Push3's own input, where the buttons enter the app.
const APP_INPUT: &str = "Ableton Internal Input";
/// Until the list of ports says something else.
const DEFAULT: Addr = Addr {
    client: 16,
    port: 0,
};

/// Events that the web page can ask for.
pub const RING: usize = 256;
const DEBOUNCE: Duration = Duration::from_millis(500);

/// Where we send to. Tests have their own.
pub trait Wire: Send + Sync {
    fn event(&self, to: Addr, kind: u8, data: &[u8; 12]) -> io::Result<()>;
    fn sysex(&self, to: Addr, bytes: &[u8]) -> io::Result<()>;
}

impl Wire for Out {
    fn event(&self, to: Addr, kind: u8, data: &[u8; 12]) -> io::Result<()> {
        Out::event(self, to, kind, data)
    }
    fn sysex(&self, to: Addr, bytes: &[u8]) -> io::Result<()> {
        Out::sysex(self, to, bytes)
    }
}

pub struct Midi {
    wire: OnceLock<Box<dyn Wire>>,
    target: Mutex<Target>,
    /// On, and where to.
    pub forward: Mutex<(bool, Addr)>,
    ring: Mutex<Ring>,
    /// Number of the next event, for who waits for one.
    pub news: watch::Sender<u32>,
    online: AtomicBool,
    start: Instant,
    palette: (SyncSender<Vec<u8>>, Mutex<Receiver<Vec<u8>>>),
    chords: Mutex<Chords>,
}

struct Target {
    addr: Addr,
    /// false: the user chose a port.
    auto: bool,
    stop: Option<Arc<Stop>>,
}

#[derive(Default)]
struct Ring {
    all: Vec<Seen>,
    next: u32,
}

#[derive(Default)]
struct Chords {
    held: HashSet<u8>,
    fired: HashMap<&'static str, Instant>,
}

/// One line of the monitor.
#[derive(Clone)]
pub struct Seen {
    ms: u64,
    dir: &'static str,
    len: usize,
    pub data: Vec<u8>,
    /// None: made from `data` when somebody looks.
    text: Option<String>,
}

impl Seen {
    pub fn decoded(&self) -> String {
        self.text
            .clone()
            .unwrap_or_else(|| super::decode::text(&self.data))
    }

    pub fn dir(&self) -> &'static str {
        self.dir
    }

    pub fn json(&self) -> Value {
        json!({
            "ts_ms": self.ms,
            "dir": self.dir,
            "len": self.len,
            "data": self.data,
            "decoded": self.decoded(),
        })
    }
}

/// Two buttons held together.
pub struct Chord {
    pub name: &'static str,
    pub ccs: [u8; 2],
    /// The same in base64: so the page gets them
    pub ccs_text: &'static str,
    pub about: &'static str,
    act: fn(&Arc<Push>),
}

pub const CHORDS: [Chord; 2] = [
    Chord {
        name: "intercept_toggle",
        ccs: [CC_SHIFT, CC_SETTINGS],
        ccs_text: "MR4=",
        about: "Toggle MIDI intercept",
        act: Push::toggle_intercept,
    },
    Chord {
        name: "browser_open",
        ccs: [CC_SHIFT, CC_SET],
        ccs_text: "MVA=",
        about: "Open preset browser (Shadow UI Browse tab)",
        act: Push::toggle_browser,
    },
];

impl Midi {
    pub fn new() -> Midi {
        let (send, receive) = sync_channel(8);
        Midi {
            wire: OnceLock::new(),
            target: Mutex::new(Target {
                addr: DEFAULT,
                auto: true,
                stop: None,
            }),
            forward: Mutex::new((
                false,
                Addr {
                    client: 16,
                    port: 2,
                },
            )),
            ring: Mutex::default(),
            news: watch::Sender::new(0),
            online: AtomicBool::new(false),
            start: Instant::now(),
            palette: (send, Mutex::new(receive)),
            chords: Mutex::default(),
        }
    }

    pub fn set_wire(&self, wire: Box<dyn Wire>) {
        let _ = self.wire.set(wire);
    }

    pub fn online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }

    // ---- the last events

    fn add(&self, dir: &'static str, len: usize, data: Vec<u8>, text: Option<String>) {
        let seen = Seen {
            ms: self.start.elapsed().as_millis() as u64,
            dir,
            len,
            data,
            text,
        };
        let next = {
            let mut ring = lock(&self.ring);
            let at = ring.next as usize % RING;
            if at < ring.all.len() {
                ring.all[at] = seen;
            } else {
                ring.all.push(seen);
            }
            ring.next = ring.next.wrapping_add(1);
            ring.next
        };
        if self.news.receiver_count() > 0 {
            self.news.send_replace(next);
        }
    }

    pub fn say(&self, dir: &'static str, len: usize, data: Vec<u8>, text: String) {
        self.add(dir, len, data, Some(text));
    }

    /// The last `n`, oldest first, and the number of the next one.
    pub fn last(&self, n: usize) -> (Vec<Seen>, u32) {
        let ring = lock(&self.ring);
        let n = n.min(ring.all.len());
        let next = ring.next as usize;
        let all = (next - n..next).map(|i| ring.all[i % RING].clone());
        (all.collect(), ring.next)
    }

    /// From number `from` on.
    pub fn since(&self, from: u32) -> (Vec<Seen>, u32) {
        let next = lock(&self.ring).next;
        self.last(next.wrapping_sub(from) as usize)
    }

    // ---- out

    pub fn target(&self) -> Addr {
        lock(&self.target).addr
    }

    fn wire(&self) -> io::Result<&dyn Wire> {
        let wire = self.wire.get().map(|w| &**w);
        wire.ok_or_else(|| io::Error::new(ErrorKind::NotConnected, "midi_out not initialized"))
    }

    pub fn cc_to(&self, to: Addr, ch: u8, cc: u8, value: u8) -> io::Result<()> {
        let data = [ch, 0, 0, 0, cc, 0, 0, 0, value, 0, 0, 0];
        self.wire()?.event(to, kind::CONTROLLER, &data)
    }

    pub fn note_to(&self, to: Addr, ch: u8, note: u8, velocity: u8) -> io::Result<()> {
        let data = [ch, note, velocity, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        self.wire()?.event(to, kind::NOTE_ON, &data)
    }

    /// To the Push. `ch` from 0.
    pub fn cc(&self, ch: u8, cc: u8, value: u8) -> io::Result<()> {
        self.cc_to(self.target(), ch, cc, value)
    }

    pub fn note(&self, ch: u8, note: u8, velocity: u8) -> io::Result<()> {
        self.note_to(self.target(), ch, note, velocity)
    }

    /// The 128 colours, as the Push has them. Up to 13 s.
    pub fn palette(&self) -> Result<Vec<[u16; 5]>, String> {
        let answers = lock(&self.palette.1);
        while answers.try_recv().is_ok() {}
        let ask = |i: u8| {
            let query = [&super::decode::PALETTE[..], &[i, 0xF7]].concat();
            let sent = self.wire().and_then(|w| w.sysex(self.target(), &query));
            sent.map_err(|e| format!("send query {i}: {e}"))?;
            let answer = answers.recv_timeout(Duration::from_millis(100));
            let answer = answer.map_err(|_| format!("timeout waiting for palette entry {i}"))?;
            super::decode::palette(&answer).ok_or(format!("parse response {i}: too short"))
        };
        (0..128).map(ask).collect()
    }

    /// The user chose a port to listen to.
    pub fn subscribe(&self, to: Addr) {
        let mut target = lock(&self.target);
        target.addr = to;
        target.auto = false;
        if let Some(stop) = &target.stop {
            stop.stop();
        }
        super::log!(
            "midi: subscribe target changed to {}:{}",
            to.client,
            to.port
        );
    }

    fn release(&self, cc: u8) {
        lock(&self.chords).held.remove(&cc);
    }

    /// The chords that are complete now.
    fn press(&self, cc: u8) -> Vec<&'static Chord> {
        let mut chords = lock(&self.chords);
        chords.held.insert(cc);
        let now = Instant::now();
        let mut fire = Vec::new();
        for chord in &CHORDS {
            let held = chord.ccs.iter().all(|c| chords.held.contains(c));
            let just = |t: &Instant| now.duration_since(*t) < DEBOUNCE;
            if held && !chords.fired.get(chord.name).is_some_and(just) {
                chords.fired.insert(chord.name, now);
                fire.push(chord);
            }
        }
        fire
    }
}

impl Push {
    /// Listens until the program ends. In a thread of its own.
    pub(super) fn read_midi(self: &Arc<Self>, settled: &push_midi::Settled) {
        let me = Names {
            client: Some("Push Manager"),
            port: "Push Manager In",
        };
        loop {
            let stop = match Stop::new() {
                Ok(stop) => Arc::new(stop),
                Err(e) => return super::log!("midi: {e}"),
            };
            let source = {
                let mut target = lock(&self.midi.target);
                target.stop = Some(stop.clone());
                match target.auto {
                    true => Source::Named {
                        name: LIVE_PORT,
                        or: Some(target.addr),
                    },
                    false => Source::Fixed(target.addr),
                }
            };
            listen(settled, me, source, &stop, |got| self.heard(got));
            self.midi.online.store(false, Ordering::Relaxed);
        }
    }

    /// In the thread that reads: must not wait.
    pub(super) fn heard(self: &Arc<Self>, got: Got) {
        match got {
            Got::Connected { from } => {
                let mut target = lock(&self.midi.target);
                if target.auto {
                    target.addr = from;
                }
                drop(target);
                self.midi.online.store(true, Ordering::Relaxed);
                // a button let go meanwhile was not heard
                lock(&self.midi.chords).held.clear();
                self.desk.forget_buttons();
            }
            Got::Lost => self.midi.online.store(false, Ordering::Relaxed),
            Got::Event(Event::SysEx { bytes, .. }) => {
                if self.power.hear(bytes, Instant::now()) {
                    self.surface_soon(|s, io| s.power_press(io));
                }
                if super::decode::is_palette(bytes) {
                    let _ = self.midi.palette.0.try_send(bytes.to_vec());
                }
                self.emit(bytes);
            }
            Got::Event(Event::Fixed { kind, data, .. }) => self.fixed(kind, &data),
        }
    }

    fn emit(&self, bytes: &[u8]) {
        self.midi.add("IN", bytes.len(), bytes.to_vec(), None);
    }

    pub(super) fn fixed(self: &Arc<Self>, kind: u8, data: &[u8; 12]) {
        let shown = raw(kind, data);
        if let Some(bytes) = &shown {
            self.emit(bytes);
        }
        match kind {
            kind::NOTE_ON => {
                let [ch, note, velocity, ..] = *data;
                self.remap("note", ch, note, velocity);
                self.surface_pad(note, velocity); // Home's row of pads, while Home is open
            }
            kind::NOTE_OFF => self.remap("note", data[0], data[1], 0),
            kind::CONTROLLER => {
                if let Some([_, cc, value]) = shown.as_deref() {
                    match data[0] {
                        0 => self.button(0, *cc, *value),
                        // a finger on a pad says where it is, on a channel of its own (MPE), with the
                        // number of knob 4: that is no button and no knob
                        channel => self.remap("cc", channel, *cc, *value),
                    }
                }
            }
            _ => {}
        }
        if kind != kind::SENSING {
            let (on, to) = *lock(&self.midi.forward);
            if let (true, Ok(wire)) = (on, self.midi.wire()) {
                let _ = wire.event(to, kind, data);
            }
        }
    }

    pub(super) fn button(self: &Arc<Self>, ch: u8, cc: u8, value: u8) {
        self.remap("cc", ch, cc, value);
        // Home first: its gesture, and each press while it is open. What it takes, nobody else gets
        let took = self.surface_cc(cc, value);
        if self.list.active() && !took {
            self.list.key(self, cc, value);
        }
        if value == 0x7F {
            self.track_mode(cc);
            let chords = self.midi.press(cc);
            // another program has screen and buttons (Mixxx), or Home, or an app
            let free = !self.direct() && self.surface_outside();
            if !chords.is_empty() && free {
                for chord in chords {
                    self.later(chord.act);
                }
            }
            self.light_button(cc, true);
        } else if value == 0 {
            self.midi.release(cc);
            self.light_button(cc, false);
        }
    }

    fn toggle_intercept(self: &Arc<Self>) {
        self.settle_with(Some(CC_SETTINGS)); // else Live thinks that both are held
        let on = self.filter().is_some_and(|f| {
            let on = !f.on();
            f.set(on, f.pass());
            on
        });
        super::log!("midi chord: intercept_toggle, enabled={on}");
        self.midi
            .say("CHORD", 0, Vec::new(), format!("intercept_toggle:{on}"));
        if on {
            self.clear_lights(CC_SETTINGS);
            self.list_start();
        } else {
            self.list_stop();
        }
    }

    fn toggle_browser(self: &Arc<Self>) {
        let filter = self.filter();
        if let Some(f) = filter.filter(|f| f.on()) {
            f.set(false, f.pass());
            super::log!("midi chord: browser_open, intercept off");
            self.list_stop();
            return;
        }
        self.settle_with(Some(CC_SET));
        if let Some(f) = filter {
            f.set(true, f.pass());
        }
        super::log!("midi chord: browser_open, intercept on");
        self.clear_lights(CC_SETTINGS);
        self.list_start();
        self.list_open("browser");
    }

    /// As if the user pressed this button, for Live only. false: it did not go out.
    pub(super) fn press_for_live(&self, cc: u8) -> bool {
        let Some(to) = self.app_input() else {
            return false;
        };
        let press = |value| self.midi.cc_to(to, 0, cc, value);
        press(127).and_then(|()| press(0)).is_ok()
    }

    /// Push3's own input. None: it does not run.
    pub(super) fn app_input(&self) -> Option<Addr> {
        let caps = Caps {
            read: false,
            write: true,
        };
        let ports = (self.at.ports)().unwrap_or_default();
        find(&ports, APP_INPUT, caps).map(|p| p.addr)
    }

    /// Ports to read from, or to write to.
    pub(super) fn midi_ports(&self, write: bool) -> io::Result<Vec<Port>> {
        let mut all = (self.at.ports)()?;
        all.retain(|p| if write { p.caps.write } else { p.caps.read });
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::tests::push;

    #[test]
    fn a_finger_on_a_pad_is_no_button() {
        let (p, _part) = push();
        let controller = |channel: u8, number: u8, value: u8| {
            let data = [channel, 0, 0, 0, number, 0, 0, 0, value, 0, 0, 0];
            p.fixed(kind::CONTROLLER, &data);
        };
        // a finger at the top of its pad, on its own channel (MPE): the number of knob 4, as far as it goes
        controller(3, CC_ENCODER_4, 127);
        assert!(lock(&p.midi.chords).held.is_empty());
        // a button, on the channel of the buttons
        controller(0, CC_SHIFT, 127);
        assert!(lock(&p.midi.chords).held.contains(&CC_SHIFT));
        controller(0, CC_SHIFT, 0);
        assert!(lock(&p.midi.chords).held.is_empty());
    }
}
