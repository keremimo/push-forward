//! Shared by the tests of the screens: a Push without devices, and what crates/compare recorded from Go.

use super::ask::{Answer, Ask};
use super::*;
use crate::tests::part::Part;
use serde_json::Value;
use std::io::ErrorKind;

/// Nobody answers.
struct Nobody;

impl Ask for Nobody {
    fn ask(&self, _: &str, _: &str, _: &[u8], _: Duration) -> Answer {
        Err(ErrorKind::NotFound.into())
    }
}

pub fn push() -> (Arc<Push>, Part) {
    push_with(Box::new(Nobody), |_| {})
}

pub fn push_with(ask: Box<dyn Ask>, change: impl FnOnce(&mut Value)) -> (Arc<Push>, Part) {
    let part = Part::with(|hello| {
        hello["version"] = "1.2.3".into();
        change(hello);
    });
    let top = std::fs::canonicalize(&part.folder.0).unwrap();
    let dir = |name: &str| {
        let dir = top.join("screen").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let at = At {
        own: dir("own"),
        display: dir("display"),
        hacks: dir("hacks"),
        etc: dir("etc"),
        scripts: dir("scripts"),
        vst3: dir("vst3"),
        icons: dir("icons"),
        bridge: SocketAddr::from(([127, 0, 0, 1], 9)),
        catalog: 9,
        ports: || Ok(Vec::new()),
    };
    (Push::new(part.app.clone(), at, ask), part)
}

/// Lines of a file in crates/compare/rec.
pub fn recording(file: &str) -> Vec<Value> {
    let path = format!("{}/../../../crates/compare/rec/{file}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// FNV-1a, as in the recordings.
pub fn hash(bytes: impl IntoIterator<Item = u8>) -> String {
    let step = |h: u64, b: u8| (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    format!("{:016x}", bytes.into_iter().fold(0xcbf29ce484222325, step))
}

pub fn hash_canvas(c: &push_draw::Canvas) -> String {
    hash(c.pixels().iter().flat_map(|p| [p.r, p.g, p.b, p.a]))
}
