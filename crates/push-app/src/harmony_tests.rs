//! Against what the Go code did, from which other add-ons have their half: `rec/harmony.txt`. The meaning of each line is
//! at its test.

use super::*;
use serde_json::Value;

fn lines(what: &str) -> Vec<Vec<Value>> {
    let all = include_str!("rec/harmony.txt").lines();
    let all = all.map(|l| serde_json::from_str::<Vec<Value>>(l).unwrap());
    let some: Vec<_> = all.filter(|l| l[0] == what).collect();
    assert!(!some.is_empty(), "{what}");
    some
}
fn int(v: &Value) -> i64 {
    v.as_i64().unwrap()
}
/// -1: none.
fn note(v: &Value) -> Option<u8> {
    u8::try_from(int(v)).ok()
}
fn mask(v: &Value) -> u16 {
    int(v) as u16
}
/// [key, scale, root, chord, bass, playing, armed]
fn harmony(v: &Value) -> Harmony {
    Harmony {
        key: note(&v[0]),
        scale: mask(&v[1]),
        root: note(&v[2]),
        chord: mask(&v[3]),
        bass: note(&v[4]),
        playing: v[5] == true,
        armed: v[6] == true,
    }
}
fn bytes(v: &Value) -> Vec<u8> {
    let t = v.as_str().unwrap();
    (0..t.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&t[i..i + 2], 16).unwrap())
        .collect()
}

/// One value for each of the 4096 sets of notes.
#[test]
fn every_set_of_notes_has_the_name_and_the_parts_as_from_go() {
    let of = |what: &str| lines(what).remove(0)[1].as_array().unwrap().clone();
    let (names, found, modes) = (of("names"), of("detected"), of("modes"));
    let (thirds, fifths, sevenths) = (of("thirds"), of("fifths"), of("sevenths"));
    assert_eq!(names.len(), 4096);
    for m in 0..4096_u16 {
        let i = usize::from(m);
        assert_eq!(name(0, m, None), names[i], "{m:03x}");
        let notes: Vec<_> = (0..12).filter(|&n| has(m, n)).map(|n| 48 + n).collect();
        assert_eq!(
            detect(&notes).map_or(String::new(), |c| c.name),
            found[i],
            "{m:03x}"
        );
        assert_eq!(
            (third(m), fifth(m), seventh(m)),
            (note(&thirds[i]), note(&fifths[i]), note(&sevenths[i])),
            "{m:03x}"
        );
        let h = Harmony {
            root: Some(0),
            chord: m,
            ..Harmony::default()
        };
        assert_eq!(h.scale_of_chord(), mask(&modes[i]), "{m:03x}");
        assert!((0..12).all(|r| from_c(seen_from(m, r), r) == m));
    }
}

#[test]
fn messages_have_the_same_bytes_as_from_go() {
    for l in lines("message") {
        let (h, want) = (harmony(&l[1]), bytes(&l[3]));
        let after = int(&l[2]) as u16;
        assert_eq!(
            Message::Harmony { harmony: h, after }.bytes(),
            want,
            "{h:?}"
        );
        let after = after.min(LATEST);
        assert_eq!(
            Message::read(&want),
            Some(Message::Harmony { harmony: h, after })
        );
    }
    for (l, m) in lines("short").iter().zip([Message::Alive, Message::Bye]) {
        assert_eq!(m.bytes(), bytes(&l[2]));
        assert_eq!(Message::read(&m.bytes()), Some(m));
    }
    for l in lines("scale") {
        assert_eq!(harmony(&l[1]).scale_of_chord(), mask(&l[2]), "{l:?}");
    }
}

/// Cut, longer, or with a wrong byte: null, or [type, harmony, after].
#[test]
fn a_broken_message_is_refused_where_go_refuses_it() {
    for l in lines("read") {
        let want = l[2].as_array().map(|w| match int(&w[0]) {
            1 => Message::Harmony {
                harmony: harmony(&w[1]),
                after: int(&w[2]) as u16,
            },
            2 => Message::Alive,
            3 => Message::Bye,
            other => Message::Other(other as u8),
        });
        assert_eq!(Message::read(&bytes(&l[1])), want, "{l:?}");
    }
    for no in [
        &[][..],
        &[0xF0],
        &[0xF0, 0xF7],
        &START,
        &[0xF0, 0x7D, 0x50, 0x48, 1, 0xF7],
    ] {
        assert_eq!(Message::read(no), None);
    }
}

/// Notes, then root, mask, bass and the two names.
#[test]
fn chords_are_the_same_as_from_go() {
    for l in lines("chord") {
        let notes: Vec<_> = l[1]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| int(n) as u8)
            .collect();
        let c = detect(&notes).unwrap();
        assert_eq!(
            (Some(c.root), c.mask, Some(c.bass)),
            (note(&l[2]), mask(&l[3]), note(&l[4])),
            "{l:?}"
        );
        assert_eq!(
            (&l[5], &l[6]),
            (
                &c.name.clone().into(),
                &name(c.root, c.mask, Some(c.bass)).into()
            )
        );
    }
}

/// Chords as [root, mask, bass], then key, scale, how sure, and if that is enough.
#[test]
fn keys_are_the_same_as_from_go() {
    for l in lines("key") {
        let mut k = KeyFinder::default();
        for c in l[1].as_array().unwrap() {
            k.add(int(&c[0]) as u8, mask(&c[1]), note(&c[2]));
        }
        let (key, scale, sure) = k.best();
        assert_eq!((Some(key), scale), (note(&l[2]), mask(&l[3])), "{l:?}");
        assert_eq!(format!("{sure:.9}"), l[4], "{l:?}");
        assert_eq!(k.key(), (l[5] == true).then_some((key, scale)));
    }
}

/// What came in as [ms, note, on], and the chords that came out as [ms, name]. Asked each 10 ms.
#[test]
fn played_notes_become_the_same_chords_as_from_go() {
    for l in lines("played") {
        let mut g = Grouper::default();
        let mut notes = l[1].as_array().unwrap().iter().peekable();
        let mut got = vec![];
        for ms in (0..600).step_by(10) {
            let at = Duration::from_millis(ms);
            while let Some(n) = notes.next_if(|n| n[0] == ms) {
                match int(&n[1]) as u8 {
                    note if n[2] == true => g.note_on(note, at),
                    note => g.note_off(note),
                }
            }
            if let Some(c) = g.due(at) {
                assert_eq!(g.last(), Some(&c));
                got.push(serde_json::json!([ms, c.name]));
            }
        }
        assert_eq!(l[2].as_array().cloned().unwrap_or_default(), got);
    }
}

#[test]
fn a_hand_on_the_pads() {
    let ms = Duration::from_millis;
    let mut g = Grouper::default();
    let chord = |g: &mut Grouper, at| g.due(ms(at)).map(|c| c.name);
    g.note_on(60, ms(0));
    g.note_on(64, ms(5));
    assert_eq!(chord(&mut g, 20), None); // not all fingers yet
    g.note_on(67, ms(12));
    assert_eq!(chord(&mut g, 45).unwrap(), "C");
    g.note_off(64);
    assert_eq!(chord(&mut g, 200), None);
    // short: let go before it was named
    g.note_off(60);
    g.note_off(67);
    for n in [57, 60, 64] {
        g.note_on(n, ms(500));
        g.note_off(n);
    }
    assert_eq!(chord(&mut g, 540).unwrap(), "Am");
    for n in [57, 60, 64] {
        g.note_on(n, ms(800));
    }
    assert_eq!(chord(&mut g, 900), None); // the same again
    g.note_on(67, ms(1000));
    assert_eq!(chord(&mut g, 1040).unwrap(), "Am7");
}
