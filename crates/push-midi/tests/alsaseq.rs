//! The tests that the Go code of before had, and the new rules of the plan.

mod fake;

use fake::Fake;
use push_midi::kernel::{Client, Request, listen_all_on, listen_on, open_on, settle_time};
use push_midi::{
    Addr, Caps, Event, Got, Names, Source, Stop, events, find, kind, parse_ports, raw, subscribed,
};

const LIVE: &str = "Ableton Push 3 Live Port";
const LIVE_PORT: Addr = Addr {
    client: 16,
    port: 0,
};

fn fixed(kind: u8, cc: u8, value: u8) -> Vec<u8> {
    let mut e = vec![0; 28];
    (e[0], e[12], e[20], e[24]) = (kind, 16, cc, value);
    e
}

fn payload(n: usize) -> Vec<u8> {
    let mut p = vec![0x11; n];
    (p[0], p[n - 1]) = (0xF0, 0xF7);
    p
}

/// As it is sent: no filling.
fn sysex(p: &[u8]) -> Vec<u8> {
    let mut e = fixed(kind::SYSEX, 0, 0);
    e[1] = 4;
    e[16..20].copy_from_slice(&(p.len() as u32).to_le_bytes());
    e.extend(p);
    e
}

fn ccs(buf: &[u8]) -> Vec<u8> {
    events(buf)
        .filter_map(|e| match e {
            Event::Fixed { data, .. } => Some(data[4]),
            Event::SysEx { .. } => None,
        })
        .collect()
}

#[test]
fn types_are_those_of_the_kernel() {
    use kind::*;
    let have = [
        NOTE_ON,
        NOTE_OFF,
        KEY_PRESS,
        CONTROLLER,
        PROGRAM,
        CHANNEL_PRESS,
        PITCH_BEND,
        SONG_POS,
        START,
        CONTINUE,
        STOP,
        CLOCK,
        SENSING,
        SYSEX,
    ];
    let want = [6, 7, 8, 10, 11, 12, 13, 20, 30, 31, 32, 36, 42, 130];
    assert_eq!(have, want);
}

#[test]
fn request_numbers_fit_the_sizes() {
    let ioc = |dir: u32, nr: u32, size: u32| dir << 30 | size << 16 | u32::from(b'S') << 8 | nr;
    let (r, w) = (2, 1);
    for (request, want) in [
        (Request::ClientId, ioc(r, 0x01, 4)),
        (Request::GetClientInfo, ioc(r | w, 0x10, 188)),
        (Request::SetClientInfo, ioc(w, 0x11, 188)),
        (Request::CreatePort, ioc(r | w, 0x20, 168)),
        (Request::SubscribePort, ioc(w, 0x30, 80)),
    ] {
        assert_eq!(request.number(), want);
    }
}

/// The kernel leaves old bytes in the filling. Buttons behind it must arrive.
#[test]
fn events_behind_a_sysex() {
    for n in [10, 28, 29] {
        for fill in [0, 0xFF] {
            let mut b = sysex(&payload(n));
            b.resize(b.len().next_multiple_of(28), fill);
            b.extend(fixed(kind::CONTROLLER, 49, 0));
            b.extend(fixed(kind::CONTROLLER, 85, 127));
            assert_eq!(ccs(&b), [49, 85], "{n} bytes, filling {fill}");
            let first = events(&b).next();
            let from = LIVE_PORT;
            assert_eq!(
                first,
                Some(Event::SysEx {
                    from,
                    bytes: &payload(n)
                })
            );
        }
    }
}

#[test]
fn sysex_at_the_end() {
    let b = sysex(&payload(10));
    assert_eq!(events(&b).count(), 1); // without filling
    assert_eq!(events(&b[..b.len() - 1]).count(), 0); // cut
}

/// Old bytes stand where the type has no field.
#[test]
fn only_fields_of_the_type_count() {
    let mut d = [0xEE; 12];
    d[0] = 0;
    d[8..].copy_from_slice(&5_i32.to_le_bytes());
    assert_eq!(&*raw(kind::PROGRAM, &d).unwrap(), [0xC0, 5]);
    assert_eq!(&*raw(kind::CHANNEL_PRESS, &d).unwrap(), [0xD0, 5]);
    assert_eq!(&*raw(kind::PITCH_BEND, &d).unwrap(), [0xE0, 5, 64]);
    d[1..3].copy_from_slice(&[60, 99]);
    assert_eq!(&*raw(kind::NOTE_ON, &d).unwrap(), [0x90, 60, 99]);
}

/// Bytes from outside: no panic, whatever they are.
#[test]
fn random_input() {
    let mut seed = 20_261_223_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut count = 0;
    for _ in 0..100_000 {
        let mut b: Vec<u8> = (0..next() % 300).map(|_| next() as u8).collect();
        for at in (16..b.len().saturating_sub(4)).step_by(28) {
            if next() % 2 == 0 {
                b[at + 1..at + 4].fill(0); // a length that can fit
            }
        }
        for e in events(&b) {
            count += 1;
            if let Event::Fixed { kind, data, .. } = e {
                assert!(raw(kind, &data).is_none_or(|r| (1..=3).contains(&r.len())));
            }
        }
    }
    println!("{count} events");
    let words = [
        "Client ",
        "Port ",
        "16",
        "300",
        "-1",
        " : ",
        "\"",
        "(",
        ")",
        "RWe",
        "\n",
        "Connecting To:",
        "16:0",
        ",",
        "[",
        "é",
        " ",
        "99999999999999999999",
    ];
    for _ in 0..20_000 {
        let text: String = (0..next() % 40)
            .map(|_| words[next() as usize % words.len()])
            .collect();
        parse_ports(&text);
        subscribed(&text, LIVE_PORT, LIVE_PORT);
    }
}

#[test]
fn names_need_the_right_way() {
    let ports = parse_ports("Client 5 : \"C\"\n Port 0 : \"In\" (-We-)\n Port 1 : \"In\" (RWe-)\n");
    let at = |read, write| find(&ports, "In", Caps { read, write }).map(|p| p.addr.port);
    assert_eq!((at(false, false), at(false, true)), (Some(0), Some(0)));
    assert_eq!((at(true, false), at(true, true)), (Some(1), Some(1)));
}

/// Lines without a number, tried with Go: the number before them stays.
#[test]
fn odd_numbers_in_a_list() {
    for (head, want) in [
        ("Client 16 : \"P\"\nClient x\nPort 0", true),
        ("Client 16\nPort 0\nPort x", true),
        ("Client +16x\nPort  0y", true),
        ("Client 16\nPort 0\nClient - 5", false),
        ("Client 1616\nPort 0", false),
    ] {
        let to = Addr { client: 5, port: 1 };
        let text = format!("{head}\nConnecting To: 5:1");
        assert_eq!(subscribed(&text, LIVE_PORT, to), want, "{head}");
    }
}

const ME: Names = Names {
    client: None,
    port: "In",
};
const NAMED: Source = Source::Named {
    name: LIVE,
    or: Some(LIVE_PORT),
};

/// With the Live Port on this client.
fn push(client: u8) -> Fake {
    let k = Fake::new();
    k.port(Addr { client, port: 0 }, LIVE, "RWeX");
    k
}

/// What the caller gets, with the time.
fn listen(k: &Fake, source: Source) -> Vec<String> {
    let mut got = Vec::new();
    listen_on(k, ME, source, &Stop::new().unwrap(), |g| {
        let now = k.state().now;
        got.push(match g {
            Got::Connected { from } => format!("{now} {}:{}", from.client, from.port),
            Got::Event(Event::Fixed { data, .. }) => format!("{now} cc {} {}", data[4], data[8]),
            Got::Event(Event::SysEx { bytes, .. }) => format!("{now} sysex {}", bytes.len()),
            Got::Lost => format!("{now} lost"),
        });
    });
    got
}

fn button(value: u8) -> Vec<u8> {
    fixed(kind::CONTROLLER, 49, value)
}

#[test]
fn error_while_reading() {
    let k = push(16);
    k.step(1000, |k| k.plan("read", &[4, 19]));
    k.step(7000, |k| k.send(&button(0)));
    assert_eq!(
        listen(&k, NAMED),
        ["0 16:0", "1000 lost", "6000 16:0", "7000 cc 49 0"]
    );
}

/// M3: the Live Port comes back with the same number, but nobody listens to it.
#[test]
fn same_number_without_connection() {
    let k = push(16);
    k.step(6000, |k| k.port(LIVE_PORT, LIVE, "RWeX"));
    k.step(7000, |k| k.send(&button(127))); // nobody hears it
    k.step(11_000, |k| k.send(&button(0)));
    assert_eq!(listen(&k, NAMED), ["0 16:0", "10000 16:0", "11000 cc 49 0"]);
}

/// The list does not show our connection, the kernel says EBUSY: it is there.
#[test]
fn connection_not_in_the_list() {
    let k = push(16);
    k.step(6000, |k| k.state().hide = true);
    k.step(11_000, |k| k.state().hide = false);
    k.step(30_000, |k| k.send(&button(0)));
    assert_eq!(listen(&k, NAMED), ["0 16:0", "10000 16:0", "30000 cc 49 0"]);
}

#[test]
fn other_number() {
    let k = push(16);
    k.step(1000, |k| {
        k.gone(LIVE_PORT);
        k.port(
            Addr {
                client: 20,
                port: 0,
            },
            LIVE,
            "RWeX",
        );
    });
    k.step(6000, |_| {});
    assert_eq!(listen(&k, NAMED), ["0 16:0", "5000 lost", "5000 20:0"]);
}

/// Gone, and no connection to the last known address. Then back.
#[test]
fn gone_and_back() {
    let k = push(20);
    k.step(1000, |k| {
        k.gone(Addr {
            client: 20,
            port: 0,
        })
    });
    k.step(16_000, |k| {
        k.port(
            Addr {
                client: 24,
                port: 0,
            },
            LIVE,
            "RWeX",
        )
    });
    k.step(21_000, |_| {});
    assert_eq!(listen(&k, NAMED), ["0 20:0", "10000 lost", "20000 24:0"]);
    let tried: Vec<_> = (k.state().trace.iter())
        .filter(|l| l[2] == "40505330")
        .map(|l| l[3].as_str().unwrap()[..4].to_string())
        .collect();
    assert_eq!(tried, ["1400", "1400", "1400", "1800"]); // the last known one, not 16:0
}

/// The list cannot be read once: no reason to start over.
#[test]
fn list_missing_once() {
    let k = push(16);
    k.step(4000, |k| k.state().no_list = true);
    k.step(6000, |k| k.state().no_list = false);
    k.step(30_000, |k| k.send(&button(0)));
    assert_eq!(listen(&k, NAMED), ["0 16:0", "30000 cc 49 0"]);
}

/// Connected without the list: a list that still says nothing is no reason to start over, that
/// would lose what comes in between.
#[test]
fn never_in_the_list() {
    for source in [NAMED, Source::Fixed(LIVE_PORT)] {
        let k = push(16);
        k.state().no_list = true;
        k.step(30_000, |k| k.send(&button(0)));
        assert_eq!(listen(&k, source), ["0 16:0", "30000 cc 49 0"]);
    }
}

/// A port of the same name that only takes events: not ours.
#[test]
fn source_must_be_readable() {
    let k = Fake::new();
    k.port(
        Addr {
            client: 14,
            port: 0,
        },
        LIVE,
        "-We-",
    );
    k.port(LIVE_PORT, LIVE, "R-e-");
    k.step(6000, |k| k.send(&button(0)));
    let none = Source::Named {
        name: LIVE,
        or: None,
    };
    assert_eq!(listen(&k, none), ["0 16:0", "6000 cc 49 0"]);
}

/// A port that the user chose stays, also if Push 3 has another one.
#[test]
fn chosen_port() {
    let k = push(16);
    let chosen = Addr {
        client: 24,
        port: 1,
    };
    k.port(chosen, "K", "RWeX");
    k.step(6000, move |k| k.gone(chosen));
    k.step(21_000, move |k| k.port(chosen, "K", "RWeX"));
    k.step(26_000, |_| {});
    assert_eq!(
        listen(&k, Source::Fixed(chosen)),
        ["0 24:1", "15000 lost", "25000 24:1"]
    );
}

/// The queue ran over: what waits is gone, the caller hears of it, what comes later arrives.
#[test]
fn too_many_events() {
    let k = push(16);
    k.step(1000, |k| (0..201).for_each(|_| k.send(&button(127))));
    k.step(1001, |k| k.send(&button(0)));
    assert_eq!(listen(&k, NAMED), ["0 16:0", "1000 16:0", "1001 cc 49 0"]);
}

/// The caller hears of each loss, the log at most each 5 s. The last ones are said too, also when no
/// loss follows and the connection is a new one.
#[test]
fn few_log_lines_in_a_flood() {
    let k = push(16);
    let losses = [1000, 1001, 2000, 5999, 6000, 6001, 7000, 14_000, 14_001];
    for at in losses {
        k.step(at, |k| (0..201).for_each(|_| k.send(&button(127))));
    }
    k.step(14_002, |k| k.plan("read", &[19]));
    k.step(40_000, |_| {});
    let mut want = vec!["0 16:0".to_string()];
    want.extend(losses.map(|at| format!("{at} 16:0")));
    want.extend(["14002 lost".into(), "19002 16:0".into()]);
    assert_eq!(listen(&k, NAMED), want);
    let s = k.state();
    let lines: Vec<_> = s.log.iter().filter(|l| l.contains("too many")).collect();
    let text = "In: too many events, some are lost. Times since the last line:";
    let said = [(1000, 1), (6000, 4), (14_000, 3), (24_002, 1)];
    assert_eq!(
        lines,
        said.map(|(at, n)| format!("{at} {text} {n}")).each_ref()
    );
}

/// Nothing waits, and a SysEx finds no room: poll does not wake up. Seen at the next look, before
/// another event is lost for it.
#[test]
fn lost_while_nothing_waits() {
    let k = push(16);
    k.step(1, |k| k.send(&sysex(&payload(199 * 28 + 1))));
    k.step(20_000, |k| k.send(&button(0)));
    assert_eq!(listen(&k, NAMED), ["0 16:0", "5000 16:0", "20000 cc 49 0"]);
}

/// The queue is full, and the release comes while we read: refused, but the queue is empty then.
#[test]
fn lost_during_a_read() {
    let k = push(16);
    k.step(1000, |k| {
        (0..200).for_each(|_| k.send(&button(127)));
        k.state().mid_read = Some(button(0));
    });
    k.step(4000, |k| k.send(&button(1)));
    let got = listen(&k, NAMED);
    assert_eq!(got.len(), 203);
    assert_eq!(got[200..], ["1000 cc 49 127", "1000 16:0", "4000 cc 49 1"]);
}

/// Reads of the empty queue: EAGAIN, but no larger buffer, no spinning.
#[test]
fn looks_are_few() {
    let k = push(16);
    k.step(1000, |k| k.send(&button(0)));
    k.step(61_000, |_| {});
    assert_eq!(listen(&k, NAMED), ["0 16:0", "1000 cc 49 0"]);
    let s = k.state();
    let reads = s.trace.iter().filter(|l| l[0] == "read").count();
    assert_eq!(reads, 2 + 12); // the event and one look, then one each 5 s
    assert_eq!(s.largest_read, 8192);
}

/// Up to 64 KB the buffer grows, also if the SysEx comes behind another event. Larger: the kernel
/// never has so much. Start over, do not spin.
#[test]
fn sysex_too_large() {
    let k = push(16);
    k.state().pool = 100_000;
    k.step(1, |k| {
        k.send(&button(127));
        k.send(&sysex(&payload(40_000)));
        k.send(&button(0));
    });
    k.step(2, |k| k.send(&sysex(&payload(70_000))));
    k.step(6000, |k| k.send(&button(1)));
    let want = [
        "0 16:0",
        "1 cc 49 127",
        "1 sysex 40000",
        "1 cc 49 0",
        "2 lost",
        "5002 16:0",
        "6000 cc 49 1",
    ];
    assert_eq!(listen(&k, NAMED), want);
}

#[test]
fn stopped_while_events_wait() {
    let k = push(16);
    k.step(1000, |k| {
        k.send(&button(0));
        k.stop();
    });
    assert_eq!(listen(&k, NAMED), ["0 16:0"]);
    assert_eq!(k.state().trace.last().unwrap()[0], "close");
}

/// Length type 0x0C means nothing. A read gives 28 bytes for it: the button behind it arrives.
#[test]
fn odd_length_type() {
    let mut b = fixed(kind::CONTROLLER, 1, 1);
    (b[1], b[16]) = (0x0C, 28);
    b.extend(button(0));
    assert_eq!(ccs(&b), [1, 49]);
}

/// No sensible time since power on: wait the whole time.
#[test]
fn settling() {
    for (up, secs) in [
        ("29 1", 1),
        ("30 1", 0),
        ("1e300", 0),
        ("0", 30),
        ("NaN", 30),
        ("nan 1", 30),
        ("-5", 30),
        ("-inf", 30),
        ("inf", 30),
        ("x", 30),
        ("", 30),
    ] {
        assert_eq!(settle_time(up).as_secs(), secs, "{up}");
    }
}

#[test]
fn no_device_here() {
    let k = Fake::new();
    k.plan("open", &[2]);
    let e = Client::open(k).err().unwrap();
    assert_eq!(e.raw_os_error(), Some(2));
}

const A: Addr = Addr {
    client: 150,
    port: 0,
};
const B: Addr = Addr {
    client: 151,
    port: 2,
};

/// What a follower gets, with the time: all ports called "... Harmony", but not ours.
fn follow(k: &Fake) -> Vec<String> {
    let mut got = Vec::new();
    let wanted = |name: &str| name.ends_with(" Harmony") && name != "Ours Harmony";
    listen_all_on(k, ME, wanted, &Stop::new().unwrap(), |g| {
        let now = k.state().now;
        got.push(match g {
            Got::Connected { from } => format!("{now} {}:{}", from.client, from.port),
            Got::Event(Event::Fixed { from, data, .. }) => {
                format!("{now} {}:{} cc {}", from.client, from.port, data[8])
            }
            Got::Event(Event::SysEx { bytes, .. }) => format!("{now} sysex {}", bytes.len()),
            Got::Lost => format!("{now} lost"),
        });
    });
    got
}

fn from(a: Addr, value: u8) -> Vec<u8> {
    let mut e = button(value);
    (e[12], e[13]) = (a.client, a.port);
    e
}

/// All senders at once, in any order, over one port that stays the same.
#[test]
fn all_that_are_wanted() {
    let k = Fake::new();
    k.port(A, "Stacks Harmony", "RWeX");
    let ours = Addr {
        client: 152,
        port: 0,
    };
    k.port(ours, "Ours Harmony", "RWeX");
    let other = Addr {
        client: 153,
        port: 0,
    };
    k.port(other, "Stacks Out", "RWeX");
    let deaf = Addr {
        client: 154,
        port: 0,
    };
    k.port(deaf, "Deaf Harmony", "-We-");
    k.step(1000, |k| k.send(&from(A, 1)));
    k.step(2000, |k| k.port(B, "Riffs Harmony", "RWeX"));
    k.step(6000, |k| {
        k.send(&from(A, 2));
        k.send(&from(B, 3));
    });
    k.step(7000, |k| k.gone(A));
    k.step(30_000, |k| k.send(&from(B, 4)));
    assert_eq!(
        follow(&k),
        [
            "0 150:0",
            "1000 150:0 cc 1",
            "5000 151:2",
            "6000 150:0 cc 2",
            "6000 151:2 cc 3",
            "30000 151:2 cc 4"
        ]
    );
    let opened = |s: &str| k.state().trace.iter().filter(|l| l[0] == s).count();
    assert_eq!((opened("open"), opened("close")), (1, 1));
}

/// Nobody is there yet: our port is, so a track of Live can already send to it.
#[test]
fn waits_with_an_open_port() {
    let k = Fake::new();
    k.step(12_000, |k| k.port(A, "Stacks Harmony", "RWeX"));
    k.step(20_000, |_| {});
    assert_eq!(follow(&k), ["15000 150:0"]);
    let s = k.state();
    assert_eq!(s.trace.iter().filter(|l| l[0] == "open").count(), 1);
    assert_eq!(s.log, ["15000 In: hears 150:0"]);
}

/// A sender that restarted has its old address back, and nobody listens to it.
#[test]
fn a_sender_that_restarted() {
    let k = Fake::new();
    k.port(A, "Stacks Harmony", "RWeX");
    k.port(B, "Riffs Harmony", "RWeX");
    k.step(6000, |k| k.port(A, "Stacks Harmony", "RWeX"));
    k.step(11_000, |k| k.send(&from(A, 1)));
    assert_eq!(
        follow(&k),
        ["0 150:0", "0 151:2", "10000 150:0", "11000 150:0 cc 1"]
    );
}

/// The list does not show the connections, but the kernel has them (EBUSY): nothing new.
#[test]
fn connections_not_in_the_list() {
    let k = Fake::new();
    k.port(A, "Stacks Harmony", "RWeX");
    k.step(6000, |k| k.state().hide = true);
    k.step(30_000, |k| k.send(&from(A, 1)));
    assert_eq!(follow(&k), ["0 150:0", "30000 150:0 cc 1"]);
}

/// One that refuses does not keep the others away, and is tried again. One line for it, not one each 5 s.
#[test]
fn one_that_refuses() {
    let k = Fake::new();
    k.port(A, "Stacks Harmony", "RWeX");
    k.port(B, "Riffs Harmony", "RWeX");
    k.plan("SUBSCRIBE_PORT", &[1, 0, 1, 1]);
    k.step(20_000, |_| {});
    assert_eq!(follow(&k), ["0 151:2", "15000 150:0"]);
    let s = k.state();
    let no = s.log.iter().filter(|l| l.contains("150:0: ")).count();
    assert_eq!(no, 1, "{:?}", s.log);
}

/// Too many events: said for each sender. Our own file breaks: a new one, with all of them.
#[test]
fn all_after_a_loss() {
    let k = Fake::new();
    k.port(A, "Stacks Harmony", "RWeX");
    k.port(B, "Riffs Harmony", "RWeX");
    k.step(1000, |k| (0..201).for_each(|_| k.send(&from(A, 1))));
    k.step(2000, |k| k.plan("read", &[19]));
    k.step(8000, |k| k.send(&from(B, 2)));
    assert_eq!(
        follow(&k),
        [
            "0 150:0",
            "0 151:2",
            "1000 150:0",
            "1000 151:2",
            "2000 lost",
            "7000 150:0",
            "7000 151:2",
            "8000 151:2 cc 2"
        ]
    );
}

/// The list was cut once and showed only one of them. Both are still connected, so both are told of a loss.
#[test]
fn a_list_that_was_cut() {
    let k = Fake::new();
    k.port(A, "Stacks Harmony", "RWeX");
    k.port(B, "Riffs Harmony", "RWeX");
    k.step(4000, |k| k.state().cut = Some(A));
    k.step(6000, |k| k.state().cut = None);
    k.step(11_000, |k| (0..201).for_each(|_| k.send(&from(A, 1))));
    assert_eq!(
        follow(&k),
        ["0 150:0", "0 151:2", "11000 150:0", "11000 151:2"]
    );
}

/// Another program has connected it to our port before we did: it sends to us, so we say so.
#[test]
fn connected_by_somebody_else() {
    let k = Fake::new();
    k.port(A, "Stacks Harmony", "RWeX");
    k.state().hide = true;
    k.plan("SUBSCRIBE_PORT", &[16]);
    k.step(20_000, |_| {});
    let got = follow(&k);
    assert_eq!(got.first().unwrap(), "0 150:0", "{got:?}");
}

/// Nobody else may be connected to a device, and then the kernel has its output closed.
#[test]
fn lights_reach_a_device_that_nobody_uses() {
    let push_2 = Addr {
        client: 20,
        port: 0,
    };
    let k = Fake::new();
    k.port(push_2, "Ableton Push 2 Live Port", "RWeX");
    k.state().device = Some(push_2);
    let out = open_on(k.clone(), "Out").unwrap();
    let error = |e: std::io::Result<()>| e.err().and_then(|e| e.raw_os_error());
    assert_eq!(error(out.note(push_2, 0, 36, 1)), Some(fake::ENODEV));
    out.connect(push_2).unwrap();
    out.note(push_2, 0, 36, 1).unwrap();
    out.connect(push_2).unwrap(); // again: fine
    // pulled out, and in again with the same number
    k.port(push_2, "Ableton Push 2 Live Port", "RWeX");
    assert_eq!(error(out.note(push_2, 0, 36, 1)), Some(fake::ENODEV));
    out.connect(push_2).unwrap();
    out.note(push_2, 0, 36, 1).unwrap();
    k.gone(push_2);
    assert_eq!(error(out.connect(push_2)), Some(fake::EINVAL));
}
