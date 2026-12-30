//! Every name of both models. Push 2: numbers as in Ableton's Push2-map.json (push-interface).

use push_map::Model;
use std::fmt::Write;

#[test]
fn all_names() {
    let mut got = String::new();
    for model in [Model::Push2, Model::Push3] {
        for n in 0..128 {
            if let Some(name) = model.control(n) {
                let turns = model.is_encoder(n);
                writeln!(got, "{} cc {n} {name} {turns}", model.name()).unwrap();
            }
            if let Some(name) = model.touch(n) {
                writeln!(got, "{} note {n} {name}", model.name()).unwrap();
            }
        }
    }
    for (got, want) in got.lines().zip(include_str!("names.txt").lines()) {
        assert_eq!(got, want);
    }
    assert_eq!(got, include_str!("names.txt"));
}

/// Push 2: "Color" in Ableton's Push2-map.json.
#[test]
fn lights_with_colour() {
    let all = |model: Model| -> Vec<u8> { (0..128).filter(|&cc| model.is_rgb(cc)).collect() };
    let both = |cc: &u8| matches!(cc, 20..=27 | 36..=43 | 102..=109);
    let only_push_2 = [29, 60, 61, 85, 86, 89];
    let want: Vec<u8> = (0..128)
        .filter(|cc| both(cc) || only_push_2.contains(cc))
        .collect();
    assert_eq!(all(Model::Push2), want);
    let want: Vec<u8> = (0..128).filter(both).collect();
    assert_eq!(all(Model::Push3), want);
}
