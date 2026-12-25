//! What Push Manager in Go wrote. Its code is gone: this cannot be made again.

use super::*;
use serde_json::Value;
use std::os::unix::ffi::OsStrExt;

fn recorded(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugins/testdata");
    fs::read(folder.join(name)).unwrap()
}

fn json(name: &str) -> Value {
    serde_json::from_slice(&recorded(name)).unwrap()
}

/// base64, as Go writes bytes.
fn bytes(text: &Value) -> Vec<u8> {
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let text = text.as_str().unwrap().bytes().filter(|b| *b != b'=');
    let (mut out, mut waits, mut bits) = (Vec::new(), 0u32, 0);
    for b in text {
        waits = waits << 6 | letters.iter().position(|l| *l == b).unwrap() as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((waits >> bits) as u8);
        }
    }
    out
}

#[test]
fn the_state_has_the_bytes_of_go() {
    let names = [
        "empty", "restart", "ready", "removing", "staged", "dropped", "pending", "shares", "sets",
        "leaving", "quotes", "umlauts",
    ];
    for name in names {
        let go = recorded(&format!("state-{name}.json"));
        let state = State::read(&go).unwrap();
        assert_eq!(state == State::default(), name == "empty", "{name}");
        let ours = String::from_utf8(state.write()).unwrap();
        assert_eq!(ours, String::from_utf8(go).unwrap(), "{name}");
    }
}

#[test]
fn a_bundle_has_the_hash_of_go() {
    let all = json("hashes.json");
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), 8);
    for one in all {
        let folder = Temp::new();
        let at = folder.0.join("X.vst3");
        fs::create_dir(&at).unwrap();
        for name in one["folders"].as_array().into_iter().flatten() {
            fs::create_dir_all(at.join(name.as_str().unwrap())).unwrap();
        }
        for file in one["files"].as_array().into_iter().flatten() {
            let path = at.join(file["path"].as_str().unwrap());
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, file["data"].as_str().unwrap()).unwrap();
            if let Some(mode) = file["mode"].as_u64() {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode as u32)).unwrap();
            }
        }
        assert_eq!(hash_at(at).unwrap(), one["hash"].as_str().unwrap(), "{one}");
    }
}

#[test]
fn names_are_those_of_go() {
    let all = json("names.json");
    let (clean, free) = (all["clean"].as_array(), all["free"].as_array());
    let (clean, free) = (clean.unwrap(), free.unwrap());
    assert_eq!(clean.len() + free.len(), 40);
    for one in clean {
        let name = bytes(&one["in"]);
        let ours = clean_name(&name);
        assert_eq!(
            ours,
            one["out"].as_str().unwrap(),
            "{}",
            OsStr::from_bytes(&name).display()
        );
        assert_eq!(clean_name(ours.as_bytes()), ours);
    }
    for one in free {
        let taken = one["taken"].as_array().into_iter().flatten();
        let taken: Vec<_> = taken.map(|name| name.as_str().unwrap()).collect();
        let ours = free_name(one["base"].as_str().unwrap(), |name| taken.contains(&name));
        assert_eq!(ours, one["out"].as_str().unwrap());
    }
}

#[test]
fn a_bad_state_file() {
    let bad = [
        ("", "EOF"),
        ("{", "EOF"),
        ("null", "unknown version 0"),
        ("{}", "unknown version 0"),
        (r#"{"version": 2}"#, "unknown version 2"),
        (r#"{"version": 1} x"#, "trailing"),
        (r#"{"version": 1, "packs": 3}"#, "packs: not a list"),
        (r#"{"version": 1, "Packs": []}"#, "Packs: wrong case"),
        (
            r#"{"version": 1, "plugins": [{"ID": "x"}]}"#,
            "ID: wrong case",
        ),
        (
            r#"{"version": 1, "plugins": [{"id": 3}]}"#,
            "id: not a text",
        ),
        ("[]", "not an object"),
    ];
    for (text, why) in bad {
        let sh = Shop::new();
        sh.add("Vital", "P", &["A"]);
        sh.put(sh.dir("state.json"), text);
        let job = sh.new_job();
        let from = sh.files(&job, &[("B.vstpreset", "b")]);
        sh.put(sh.preset("Vital/Lost.new/A.vstpreset"), "x");
        let before = tree(&sh.top);
        want_err(sh.load(), why);
        want_err(sh.load(), "p/state.json: ");
        let p = Pack {
            plugin: "Vital".into(),
            name: "Q".into(),
            ..Pack::default()
        };
        want_err(sh.add_pack(&job, p, &from), why);
        want_err(sh.remove_pack("Vital", "P"), why);
        want_err(sh.mark_remove("vital"), why);
        assert!(sh.clean_up().error.contains(why));
        assert!(sh.fill_empty().error.contains(why));
        assert!(sh.tidy().error.contains(why));
        assert!(sh.restart().error.contains(why));
        assert_eq!(tree(&sh.top), before);
        sh.want_file(sh.dir("state.json"), text);
    }
    assert_eq!(Shop::new().state(), State::default());
}

#[test]
fn what_go_reads_too() {
    let text = br#"{"version": 1, "new": 3, "plugins": [{"id": "x", "bundles": null, "phase": "other"}, {}],
        "packs": [{"files": {"/a": "b"}, "removing": false}], "pending": null}"#;
    let state = State::read(text).unwrap();
    assert_eq!((state.plugins.len(), state.packs.len()), (2, 1));
    assert_eq!(state.plugins[0].phase, "other");
    assert_eq!(state.packs[0].files["/a"], "b");
}
