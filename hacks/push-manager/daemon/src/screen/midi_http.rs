//! /api/midi/*: the monitor, lights, remapping, the intercept.

use super::http::{Answered, Asked, Fields, bad, conflict, failed, json_answer, route, wrong};
use super::lights::{KINDS, Light, MODES, SPEEDS, color};
use super::midi::{CHORDS, RING};
use super::remap::Rule;
use super::{Push, lock, stream};
use crate::web::Refused;
use axum::Router;
use axum::http::HeaderValue;
use axum::response::Response;
use axum::routing::any;
use push_midi::Addr;
use push_screen::Pass;
use serde_json::{Map, Value, json};
use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::sleep;

/// Of a JSON body.
const MOST: usize = 64 << 10;
/// Between two looks for news.
const PACE: Duration = Duration::from_millis(50);

type Handler = fn(&Arc<Push>, Asked) -> Answered;

pub fn routes(p: &Arc<Push>) -> Router {
    let mut all = Router::new();
    let handlers: [(&str, Handler); 13] = [
        ("events", events),
        ("filter", filter),
        ("filter/status", filter_state),
        ("ports", ports),
        ("subscribe", subscribe),
        ("chords", chords),
        ("led", led),
        ("led/states", led_states),
        ("led/config", led_config),
        ("forward", forward),
        ("palette", palette),
        ("mapping", mapping),
        ("mapping/config", mapping_config),
    ];
    for (name, f) in handlers {
        all = route(all, p, &format!("/api/midi/{name}"), MOST, f);
    }
    let p = p.clone();
    all.route("/api/midi/stream", any(async move || live(p)))
}

fn events(p: &Arc<Push>, r: Asked) -> Answered {
    let n = r.word("n").parse().unwrap_or(50i64).clamp(1, RING as i64);
    let (all, next) = p.midi.last(n as usize);
    let all: Vec<Value> = all.iter().map(|e| e.json()).collect();
    Ok(json_answer(&json!({
        "connected": p.midi.online(),
        "events": all,
        "total": next,
        "write_idx": next,
    })))
}

/// Server-sent events. Nothing wakes while nothing comes in.
fn live(p: Arc<Push>) -> Response {
    let (send, answer) = stream::events();
    let mut news = p.midi.news.subscribe();
    let (_, mut from) = p.midi.last(0);
    tokio::spawn(async move {
        let first = format!("event: connected\ndata: {}\n\n", p.midi.online());
        let mut text = first;
        loop {
            if !text.is_empty() && send.send(text.into()).await.is_err() {
                return;
            }
            tokio::select! {
                _ = send.closed() => return,
                _ = news.changed() => {}
            }
            sleep(PACE).await; // all of the next moment in one piece
            news.mark_unchanged();
            let (all, next) = p.midi.since(from);
            from = next;
            text = String::new();
            for e in all {
                let _ = write!(text, "data: {}\n\n", e.json());
            }
        }
    });
    answer
}

fn filter(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let (on, ccs) = (f.yes("enabled")?, f.list("pass_cc", Value::as_i64)?);
    let Some(filter) = p.filter() else {
        let text = "midi_filt shm not available — is push-display deployed?";
        return Err(super::http::away(text));
    };
    p.surface().may_take(r.app()).map_err(conflict)?;
    p.window_gives_way();
    // only what always was in this list. The rest is for sessions
    let ccs: Vec<i64> = ccs
        .into_iter()
        .filter(|cc| on && (0..88).contains(cc))
        .collect();
    if on {
        p.lights_taken();
    }
    let pass = Pass {
        ccs: ccs.iter().fold(0, |all, cc| all | 1 << cc),
        pads: false,
        region: None,
    };
    filter.set(on, pass);
    Ok(json_answer(&json!({"enabled": on, "pass_cc": ccs})))
}

fn filter_state(p: &Arc<Push>, _: Asked) -> Answered {
    let filter = p.filter();
    let ccs = filter.map_or(0, |f| f.pass().ccs);
    let ccs: Vec<u8> = (0..88).filter(|cc| ccs >> cc & 1 != 0).collect();
    Ok(json_answer(&json!({
        "available": filter.is_some(),
        "enabled": filter.is_some_and(|f| f.on()),
        "pass_cc": ccs,
    })))
}

/// Quiet: none, and a header says why. The page wants a list.
fn ports(p: &Arc<Push>, r: Asked) -> Answered {
    if p.app.quiet() {
        let mut answer = json_answer(&json!([]));
        let note = HeaderValue::from_static(super::QUIET);
        answer.headers_mut().insert("x-push-hack-note", note);
        return Ok(answer);
    }
    let all = p.midi_ports(r.word("writable") == "1");
    let all = all.map_err(|e| failed(format!("cannot read ALSA seq clients: {e}")))?;
    let active = p.midi.target();
    let all = all.iter().map(|port| {
        json!({
            "client": port.addr.client,
            "port": port.addr.port,
            "name": port.name,
            "active": port.addr == active,
            "writable": port.caps.write,
        })
    });
    Ok(json_answer(&Value::Array(all.collect())))
}

fn address(f: &Fields, client: &str, port: &str, text: &str) -> Result<Addr, Refused> {
    let byte = |n: i64| u8::try_from(n).map_err(|_| bad(text));
    let (client, port) = (f.int(client)?, f.int(port)?);
    Ok(Addr {
        client: byte(client)?,
        port: byte(port)?,
    })
}

fn subscribe(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let to = address(&f, "client", "port", "client and port must be 0–255")?;
    p.midi.subscribe(to);
    Ok(json_answer(&json!({"client": to.client, "port": to.port})))
}

fn chords(_: &Arc<Push>, _: Asked) -> Answered {
    let one =
        |c: &super::midi::Chord| json!({"name": c.name, "ccs": c.ccs_text, "description": c.about});
    Ok(json_answer(&Value::Array(CHORDS.iter().map(one).collect())))
}

fn led(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let ch = f.int("channel")?;
    let (cc, value) = (f.int("cc")?, f.int("value")?);
    let (note, velocity) = (f.int("note")?, f.int("velocity")?);
    let fits = |a: i64, b: i64, what: &str| match (0..=127).contains(&a)
        && (0..=127).contains(&b)
        && (0..=15).contains(&ch)
    {
        true => Ok((ch as u8, a as u8, b as u8)),
        false => Err(bad(format!("{what} must be 0–127, channel 0–15"))),
    };
    let sent = match f.text("type")?.as_str() {
        "cc" => {
            let (ch, cc, value) = fits(cc, value, "cc/value")?;
            p.midi.cc(ch, cc, value)
        }
        "note" => {
            let (ch, note, velocity) = fits(note, velocity, "note/velocity")?;
            p.midi.note(ch, note, velocity)
        }
        _ => return Err(bad("type must be \"cc\" or \"note\"")),
    };
    sent.map_err(|e| failed(e.to_string()))?;
    Ok(json_answer(&json!({"ok": true})))
}

/// As Go's maps in JSON: in the order of the text.
fn by_text(all: impl Iterator<Item = (u8, Value)>) -> Value {
    let mut all: Vec<_> = all.map(|(k, v)| (k.to_string(), v)).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Object(all.into_iter().collect::<Map<_, _>>())
}

fn led_states(p: &Arc<Push>, r: Asked) -> Answered {
    if r.get() {
        let state = lock(&p.lights.state).clone();
        let state = by_text(state.into_iter().map(|(cc, v)| (cc, json!(v))));
        return Ok(json_answer(&json!({"states": state})));
    }
    if !r.delete() {
        return Err(wrong("GET or DELETE required"));
    }
    let was = std::mem::take(&mut *lock(&p.lights.state));
    let lit: Vec<u8> = was
        .into_iter()
        .filter(|(_, v)| *v == 127)
        .map(|(cc, _)| cc)
        .collect();
    for cc in &lit {
        if let Err(e) = p.midi.cc(0, *cc, 0) {
            super::log!("light cc={cc}: {e}");
        }
    }
    Ok(json_answer(&json!({"cleared": lit.len()})))
}

fn led_config(p: &Arc<Push>, r: Asked) -> Answered {
    if r.get() {
        let all = lock(&p.lights.config).clone();
        let all = by_text(all.iter().map(|(cc, l)| (*cc, l.json())));
        let mut names: Vec<_> = push_draw::palette::NAMES.to_vec();
        names.sort();
        let names: Map<_, _> = names
            .iter()
            .map(|(n, i)| (n.to_string(), json!(i)))
            .collect();
        return Ok(json_answer(&json!({"configs": all, "named_colors": names})));
    }
    if r.delete() {
        let cc = r.word("cc");
        let mut all = lock(&p.lights.config);
        if cc.is_empty() {
            all.clear();
        } else {
            let cc = cc.parse().ok().filter(|cc| *cc <= 127u8);
            all.remove(&cc.ok_or_else(|| bad("invalid cc"))?);
        }
        drop(all);
        p.later(|p| p.save_config());
        return Ok(json_answer(&json!({"ok": true})));
    }
    if !r.post() {
        return Err(wrong("GET, POST, or DELETE required"));
    }
    let f = r.fields("bad JSON")?;
    let (cc, light) = light(&f)?;
    let answer = json!({"cc": cc, "config": light.json(), "ok": true});
    lock(&p.lights.config).insert(cc, light);
    p.later(|p| p.save_config());
    Ok(json_answer(&answer))
}

fn light(f: &Fields) -> Result<(u8, Light), Refused> {
    let cc = f.int("cc")?;
    let mut light = Light::new(&f.text("mode")?, 127, &f.text("group")?);
    (light.kind, light.speed) = (f.text("anim_type")?, f.text("anim_speed")?);
    let cc = u8::try_from(cc).ok().filter(|cc| *cc <= 127);
    let cc = cc.ok_or_else(|| bad("cc must be 0–127"))?;
    if !MODES.iter().any(|(name, _)| *name == light.mode) {
        return Err(bad(
            "mode must be \"trigger\", \"momentary\", or \"exclusive\"",
        ));
    }
    if let Some(v) = f.any("color") {
        light.color = color(v).ok_or_else(|| bad("color must be 0–127 or a named color"))?;
    }
    if light.kind.is_empty() {
        return Ok((cc, light));
    }
    let known = |all: &[(&str, u8)], name: &str| all.iter().any(|a| a.0 == name);
    if !known(&KINDS, &light.kind) {
        return Err(bad(
            "anim_type must be \"oneshot\", \"pulse\", or \"blink\"",
        ));
    }
    if light.speed.is_empty() {
        light.speed = "8th".into();
    }
    if !known(&SPEEDS, &light.speed) {
        let text = "anim_speed must be \"24th\", \"16th\", \"8th\", \"quarter\", or \"half\"";
        return Err(bad(text));
    }
    if let Some(v) = f.any("anim_color") {
        light.second = color(v).ok_or_else(|| bad("anim_color must be 0–127 or a named color"))?;
    }
    Ok((cc, light))
}

fn forward(p: &Arc<Push>, r: Asked) -> Answered {
    if r.get() {
        let (on, to) = *lock(&p.midi.forward);
        let answer = json!({"client": to.client, "enabled": on, "port": to.port});
        return Ok(json_answer(&answer));
    }
    if !r.post() {
        return Err(wrong("GET or POST required"));
    }
    let f = r.fields("bad JSON")?;
    let (on, client, port) = (f.yes("enabled")?, f.number("client")?, f.number("port")?);
    let mut now = lock(&p.midi.forward);
    now.0 = on;
    if let Some(n) = client {
        now.1.client = n as u8;
    }
    if let Some(n) = port {
        now.1.port = n as u8;
    }
    Ok(json_answer(&json!({"enabled": on, "ok": true})))
}

/// Asks the Push for its 128 colours, one after the other.
fn palette(p: &Arc<Push>, r: Asked) -> Answered {
    if !r.get() {
        return Err(wrong("GET only"));
    }
    let all = p.midi.palette().map_err(failed)?;
    let one = |[i, r, g, b, w]: &[u16; 5]| {
        let hex = format!("#{r:02X}{g:02X}{b:02X}");
        json!({"index": i, "r": r, "g": g, "b": b, "w": w, "hex": hex})
    };
    Ok(json_answer(&Value::Array(all.iter().map(one).collect())))
}

fn mapping(p: &Arc<Push>, r: Asked) -> Answered {
    if r.get() {
        let rules = lock(&p.remap.0);
        return Ok(json_answer(&json!({
            "enabled": rules.on,
            "mappings": rules.rules_json(),
            "out_client": rules.client,
            "out_port": rules.port,
            "require_intercept": rules.only_intercept,
        })));
    }
    let answer = if r.post() {
        let rule = Rule::read(&r.fields("bad JSON")?)?;
        for (kind, text) in [
            (&rule.from, "src_type must be cc or note"),
            (&rule.to, "out_type must be cc or note"),
        ] {
            if !matches!(kind.as_str(), "cc" | "note") {
                return Err(bad(text));
            }
        }
        let key = rule.key();
        let mut rules = lock(&p.remap.0);
        rules.at.remove(&key);
        rules.all.insert(key.clone(), rule);
        json!({ "key": key })
    } else if r.delete() {
        let key = r.word("key");
        let mut rules = lock(&p.remap.0);
        if key.is_empty() {
            rules.all.clear();
            rules.at.clear();
        } else {
            rules.all.remove(&key);
            rules.at.remove(&key);
        }
        json!({"ok": true})
    } else {
        return Err(wrong("method not allowed"));
    };
    p.later(|p| p.save_config());
    Ok(json_answer(&answer))
}

fn mapping_config(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let f = r.fields("bad JSON")?;
    let (on, only) = (f.yes("enabled")?, f.yes("require_intercept")?);
    let to = address(
        &f,
        "out_client",
        "out_port",
        "out_client and out_port must be 0–255",
    )?;
    {
        let mut rules = lock(&p.remap.0);
        (rules.on, rules.only_intercept) = (on, only);
        (rules.client, rules.port) = (to.client, to.port);
    }
    p.later(|p| p.save_config());
    Ok(json_answer(&json!({"ok": true})))
}
