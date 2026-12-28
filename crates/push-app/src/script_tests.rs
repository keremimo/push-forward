use super::*;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn lines(s: &mut Script) -> Vec<Value> {
    let line = |t| {
        if let ToLive::Line(v) = t {
            v
        } else {
            panic!("{t:?}")
        }
    };
    s.take().into_iter().map(line).collect()
}
fn up(s: &mut Script, version: &str) {
    assert_eq!(s.hear(LiveMsg::Up(version.into()), ms(0)), Heard::Up);
}
fn ready() -> Script {
    let mut s = Script::new([0, 6, 2]);
    up(&mut s, "0.6.2");
    s
}
fn line(v: Value) -> LiveMsg {
    LiveMsg::Line(v)
}

#[test]
fn an_old_script_is_named() {
    let news = [
        ("0.6.2", true),
        ("0.6.10", true),
        ("0.10.0", true),
        ("1.0.0", true),
    ];
    let olds = [
        ("0.6.1", false),
        ("0.5.9", false),
        ("?", false),
        ("", false),
        ("0.6", false),
        ("0.6.x", false),
    ];
    for (v, good) in news.into_iter().chain(olds) {
        let mut s = Script::new([0, 6, 2]);
        assert_eq!(s.state(), State::Away);
        up(&mut s, v);
        assert_eq!(
            s.state(),
            if good { State::Ready } else { State::Old },
            "{v}"
        );
        assert_eq!(s.hear(LiveMsg::Lost, ms(1)), Heard::Lost);
        assert_eq!(s.state(), State::Away);
    }
}

#[test]
fn an_answer_names_its_question() {
    let mut s = ready();
    let a = s.ask("track", "get", json!({"track": 3}));
    let b = s.ask("transport", "stop", json!({}));
    let want = [
        json!({"id": a, "ns": "track", "cmd": "get", "track": 3}),
        json!({"id": b, "ns": "transport", "cmd": "stop"}),
    ];
    assert!(a != b && lines(&mut s) == want);
    assert!(lines(&mut s).is_empty()); // once
    let mut hear = |v| s.hear(line(v), ms(1));
    assert_eq!(
        hear(json!({"id": b, "ok": true, "data": {"x": 1}})),
        Heard::Answer {
            id: b,
            data: Ok(json!({"x": 1}))
        }
    );
    assert_eq!(
        hear(json!({"id": a, "ok": false, "error": "bad_ref"})),
        Heard::Answer {
            id: a,
            data: Err(Refused {
                code: "bad_ref".into(),
                data: Value::Null
            })
        }
    );
    assert_eq!(
        hear(json!({"id": a})),
        Heard::Answer {
            id: a,
            data: Err(Refused {
                code: "failed".into(),
                data: Value::Null
            })
        }
    );
    assert_eq!(
        hear(json!({"t": "event", "topic": "song", "data": [1]})),
        Heard::Topic {
            name: "song".into(),
            data: json!([1])
        }
    );
    assert_eq!(hear(json!({"what": 1})), Heard::Nothing);
    assert_eq!(hear(json!(7)), Heard::Nothing);
}

/// After a new connection an old answer must not look like one to a new question.
#[test]
fn numbers_never_come_again() {
    let mut s = ready();
    let old = s.ask("track", "get", json!({}));
    s.hear(LiveMsg::Lost, ms(1));
    assert!(s.take().is_empty()); // what did not go out is of the old Live
    up(&mut s, "0.6.2");
    assert!(s.ask("track", "get", json!({})) > old);
}

#[test]
fn topics_go_on_and_off_once() {
    let mut s = Script::new([0, 6, 2]);
    let all = [("edit", true), ("song", true), ("position", false)];
    s.topics(&all);
    assert!(s.take().is_empty()); // nobody there
    up(&mut s, "0.6.1");
    s.topics(&all);
    assert!(s.take().is_empty()); // too old
    up(&mut s, "0.6.2");
    s.topics(&all);
    let out = lines(&mut s);
    assert_eq!(
        (&out[0]["cmd"], &out[0]["topics"], out.len()),
        (&json!("subscribe"), &json!(["edit", "song"]), 1)
    ); // in this order
    s.topics(&all);
    assert!(s.take().is_empty());
    s.topics(&[("edit", true), ("song", false), ("position", true)]);
    let out: Vec<_> = lines(&mut s)
        .iter()
        .map(|v| (v["cmd"].clone(), v["topics"].clone()))
        .collect();
    assert_eq!(
        out,
        [
            (json!("subscribe"), json!(["position"])),
            (json!("unsubscribe"), json!(["song"]))
        ]
    );
    // a new Live sends nothing by itself
    s.hear(LiveMsg::Lost, ms(1));
    up(&mut s, "0.6.2");
    s.topics(&[("edit", true)]);
    assert_eq!(lines(&mut s)[0]["topics"], json!(["edit"]));
}

#[test]
fn a_silent_live_is_asked_then_given_up() {
    let mut s = ready();
    s.wake(ms(10_000)); // the screen is ours from now on: the time before does not count
    let mut out = vec![];
    let mut gone = None;
    for t in (10_000..30_000).step_by(25) {
        if s.tick(ms(t)) {
            gone.get_or_insert(t);
        }
        out.extend(s.take().into_iter().map(|m| (t, m)));
    }
    assert_eq!(gone, Some(18_000));
    assert!(
        matches!(&out[..], [(13_000, ToLive::Line(v)), (18_000, ToLive::HangUp)] if v["cmd"] == "hello"),
        "{out:?}"
    );
    assert_eq!(s.state(), State::Away);
}

#[test]
fn any_line_shows_that_live_is_there() {
    let mut s = ready();
    s.wake(ms(0));
    for t in (0..20_000).step_by(25) {
        assert!(!s.tick(ms(t)));
        // it answers only the hello
        if let Some(ToLive::Line(v)) = s.take().pop() {
            assert_eq!(
                s.hear(line(json!({"id": v["id"], "ok": true, "data": {}})), ms(t)),
                Heard::Answer {
                    id: v["id"].as_u64().unwrap(),
                    data: Ok(json!({}))
                }
            );
        }
    }
    assert_eq!(s.state(), State::Ready);
}

#[test]
fn nobody_there_is_not_asked() {
    let mut s = Script::new([0, 6, 2]);
    assert!((0..20_000).step_by(25).all(|t| !s.tick(ms(t))));
    assert!(s.take().is_empty());
}

/// For example the names that would have been right.
#[test]
fn an_error_can_say_more() {
    let mut s = ready();
    let id = s.ask("track", "set", json!({"input": "x"}));
    let got = s.hear(
        line(json!({"id": id, "ok": false, "error": "bad_routing", "data": {"valid": ["Ext"]}})),
        ms(1),
    );
    assert_eq!(
        got,
        Heard::Answer {
            id,
            data: Err(Refused {
                code: "bad_routing".into(),
                data: json!({"valid": ["Ext"]})
            })
        }
    );
}

#[test]
fn an_argument_cannot_take_the_number() {
    let mut s = ready();
    let id = s.ask("clip", "get", json!({"id": 1000, "ns": "x", "cmd": "y"}));
    let v = &lines(&mut s)[0];
    assert_eq!(
        (v["id"].as_u64(), &v["ns"], &v["cmd"]),
        (Some(id), &json!("clip"), &json!("get"))
    );
}

/// Closed for a while: nobody called tick, and with no topics on Live had nothing to say.
#[test]
fn silence_counts_only_while_we_tick() {
    let mut s = ready();
    for t in (0..2000).step_by(25) {
        assert!(!s.tick(ms(t)));
    }
    assert!(!s.tick(ms(60_000)));
    assert!(s.take().is_empty() && s.state() == State::Ready);
    assert!(!s.tick(ms(60_025)));
    // from then on it does
    assert_eq!(
        (60_050..90_000).step_by(25).find(|&t| s.tick(ms(t))),
        Some(68_000)
    );
}

/// Nobody asked for the answer to a subscribe, so the log has to say it.
#[test]
fn refused_topics_are_named() {
    let mut s = ready();
    s.topics(&[("tempoo", true)]);
    let id = lines(&mut s)[0]["id"].as_u64().unwrap();
    assert_eq!(
        s.hear(
            line(json!({"id": id, "ok": false, "error": "unknown_topic"})),
            ms(1)
        ),
        Heard::Nothing
    );
    s.topics(&[("tempoo", true)]);
    assert!(s.take().is_empty()); // not again and again
    s.topics(&[("tempoo", false), ("song", true)]);
    let ids: Vec<_> = lines(&mut s)
        .iter()
        .map(|v| v["id"].as_u64().unwrap())
        .collect();
    for id in ids {
        assert_eq!(
            s.hear(line(json!({"id": id, "ok": true, "data": {}})), ms(1)),
            Heard::Nothing
        );
    }
}
