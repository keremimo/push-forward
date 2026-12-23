//! Does a real kernel take our bytes, and give them back as we read them?
//!
//!   seqcheck                    sends to itself: two ports of its own, nobody can subscribe to them.
//!                               Never sends to Push or Live
//!   seqcheck --listen SECONDS   listens to Push's two ports and counts. Sends nothing
//!
//! Waits until 30 s after power on (USB-A). Ends with 0: all right, 1: not, 2: no sequencer here.
#![forbid(unsafe_code)]

use push_midi::kernel::{
    Buffer, Client, Kernel, MIDI_APP, READ, Read, Request, WRITE, Woken, listen_on, out_from,
};
use push_midi::{
    Addr, Event, Got, Names, Out, Settled, Source, Stop, buttons, events, kind, listen,
    wait_settled,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::process::ExitCode;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let seconds: Option<u32> = match args[..] {
        [] => None,
        ["--listen", s] if s.parse::<u32>().is_ok() => s.parse().ok(),
        _ => {
            eprintln!("usage: seqcheck [--listen SECONDS]");
            return ExitCode::from(1);
        }
    };
    let s = wait_settled();
    if let Err(e) = Client::open(s.kernel()) {
        eprintln!("no sequencer here: /dev/snd/seq: {e}");
        return ExitCode::from(2);
    }
    let result = match seconds {
        None => send_to_self(&s),
        Some(n) => count(&s, Duration::from_secs(u64::from(n))),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

// ---- to itself

const KINDS: [u8; 13] = [
    kind::NOTE_ON,
    kind::NOTE_OFF,
    kind::KEY_PRESS,
    kind::CONTROLLER,
    kind::PROGRAM,
    kind::CHANNEL_PRESS,
    kind::PITCH_BEND,
    kind::SONG_POS,
    kind::START,
    kind::CONTINUE,
    kind::STOP,
    kind::CLOCK,
    kind::SENSING,
];

/// An event as text. Only fields that the type has: others hold anything.
fn show(e: &Event) -> String {
    match e {
        Event::SysEx { bytes, .. } => format!("SysEx, {} bytes: {bytes:02x?}", bytes.len()),
        Event::Fixed { kind, data, .. } => {
            let fields = match *kind {
                kind::NOTE_ON | kind::NOTE_OFF | kind::KEY_PRESS => &data[..3],
                kind::CONTROLLER => &data[4..],
                kind::PROGRAM | kind::CHANNEL_PRESS | kind::PITCH_BEND | kind::SONG_POS => {
                    &data[8..]
                }
                _ => &[],
            };
            let channel = if *kind < 20 { data[0] } else { 0 };
            format!("type {kind}, channel {channel}, {fields:?}")
        }
    }
}

/// All that arrives until nothing comes for 200 ms.
fn arrived<K: Kernel>(c: &Client<K>, from: Addr, stop: &Stop) -> io::Result<Vec<String>> {
    let mut buf = Buffer::new();
    let mut got = Vec::new();
    while c.wait(stop, Duration::from_millis(200)) == Woken::Data {
        let bytes = match c.read(&mut buf, true)? {
            Read::Bytes(b) => b,
            Read::Overrun => {
                got.push("events lost".into());
                continue;
            }
            Read::Empty | Read::Again => continue,
        };
        for e in events(bytes) {
            let (Event::Fixed { from: f, .. } | Event::SysEx { from: f, .. }) = e;
            if f == from {
                got.push(show(&e)); // others: the kernel's news about ports
            }
        }
    }
    Ok(got)
}

fn send_to_self(s: &Settled) -> io::Result<bool> {
    let stop = Stop::new()?;
    // no SUBS_READ, no SUBS_WRITE: Live and others cannot subscribe
    let mut a = Client::open(s.kernel())?;
    a.set_name("Push MIDI check")?;
    a.create_port("Check Out", READ, MIDI_APP)?;
    let mut b = Client::open(s.kernel())?;
    b.set_name("Push MIDI check")?;
    b.create_port("Check In", WRITE, MIDI_APP)?;
    let (from, to) = (a.addr(), b.addr());
    let out = out_from(a);
    println!("{from:?} sends to {to:?}");
    let mut good = true;
    let mut check = |what: &str, want: &[String]| -> io::Result<()> {
        let got = arrived(&b, from, &stop)?;
        let same = got == want;
        good &= same;
        println!(
            "{}  {what}: {} events",
            if same { "ok " } else { "BAD" },
            got.len()
        );
        if !same {
            println!("  sent {want:#?}\n  came {got:#?}");
        }
        Ok(())
    };
    let button = |value: u8| {
        let data = [0, 0, 0, 0, buttons::CC_SHIFT, 0, 0, 0, value, 0, 0, 0];
        show(&Event::Fixed {
            kind: kind::CONTROLLER,
            from,
            data,
        })
    };
    let press = |value: u8| out.cc(to, 0, buttons::CC_SHIFT, value.into());

    let mut want = Vec::new();
    for (i, kind) in KINDS.into_iter().enumerate() {
        let data = [i as u8, 60, 100, 0, 7, 0, 0, 0, 1 + i as u8, 2, 0, 0];
        out.event(to, kind, &data)?;
        want.push(show(&Event::Fixed { kind, from, data }));
    }
    check("each type", &want)?;

    out.note(to, 3, 36, 127)?;
    out.cc(to, 15, 102, -1)?;
    let mut data = [3, 36, 127, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    want = vec![show(&Event::Fixed {
        kind: kind::NOTE_ON,
        from,
        data,
    })];
    data = [15, 0, 0, 0, 102, 0, 0, 0, 255, 255, 255, 255];
    want.push(show(&Event::Fixed {
        kind: kind::CONTROLLER,
        from,
        data,
    }));
    check("note and controller", &want)?;

    want.clear();
    for n in [1, 10, 28, 29, 300] {
        let mut bytes: Vec<u8> = (0..n).map(|i| (i % 128) as u8).collect();
        bytes[0] = 0xF0;
        if n > 1 {
            bytes[n - 1] = 0xF7;
        }
        press(127)?;
        out.sysex(to, &bytes)?;
        press(0)?;
        let sysex = show(&Event::SysEx {
            from,
            bytes: &bytes,
        });
        want.extend([button(127), sysex, button(0)]);
    }
    check("buttons around SysEx, all in one read", &want)?;

    // more than the kernel keeps: it drops all, and we read on
    let refused = (0..300).filter(|_| press(127).is_err()).count();
    check("300 at once, all dropped", &["events lost".into()])?;
    println!("     {refused} of them were refused when sent");
    press(0)?;
    check("a button after that", &[button(0)])?;

    // Length type 0x0C means nothing. Refused or not: the button behind it must arrive
    let mut c = Client::open(s.kernel())?;
    c.create_port("Check Odd", READ, MIDI_APP)?;
    let mut odd = [0; 28];
    (odd[0], odd[1], odd[3], odd[16]) = (kind::CONTROLLER, 0x0C, 253, 28);
    let me = c.addr();
    odd[12..16].copy_from_slice(&[me.client, me.port, to.client, to.port]);
    let refused = c.write(&odd).err();
    press(0)?;
    check("a button after an odd length type", &[button(0)])?;
    println!("     the odd one, when sent: {refused:?}");

    good &= loss_is_noticed(s, &out, from)?;
    println!("{}", if good { "all right" } else { "NOT right" });
    Ok(good)
}

/// The kernel, but `listen` hears only what is sent to it: it subscribes to nobody, nobody can
/// subscribe to it, and the list is empty. So `Connected` comes again only when events were lost.
#[derive(Clone)]
struct Alone<K> {
    kernel: K,
    port: Sender<Seen>,
}

enum Seen {
    Port(Addr),
    Connected,
    Lost,
    Event(String),
}

impl<K: Kernel> Kernel for Alone<K> {
    type File = K::File;
    fn open(&self, path: &str) -> io::Result<K::File> {
        self.kernel.open(path)
    }
    fn ioctl(&self, file: &K::File, request: Request, bytes: &mut [u8]) -> io::Result<()> {
        match request {
            Request::SubscribePort => return Ok(()),
            Request::CreatePort => bytes[68..72].copy_from_slice(&WRITE.to_le_bytes()),
            _ => {}
        }
        self.kernel.ioctl(file, request, bytes)?;
        if request == Request::CreatePort {
            let (client, port) = (bytes[0], bytes[1]);
            let _ = self.port.send(Seen::Port(Addr { client, port }));
        }
        Ok(())
    }
    fn no_block(&self, file: &K::File) -> io::Result<()> {
        self.kernel.no_block(file)
    }
    fn read(&self, file: &K::File, buf: &mut [u8]) -> io::Result<usize> {
        self.kernel.read(file, buf)
    }
    fn write(&self, file: &K::File, bytes: &[u8]) -> io::Result<()> {
        self.kernel.write(file, bytes)
    }
    fn wait(&self, file: Option<&K::File>, stop: &Stop, time: Duration) -> Woken {
        self.kernel.wait(file, stop, time)
    }
    fn list(&self) -> String {
        String::new()
    }
    fn now(&self) -> Duration {
        self.kernel.now()
    }
}

/// Nothing waits, and a SysEx is too large for the kernel. `listen` must say so without another
/// event, and the next button must come.
fn loss_is_noticed<K: Kernel>(s: &Settled, out: &Out<K>, from: Addr) -> io::Result<bool> {
    let (tell, seen) = channel();
    let kernel = Alone {
        kernel: s.kernel(),
        port: tell.clone(),
    };
    let stop = Stop::new()?;
    let me = Names {
        client: Some("Push MIDI check"),
        port: "Check Listen",
    };
    std::thread::scope(|t| {
        t.spawn(|| {
            listen_on(&kernel, me, Source::Fixed(from), &stop, |got| {
                let _ = tell.send(match got {
                    Got::Connected { .. } => Seen::Connected,
                    Got::Lost => Seen::Lost,
                    Got::Event(e) => Seen::Event(show(&e)),
                });
            });
        });
        let next = |secs| seen.recv_timeout(Duration::from_secs(secs)).ok();
        let good = (|| {
            let (Some(Seen::Port(to)), Some(Seen::Connected)) = (next(2), next(2)) else {
                println!("BAD  the listener did not start");
                return false;
            };
            let refused = out.sysex(to, &[0; 199 * 28 + 1]).err();
            let start = Instant::now();
            let noticed = matches!(next(6), Some(Seen::Connected));
            let after = start.elapsed().as_secs_f32();
            println!(
                "{}  SysEx too large, nothing waits: {} after {after:.1} s (sent: {refused:?})",
                if noticed { "ok " } else { "BAD" },
                if noticed { "noticed" } else { "NOT noticed" },
            );
            let data = [0, 0, 0, 0, buttons::CC_SHIFT, 0, 0, 0, 0, 0, 0, 0];
            let button = show(&Event::Fixed {
                kind: kind::CONTROLLER,
                from,
                data,
            });
            let sent = out.cc(to, 0, buttons::CC_SHIFT, 0);
            let came = sent.is_ok() && matches!(next(2), Some(Seen::Event(e)) if e == button);
            println!("{}  the button after it", if came { "ok " } else { "BAD" });
            noticed && came
        })();
        stop.stop();
        Ok(good)
    })
}

// ---- Push's ports

#[derive(Default)]
struct Count {
    connected: u32,
    lost: u32,
    kinds: BTreeMap<u8, u32>,
    held: BTreeSet<u8>, // buttons
}

fn count(s: &Settled, time: Duration) -> io::Result<bool> {
    let stop = Stop::new()?;
    let ports = [
        (
            "Ableton Push 3 Live Port",
            "Check Live Port",
            Some(Addr {
                client: 16,
                port: 0,
            }),
        ),
        ("Ableton Internal Output", "Check Lights", None),
    ];
    let one = |(name, port, or)| {
        let mut n = Count::default();
        let me = Names {
            client: Some("Push MIDI check"),
            port,
        };
        listen(s, me, Source::Named { name, or }, &stop, |got| match got {
            Got::Connected { .. } => {
                n.connected += 1;
                n.held.clear();
            }
            Got::Lost => n.lost += 1,
            Got::Event(Event::SysEx { .. }) => *n.kinds.entry(kind::SYSEX).or_default() += 1,
            Got::Event(Event::Fixed { kind, data, .. }) => {
                *n.kinds.entry(kind).or_default() += 1;
                let (cc, value) = (data[4], data[8]);
                if kind == kind::CONTROLLER && !buttons::is_encoder(cc) {
                    if value == 0 {
                        n.held.remove(&cc)
                    } else {
                        n.held.insert(cc)
                    };
                }
            }
        });
        (name, n)
    };
    println!("listening for {} s", time.as_secs());
    let counts: Vec<_> = std::thread::scope(|t| {
        let threads = ports.map(|p| t.spawn(move || one(p)));
        std::thread::sleep(time);
        stop.stop();
        threads.into_iter().map(|t| t.join()).collect()
    });
    let mut good = true;
    for c in counts {
        let Ok((name, n)) = c else {
            println!("a listener ended with a panic");
            good = false;
            continue;
        };
        good &= n.connected > 0;
        println!("{name}: connected {} times, lost {}", n.connected, n.lost);
        for (kind, number) in &n.kinds {
            println!("  type {kind}: {number}");
        }
        println!("  controllers that are not 0 now: {:?}", n.held);
    }
    Ok(good)
}
