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
