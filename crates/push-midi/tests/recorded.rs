//! Replays what the Go code read, sent and found (crates/compare/rec, format in its README): same
//! events, same bytes to the kernel in the same order. No Go, no Docker, no MIDI device.

mod fake;
mod names;

use fake::{EAGAIN, EBADF, Fake, hex, unhex};
use push_midi::kernel::{Buffer, Client, Read, listen_on, open_on, settle_time};
use push_midi::{
    Addr, Caps, Event, Got, Names, Port, Source, Stop, buttons, events, find, kind, parse_ports,
    raw, subscribed,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

fn recording(name: &str) -> Vec<(String, Vec<Value>)> {
    let path = format!("{}/../compare/rec/{name}", env!("CARGO_MANIFEST_DIR"));
    let all = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut cases: Vec<(String, Vec<Value>)> = Vec::new();
    for l in all.lines() {
        let v: Value = serde_json::from_str(l).expect(l);
        match (v[0] == "case", cases.last_mut()) {
            (true, _) => cases.push((str(&v[1]).into(), Vec::new())),
            (_, Some(c)) => c.1.push(v),
            _ => panic!("{path}: no case"),
        }
    }
    assert!(!cases.is_empty());
    cases
}

fn str(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("no text: {v}"))
}

fn int<T: TryFrom<i64>>(v: &Value) -> T {
    let n = v.as_i64().and_then(|n| n.try_into().ok());
    n.unwrap_or_else(|| panic!("no number, or too large: {v}"))
}

fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or_else(|| panic!("no list: {v}"))
}

/// Go leaves out a zero.
fn addr(v: &Value) -> Addr {
    let part = |n: &str| v.get(n).map_or(0, int);
    Addr {
        client: part("Client"),
        port: part("Port"),
    }
}

fn data(v: &Value) -> [u8; 12] {
    let mut b = unhex(str(v));
    b.resize(12, 0);
    b.try_into().unwrap()
}

fn is(line: &Value, kinds: &[&str]) -> bool {
    kinds.contains(&str(&line[0]))
}

const CALLS: [&str; 5] = ["open", "ioctl", "read", "write", "close"];

fn only(lines: &[Value], kinds: &[&str]) -> Vec<Value> {
    lines.iter().filter(|l| is(l, kinds)).cloned().collect()
}

#[track_caller]
fn same(case: &str, got: &[Value], want: &[Value]) {
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(g == w, "{case}, call {i}\n Rust {g}\n Go   {w}");
    }
    assert_eq!(got.len(), want.len(), "{case}: number of calls");
}

/// A kernel that gives the numbers which it gave to Go.
fn kernel(lines: &[Value]) -> Fake {
    let fake = Fake::new();
    let answer = |request: &str| {
        let l = lines
            .iter()
            .find(|l| l[0] == "ioctl" && l[2] == request && l[4] == 0);
        l.map(|l| unhex(str(&l[5])))
    };
    if let Some(b) = answer("80045301") {
        fake.state().client = u32::from_le_bytes(b.try_into().unwrap());
    }
    if let Some(b) = answer("c0a85320") {
        fake.state().port = b[1];
    }
    fake
}

fn plan(fake: &Fake, l: &Value) {
    let errors: Vec<i32> = list(&l[2]).iter().map(int).collect();
    fake.plan(str(&l[1]), &errors);
}

fn event_line(e: &Event) -> Value {
    let a = |from: &Addr| {
        let mut m = serde_json::Map::new();
        for (n, v) in [("Client", from.client), ("Port", from.port)] {
            if v != 0 {
                m.insert(n.into(), v.into());
            }
        }
        m
    };
    match e {
        Event::Fixed { kind, from, data } => json!(["fixed", kind, a(from), hex(data)]),
        Event::SysEx { from, bytes } => json!(["bytes", kind::SYSEX, a(from), hex(bytes)]),
    }
}

/// Events in Go's recording. Other types with bytes behind them: Push Manager drops them, here
/// they do not come out.
fn go_events(lines: &[Value]) -> Vec<Value> {
    let mut l = only(lines, &["fixed", "bytes"]);
    l.retain(|l| l[0] == "fixed" || l[1] == kind::SYSEX);
    l
}

/// Go takes each length type with bit 4 as "bytes follow", the kernel only 4 itself: 0x0C is 28
/// bytes. So these events of random buffers get type 4 here: then both must read the same. What Rust
/// makes of 0x0C: tests/alsaseq.rs.
fn without_odd_lengths(hex: &Value, changed: &mut usize) -> Vec<u8> {
    let mut b = unhex(str(hex));
    let mut at = 0;
    while at + 28 <= b.len() {
        let mut behind = 0;
        if b[at + 1] & 4 != 0 {
            *changed += usize::from(b[at + 1] & 8 != 0);
            b[at + 1] &= !8;
            behind = u32::from_le_bytes(b[at + 16..at + 20].try_into().unwrap()) as usize;
        }
        at += 28 + behind.next_multiple_of(28);
    }
    b
}

#[test]
fn buffers() {
    let (mut cases, mut count, mut odd) = (0, 0, 0);
    for (case, lines) in recording("midi_in.txt") {
        let Some(buffer) = lines.iter().find(|l| l[0] == "buffer") else {
            assert!(case.starts_with("loop/"), "{case}");
            continue;
        };
        let buffer = without_odd_lengths(&buffer[1], &mut odd);
        let got: Vec<_> = events(&buffer).map(|e| event_line(&e)).collect();
        same(&case, &got, &go_events(&lines));
        cases += 1;
        count += got.len();
    }
    println!("midi_in.txt: {cases} buffers, {count} events, {odd} with an odd length type");
    assert!(cases >= 558 && count >= 2396);
}

/// Go's read loop. The reads here come when Go's came; `listen` has its own cases.
#[test]
fn read_loop() {
    let mut cases = 0;
    for (case, lines) in recording("midi_in.txt") {
        if !case.starts_with("loop/") {
            continue;
        }
        cases += 1;
        let fake = kernel(&lines);
        let mut client = None;
        let mut buf = Buffer::new();
        let mut read = |c: &Client<Fake>| {
            if let Ok(Read::Bytes(b)) = c.read(&mut buf, true) {
                let got: Vec<_> = events(b).map(|e| event_line(&e)).collect();
                fake.state().trace.extend(got);
            }
        };
        for l in &lines {
            match str(&l[0]) {
                "pool" => fake.state().pool = int(&l[1]),
                "plan" => plan(&fake, l),
                "send" => fake.send(&unhex(str(&l[1]))),
                "open" => client = Client::open(fake.clone()).ok(),
                "read" if l[3] != EBADF => read(client.as_ref().unwrap()),
                "close" => client = None,
                _ => {}
            }
            if l[0] == "loop ends" && l[1] == EAGAIN {
                // Go gives up. Here the SysEx and the release still come
                while fake.waits() {
                    read(client.as_ref().unwrap());
                }
            }
        }
        let mut want = only(&lines, &[&CALLS[..], &["fixed", "bytes"]].concat());
        want.retain(|l| l[0] != "read" || l[3] != EBADF); // Go closes under a waiting read
        if lines.iter().any(|l| l[0] == "differs") {
            let sent = only(&lines, &["send"]);
            let event = |i: usize| {
                let mut b = unhex(str(&sent[i][1]));
                b.resize(b.len().next_multiple_of(28), 0xFF);
                events(&b).map(|e| event_line(&e)).next().unwrap()
            };
            let close = want.pop().unwrap();
            // the same buffer twice as large takes both
            let size = 28 + 8149_usize.next_multiple_of(28) + 28;
            want.extend([json!(["read", 100, size, 0]), event(1), event(2), close]);
        }
        same(&case, &fake.state().trace, &want);
    }
    assert_eq!(cases, 12);
}

/// Raw bytes for the monitor, and events sent on to another port.
#[test]
fn monitor() {
    let buffers = recording("midi_in.txt");
    let (mut shown, mut differ) = (0, 0);
    for (case, lines) in recording("monitor.txt") {
        let (_, input) = buffers.iter().find(|(name, _)| *name == case).expect(&case);
        let fake = kernel(&lines);
        let out = open_on(fake.clone(), "Push Manager").unwrap();
        let to = Addr {
            client: 16,
            port: 2,
        };
        let mut got = Vec::new();
        for e in events(&without_odd_lengths(&input[0][1], &mut 0)) {
            match e {
                Event::Fixed { kind, data, .. } => {
                    got.extend(raw(kind, &data).map(|r| hex(&r)));
                    if kind != kind::SENSING {
                        out.event(to, kind, &data).unwrap();
                    }
                }
                Event::SysEx { bytes, .. } if !bytes.is_empty() => got.push(hex(bytes)),
                Event::SysEx { .. } => {}
            }
        }
        // Go shows 0 or param for a program change (M2 of the plan)
        let mut want = Vec::new();
        let mut right = None;
        for l in only(&lines, &["event", "differs"]) {
            if l[0] == "differs" {
                right = Some(int::<u8>(&l[2]));
                differ += 1;
                continue;
            }
            let mut bytes = unhex(str(&l[3]));
            if let Some(n) = right.take() {
                assert_eq!((bytes[0] & 0xF0, bytes.len()), (0xC0, 2), "{case}");
                bytes[1] = n;
            }
            want.push(hex(&bytes));
        }
        assert_eq!(got, want, "{case}");
        shown += got.len();
        same(&case, &fake.state().trace, &only(&lines, &CALLS));
    }
    println!("monitor.txt: {shown} messages, {differ} program changes with the right number");
    assert!(shown >= 1542 && differ >= 155);
}

#[test]
fn midi_out() {
    let mut cases = 0;
    for (case, lines) in recording("midi_out.txt") {
        cases += 1;
        let fake = kernel(&lines);
        let mut client = None;
        let mut out = None; // instead of `client` in cases that send
        let mut results = Vec::new();
        if case.starts_with("send/") {
            out = open_on(fake.clone(), "Push Manager").ok();
            results.extend([json!(["ok"]), json!(["ok"])]); // Open, CreatePort
        }
        for l in &lines {
            if l[0] == "plan" {
                plan(&fake, l);
            }
            if l[0] != "do" {
                continue;
            }
            let to = addr(&l[2]);
            let done = match (str(&l[1]), &mut client, &out) {
                ("Open" | "CreatePort", None, Some(_)) => continue,
                ("Open", ..) => Client::open(fake.clone()).map(|c| client = Some(c)),
                ("SetName", Some(c), _) => c.set_name(str(&l[2])),
                ("CreatePort", Some(c), _) => c.create_port(str(&l[2]), int(&l[3]), int(&l[4])),
                ("Subscribe", Some(c), _) => c.subscribe(to),
                ("Close", ..) => {
                    (client, out) = (None, None);
                    Ok(())
                }
                ("SendCC", _, Some(o)) => o.cc(to, int(&l[3]), int(&l[4]), int(&l[5])),
                ("SendNote", _, Some(o)) => o.note(to, int(&l[3]), int(&l[4]), int(&l[5])),
                ("SendSysEx", _, Some(o)) => o.sysex(to, &unhex(str(&l[3]))),
                ("WriteEvent", _, Some(o)) => o.event(addr(&l[3]), int(&l[2]), &data(&l[4])),
                ("FD", ..) => continue,
                ("SendCC", None, None) => continue, // on a closed file: Rust has none
                (what, ..) => panic!("{case}: {what}"),
            };
            results.push(match done {
                Ok(()) => json!(["ok"]),
                Err(e) => json!(["error", e.raw_os_error()]),
            });
            if let (Some(c), true) = (&client, l[1] == "CreatePort") {
                results.push(json!(["address", c.addr().client, c.addr().port]));
            }
        }
        // Go's texts for errors are not compared: here the caller gets the number
        let want: Vec<_> = only(&lines, &["ok", "error", "address"])
            .iter()
            .map(|l| match str(&l[0]) {
                "address" => json!(["address", addr(&l[1]).client, addr(&l[1]).port]),
                "error" => json!(["error", l[1]]),
                _ => l.clone(),
            })
            .filter(|l| !case.starts_with("send/") || l[0] != "address")
            .collect();
        assert_eq!(results, want, "{case}");
        // files that Go leaves open are closed here at the end
        let mut calls = only(&lines, &CALLS);
        let closed = calls.iter().any(|l| l[0] == "close");
        if let (false, Some(l)) = (closed, calls.iter().find(|l| l[0] == "open" && l[3] == 0)) {
            assert!(l[1] == "/dev/snd/seq");
            calls.push(json!(["close", 100]));
        }
        drop((client, out));
        same(&case, &fake.state().trace, &calls);
    }
    assert_eq!(cases, 40);
}

/// All that Push Manager sends: the same bytes come from `cc`, `note`, `sysex`.
#[test]
fn manager_sends() {
    let mut count = [0; 3];
    for (case, lines) in recording("manager_out.txt") {
        if !lines.iter().any(|l| is(l, &["write", "writes"])) {
            continue;
        }
        let fake = kernel(&lines);
        let out = open_on(fake.clone(), "Push Manager").unwrap();
        fake.state().trace.clear();
        let mut want = Vec::new();
        for l in &lines {
            match str(&l[0]) {
                "write" => want.push(l[2].clone()),
                "writes" => want.extend(list(&l[1]).iter().cloned()),
                _ => {}
            }
        }
        for w in &want {
            let b = unhex(str(w));
            let to = Addr {
                client: b[14],
                port: b[15],
            };
            let n = |i: usize| i32::from_le_bytes(b[i..i + 4].try_into().unwrap());
            let i = match b[0] {
                kind::CONTROLLER => {
                    out.cc(to, b[16], n(20) as u8, n(24)).unwrap();
                    0
                }
                kind::NOTE_ON => {
                    out.note(to, b[16], b[17], b[18]).unwrap();
                    1
                }
                kind::SYSEX => {
                    out.sysex(to, &b[28..]).unwrap();
                    2
                }
                other => panic!("{case}: type {other}"),
            };
            count[i] += 1;
        }
        let got: Vec<_> = fake.state().trace.iter().map(|l| l[2].clone()).collect();
        same(&case, &got, &want);
    }
    println!("manager_out.txt: controllers, notes, SysEx sent: {count:?}");
    assert!(count[0] >= 1084 && count[1] >= 773 && count[2] >= 133);
}

const LIVE: &str = "Ableton Push 3 Live Port";
const LIGHTS: &str = "Ableton Internal Output";

/// Push Manager's two listeners. Here both follow the rules of the second (plan, "Rules for MIDI").
#[test]
fn listeners() {
    let ports = recording("ports.txt");
    let (mut cases, mut all_checks) = (0, 0);
    for (case, lines) in recording("manager_out.txt") {
        let start = ["readAlsaSeq", "startMidiReader", "watchLights"];
        let Some(begin) = lines
            .iter()
            .position(|l| l[0] == "do" && start.iter().any(|s| l[1] == *s))
        else {
            assert!(!case.starts_with("reader/") && !case.starts_with("Device View/"));
            continue;
        };
        cases += 1;
        let lights = lines[begin][1] == "watchLights";
        let fake = kernel(&lines);
        fake.state().times = true;
        if lines.iter().any(|l| l[0] == "the test ends here") {
            fake.state().opens = Some(lines.iter().filter(|l| l[0] == "open").count());
        }
        let view = Rc::new(RefCell::new((false, false))); // Push's view: known, is the device's
        let online = Rc::new(RefCell::new(None));
        let mut checks = 0;
        let mut at = 0;
        for (i, l) in lines.iter().enumerate() {
            let l2 = l.clone();
            let step = |f: Box<dyn FnOnce(&Fake)>| {
                if i < begin {
                    f(&fake)
                } else {
                    fake.step(at, f)
                }
            };
            match (str(&l[0]), l.get(1).and_then(Value::as_str)) {
                ("plan", _) => step(Box::new(move |k| plan(k, &l2))),
                ("send", _) => step(Box::new(move |k| k.send(&unhex(str(&l2[1]))))),
                ("ports are", Some(name)) => {
                    let text = l.get(2).map(str).unwrap_or_else(|| {
                        let real = format!("real/{name}");
                        str(&ports.iter().find(|(n, _)| *n == real).unwrap().1[0][1])
                    });
                    let text = text.to_string();
                    step(Box::new(move |k| k.state().list = text));
                }
                ("do", Some("subscribeMidiPort")) => step(Box::new(Fake::stop)),
                ("do", Some("wait")) => at += int::<u64>(&l[2]),
                ("Push's view", _) => {
                    checks += 1;
                    let (view, case) = (view.clone(), case.clone());
                    step(Box::new(move |_| {
                        assert_eq!(json!(*view.borrow()), json!([l2[1], l2[2]]), "{case}");
                    }));
                }
                // Go says "online" from the case before if it could not connect
                ("online", _) if lines.iter().any(|l| l[0] == "read") => {
                    checks += 1;
                    let (online, case) = (online.clone(), case.clone());
                    step(Box::new(move |_| {
                        let want = Addr {
                            client: int(&l2[2]),
                            port: int(&l2[3]),
                        };
                        assert_eq!(*online.borrow(), Some(want), "{case}");
                    }));
                }
                _ => {}
            }
        }
        let (me, source) = if lights {
            let me = Names {
                client: Some("Push Manager Device View"),
                port: "Device View",
            };
            (
                me,
                Source::Named {
                    name: LIGHTS,
                    or: None,
                },
            )
        } else {
            let me = Names {
                client: None,
                port: "Push Manager In",
            };
            let or = Some(Addr {
                client: 16,
                port: 0,
            });
            (me, Source::Named { name: LIVE, or })
        };
        listen_on(&fake, me, source, &Stop::new().unwrap(), |got| match got {
            Got::Connected { from } => {
                *online.borrow_mut() = Some(from);
                view.borrow_mut().0 = false;
            }
            Got::Lost => {
                *online.borrow_mut() = None;
                view.borrow_mut().0 = false;
            }
            Got::Event(Event::Fixed {
                kind: kind::CONTROLLER,
                data,
                ..
            }) => {
                if data[4] == buttons::CC_DEVICE_VIEW && data[8] != 0 {
                    *view.borrow_mut() = (true, data[8] >= 64);
                }
            }
            Got::Event(_) => {}
        });
        fake.finish();

        let mut want = only(
            &lines,
            &[&CALLS[..], &["at", "the test ends here"]].concat(),
        );
        want.retain(|l| l[0] != "read" || l[3] != EBADF); // Go closes under a waiting read
        if case == "Device View/cannot start" {
            // Go's second listener waits 10 s after a failed open. The plan: always 5 s
            for l in want.iter_mut().filter(|l| l[0] == "at") {
                l[1] = (int::<u64>(&l[1]) / 2).into();
            }
        }
        // Rust reads until nothing is there, to see lost events. Go waits in its read
        fake.state()
            .trace
            .retain(|l| l[0] != "read" || l[3] != EAGAIN);
        same(&case, &fake.state().trace, &want);
        println!("{case}: {} calls, {checks} checks", want.len());
        all_checks += checks;
    }
    assert!(cases >= 17 && all_checks >= 12);
}

#[test]
fn settling() {
    let mut cases = 0;
    for (case, lines) in recording("manager_out.txt") {
        let Some(up) = case.strip_prefix("boot/uptime ") else {
            continue;
        };
        cases += 1;
        for l in only(&lines, &["waited ms"]) {
            let ms = settle_time(up).as_secs_f64() * 1000.0;
            // no number: Go does not wait, Rust waits 30 s (plan, M5)
            let want = if ["x", ""].contains(&up) {
                30_000
            } else {
                int::<i32>(&l[1])
            };
            assert!((ms - f64::from(want)).abs() < 0.001, "{case}: {ms}");
        }
    }
    assert_eq!(cases, 5);
}

fn port_line(p: &Port) -> Value {
    json!([
        p.addr.client,
        p.addr.port,
        p.client_name,
        p.name,
        p.caps.read,
        p.caps.write
    ])
}

fn go_port(v: &Value) -> Value {
    let a = v.get("Addr").map_or(Addr { client: 0, port: 0 }, addr);
    let text = |n: &str| v.get(n).map_or("", str);
    let caps: u32 = v.get("Caps").map_or(0, int);
    let (r, w) = (caps & 1 != 0, caps & 2 != 0);
    json!([a.client, a.port, text("ClientName"), text("PortName"), r, w])
}

fn caps(v: &Value) -> Caps {
    let n: u32 = int(v);
    Caps {
        read: n & 1 != 0,
        write: n & 2 != 0,
    }
}

#[test]
fn port_lists() {
    let mut count = 0;
    for (case, lines) in recording("ports.txt") {
        let mut text = ""; // "no file": ports() gives an error there
        let mut all = Vec::new();
        let mut push3 = Addr {
            client: 16,
            port: 0,
        };
        for l in &lines {
            count += 1;
            match str(&l[0]) {
                "list" => {
                    text = str(&l[1]);
                    all = parse_ports(text);
                }
                "ports" => {
                    let got: Vec<_> = all.iter().map(port_line).collect();
                    let want: Vec<_> = list(&l[1]).iter().map(go_port).collect();
                    assert_eq!(got, want, "{case}");
                }
                "with" => {
                    let c = caps(&l[1]);
                    let have = |p: &&Port| (p.caps.read || !c.read) && (p.caps.write || !c.write);
                    let got: Vec<_> = all.iter().filter(have).map(|p| p.addr).collect();
                    let want: Vec<_> = list(&l[2]).iter().map(addr).collect();
                    assert_eq!(got, want, "{case}");
                }
                "find" => {
                    let got = find(&all, str(&l[1]), caps(&l[2]));
                    let want = (l[4] == true).then(|| go_port(&l[3]));
                    assert_eq!(got.map(port_line), want, "{case} {}", l[1]);
                }
                "subscribed" if l[1].is_boolean() => {
                    let to = Addr {
                        client: 128,
                        port: 0,
                    };
                    assert_eq!(json!(subscribed(text, push3, to)), l[1]);
                }
                "subscribed" => {
                    let mut at = vec![
                        Addr {
                            client: 250,
                            port: 9,
                        },
                        Addr {
                            client: 128,
                            port: 0,
                        },
                    ];
                    at.extend(all.iter().map(|p| p.addr));
                    let mut got = Vec::new();
                    for a in &at {
                        for b in &at {
                            if subscribed(text, *a, *b) {
                                got.push((*a, *b));
                            }
                        }
                    }
                    let pair = |v: &Value| (addr(&v[0]), addr(&v[1]));
                    let want: Vec<_> = list(&l[1]).iter().map(pair).collect();
                    assert_eq!(got, want, "{case}");
                }
                "Push3" => {
                    // the last known address stays
                    if case != "Push 3 moves, then is gone" {
                        push3 = Addr {
                            client: 16,
                            port: 0,
                        };
                    }
                    let read = Caps {
                        read: true,
                        write: false,
                    };
                    if let Some(p) = find(&all, LIVE, read) {
                        push3 = p.addr;
                    }
                    assert_eq!(push3, addr(&l[1]), "{case}");
                }
                other => panic!("{other}"),
            }
        }
    }
    println!("ports.txt: {count} lines");
    assert!(count >= 2642);
}

#[test]
fn numbers() {
    let mut count = 0;
    for (case, lines) in recording("tables.txt") {
        let n = |l: &Value, i: usize| int::<i32>(&l[1][i]);
        let byte = |l: &Value| int::<u8>(&l[1][0]);
        if case == "LEDButtons" {
            let want: Vec<u8> = lines.iter().map(|l| int(&l[1])).collect();
            assert_eq!(buttons::LIGHTS.to_vec(), want);
        }
        if case == "button numbers" {
            let got: Vec<_> = names::NAMES.iter().map(|(n, v)| json!([n, v])).collect();
            assert_eq!(got, lines);
        }
        for l in &lines {
            let got = match str(&l[0]) {
                "IsPadNote" => json!(buttons::is_pad(byte(l))),
                "PadCoord" => json!(buttons::pad_coord(byte(l))),
                "IsEncoderCC" => json!(buttons::is_encoder(byte(l))),
                "IsRGBButton" => json!(buttons::is_rgb(byte(l))),
                "DecodeRel" => json!(buttons::decode_rel(byte(l))),
                "PadNote" => json!(buttons::pad_note(n(l, 0), n(l, 1))),
                "ScaleVal" => json!(buttons::scale(n(l, 0) as u8, n(l, 1) as u8, n(l, 2) as u8)),
                "ClampInt" => json!(buttons::clamp(n(l, 0), n(l, 1), n(l, 2))),
                "CCScreenTopN" => json!(buttons::CC_SCREEN_TOP_1 + byte(l)),
                "CCScreenBotN" => json!(buttons::CC_SCREEN_BOT_1 + byte(l)),
                "CCEncoderN" => json!(buttons::CC_ENCODER_1 + byte(l)),
                "NoteEncoderTouchN" => json!(buttons::NOTE_ENCODER_1_TOUCH + byte(l)),
                // push-draw has these
                "ColorForIndex" | "ColorByName" | "Palette" | "Tamzen" => continue,
                _ if ["LEDButtons", "button numbers"].contains(&&*case) => continue,
                other => panic!("{case}: {other}"),
            };
            count += 1;
            assert_eq!(got, l[2], "{l}");
        }
    }
    println!("tables.txt: {count} results");
    assert!(count >= 1776);
}
