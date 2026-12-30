//! Where the player left each plugin's window: the mouse, the part on the screen, the zoom. One small file
//! of ours, by bundle. Read whole, written whole.

use super::state::Place;
use crate::strip;
use crate::whole;
use serde_json::{Map, Value, json};
use std::io;
use std::path::Path;

const FILE: &str = "window-places.json";
/// Windows that the file keeps.
const MOST: usize = 200;
/// Bytes of the file: more is not ours.
const SIZE: u64 = 64 << 10;

fn all(dir: &Path) -> Map<String, Value> {
    let read = || {
        let file = whole::read(&dir.join(FILE), SIZE).ok()?;
        serde_json::from_slice::<Value>(&file).ok()
    };
    match read() {
        Some(Value::Object(all)) => all,
        _ => Map::new(),
    }
}

/// None: never open here, or the file says nothing that we can use.
pub(super) fn place_of(dir: &Path, bundle: &str) -> Option<Place> {
    let all = all(dir);
    let numbers = all.get(bundle)?.as_array()?;
    let numbers: Option<Vec<i32>> = numbers
        .iter()
        .map(|n| i32::try_from(n.as_i64()?).ok())
        .collect();
    let [x, y, left, top, zoom] = numbers?[..] else {
        return None;
    };
    let zoom = u32::try_from(zoom).ok()?;
    strip::ZOOMS.contains(&zoom).then_some(Place {
        pointer: (x, y),
        part: (left, top),
        zoom,
    })
}

/// The newest is the last one. Too many: the one that was not used for the longest time goes.
pub(super) fn keep_place(dir: &Path, bundle: &str, place: Place) -> io::Result<()> {
    let others = all(dir).into_iter().filter(|(name, _)| name != bundle);
    let mut all: Vec<(String, Value)> = others.collect();
    let extra = (all.len() + 1).saturating_sub(MOST);
    all.drain(..extra);
    let Place {
        pointer,
        part,
        zoom,
    } = place;
    let numbers = json!([pointer.0, pointer.1, part.0, part.1, zoom]);
    all.push((bundle.into(), numbers));
    let all: Map<String, Value> = all.into_iter().collect();
    whole::write(&dir.join(FILE), Value::Object(all).to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;
    use std::fs;

    fn place(x: i32) -> Place {
        Place {
            pointer: (x, 20),
            part: (-3, 4),
            zoom: 200,
        }
    }

    #[test]
    fn a_place_is_read_as_it_was_kept() {
        let folder = Folder::new();
        let dir = folder.0.join("own");
        assert_eq!(place_of(&dir, "A.vst3"), None, "no folder yet");
        keep_place(&dir, "A.vst3", place(10)).unwrap();
        keep_place(&dir, "B.vst3", place(11)).unwrap();
        keep_place(&dir, "A.vst3", place(12)).unwrap();
        assert_eq!(place_of(&dir, "A.vst3"), Some(place(12)));
        assert_eq!(place_of(&dir, "B.vst3"), Some(place(11)));
        assert_eq!(place_of(&dir, "C.vst3"), None);
    }

    #[test]
    fn a_file_that_says_nothing_is_no_place_and_is_made_new() {
        let folder = Folder::new();
        let file = folder.0.join(FILE);
        for bad in [
            "",
            "not JSON",
            "[1, 2]",
            r#"{"A.vst3": "here"}"#,
            r#"{"A.vst3": [1, 2, 3, 4]}"#,
            r#"{"A.vst3": [1, 2, 3, 4, 100, 6]}"#,
            r#"{"A.vst3": [1, 2, 3, 4, 33]}"#,
            r#"{"A.vst3": [1, 2, 3, 4, -100]}"#,
            r#"{"A.vst3": [1.5, 2, 3, 4, 100]}"#,
            r#"{"A.vst3": [99999999999, 2, 3, 4, 100]}"#,
        ] {
            fs::write(&file, bad).unwrap();
            assert_eq!(place_of(&folder.0, "A.vst3"), None, "{bad}");
        }
        keep_place(&folder.0, "A.vst3", place(7)).unwrap();
        assert_eq!(place_of(&folder.0, "A.vst3"), Some(place(7)));
        // one that is too large for us is not read at all
        fs::write(&file, vec![b' '; SIZE as usize + 1]).unwrap();
        assert_eq!(place_of(&folder.0, "A.vst3"), None);
    }

    #[test]
    fn the_file_does_not_grow_for_ever() {
        let folder = Folder::new();
        for n in 0..MOST + 5 {
            keep_place(&folder.0, &format!("{n}.vst3"), place(n as i32)).unwrap();
        }
        assert_eq!(all(&folder.0).len(), MOST);
        let last = format!("{}.vst3", MOST + 4);
        assert_eq!(place_of(&folder.0, &last), Some(place(MOST as i32 + 4)));
        // the oldest ones went
        assert_eq!(place_of(&folder.0, "4.vst3"), None);
        assert_eq!(place_of(&folder.0, "5.vst3"), Some(place(5)));
        // one that is there already takes nobody's place, and is the newest then
        keep_place(&folder.0, "5.vst3", place(1)).unwrap();
        assert_eq!(all(&folder.0).len(), MOST);
        keep_place(&folder.0, "new.vst3", place(2)).unwrap();
        assert_eq!(place_of(&folder.0, "5.vst3"), Some(place(1)));
        assert_eq!(place_of(&folder.0, "6.vst3"), None);
        assert!(fs::metadata(folder.0.join(FILE)).unwrap().len() < SIZE);
    }
}
