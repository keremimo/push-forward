use super::*;
use aws_lc_rs::signature::Ed25519KeyPair;
use blake2::{Blake2b512, Digest};
use std::fs;
use std::path::PathBuf;

macro_rules! file {
    ($name:literal) => {
        include_bytes!(concat!("sign/", $name))
    };
}

/// All files that cases.txt names. Made with the real minisign, see README.md there.
fn fixture(name: &str) -> Vec<u8> {
    let all: &[(&str, &[u8])] = &[
        ("manifest.json", file!("manifest.json")),
        ("manifest-changed.json", file!("manifest-changed.json")),
        ("release.minisig", file!("release.minisig")),
        ("spare.minisig", file!("spare.minisig")),
        (
            "signature-changed.minisig",
            file!("signature-changed.minisig"),
        ),
        (
            "keynumber-changed.minisig",
            file!("keynumber-changed.minisig"),
        ),
        ("comment-changed.minisig", file!("comment-changed.minisig")),
        (
            "comment-signature-changed.minisig",
            file!("comment-signature-changed.minisig"),
        ),
        (
            "comment-signature-missing.minisig",
            file!("comment-signature-missing.minisig"),
        ),
        ("other.minisig", file!("other.minisig")),
        ("legacy.minisig", file!("legacy.minisig")),
        (
            "legacy-called-hashed.minisig",
            file!("legacy-called-hashed.minisig"),
        ),
        (
            "hashed-called-legacy.minisig",
            file!("hashed-called-legacy.minisig"),
        ),
        ("slhdsa.minisig2", file!("slhdsa.minisig2")),
        ("empty.minisig", file!("empty.minisig")),
        ("cut.minisig", file!("cut.minisig")),
        ("release.pub", file!("test-only-release.pub")),
        ("spare.pub", file!("test-only-spare.pub")),
        ("slhdsa.pub", file!("test-only-slhdsa.pub")),
        ("release.key", file!("test-only-release.key")),
        ("spare.key", file!("test-only-spare.key")),
    ];
    let found = all.iter().find(|(n, _)| *n == name);
    found.unwrap_or_else(|| panic!("{name}")).1.into()
}

fn line(name: &str) -> String {
    let text = String::from_utf8(fixture(name)).unwrap();
    text.lines().nth(1).unwrap().into()
}

pub fn key(name: &str) -> Key {
    Key::read(&line(&format!("{name}.pub"))).unwrap()
}

/// As `minisign -S` with a test key.
pub fn sign(name: &str, file: &[u8]) -> Vec<u8> {
    let raw = STANDARD.decode(line(&format!("{name}.key"))).unwrap();
    let (id, seed, public) = (&raw[54..62], &raw[62..94], &raw[94..126]);
    let pair = Ed25519KeyPair::from_seed_and_public_key(seed, public).unwrap();
    let signature = pair.sign(&Blake2b512::digest(file));
    let comment = "made by a test";
    let global = pair.sign(&[signature.as_ref(), comment.as_bytes()].concat());
    let whole = [b"ED", id, signature.as_ref()].concat();
    let (whole, global) = (STANDARD.encode(whole), STANDARD.encode(global));
    format!("untrusted comment: x\n{whole}\ntrusted comment: {comment}\n{global}\n").into()
}

#[test]
fn the_same_answers_as_in_go() {
    let text = include_str!("sign/cases.txt");
    let cases = text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let mut n = 0;
    for case in cases {
        let f: Vec<_> = case.split('|').map(str::trim).collect();
        let [name, file, signatures, keys, want] = f[..] else {
            panic!("{case}");
        };
        let signatures: Vec<_> = signatures.split_whitespace().map(fixture).collect();
        let keys: Vec<_> = keys.split_whitespace().map(key).collect();
        let want = (want != "refused").then(|| key(want).number);
        assert_eq!(verify(&fixture(file), &signatures, &keys), want, "{name}");
        n += 1;
    }
    assert_eq!(n, 19);
}

/// The copies here are those of Go's half.
#[test]
fn the_cases_are_those_of_go() {
    let ours = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/update/tests/sign");
    let go = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/update/testdata/sign");
    let Ok(all) = fs::read_dir(go) else {
        return; // only the crate is here
    };
    for one in all {
        let one = one.unwrap();
        assert_eq!(
            fs::read(one.path()).unwrap(),
            fs::read(ours.join(one.file_name())).unwrap()
        );
    }
}

/// Every byte counts, but for the first line: that comment is not signed.
#[test]
fn a_changed_byte_is_refused() {
    let (manifest, signature) = (fixture("manifest.json"), fixture("release.minisig"));
    let keys = [key("release"), key("spare")];
    let good = |m: &[u8], s: &[u8]| verify(m, &[s.to_vec()], &keys).is_some();
    assert!(good(&manifest, &signature));
    for i in 0..manifest.len() {
        let mut changed = manifest.clone();
        changed[i] ^= 1;
        assert!(!good(&changed, &signature), "manifest {i}");
    }
    let first = signature.iter().position(|b| *b == b'\n').unwrap();
    for i in first..signature.len() {
        for bit in [1, 2, 4, 32] {
            let mut changed = signature.clone();
            changed[i] ^= bit;
            assert!(!good(&manifest, &changed), "signature {i} {bit}");
        }
        assert!(
            i == signature.len() - 1 || !good(&manifest, &signature[..i]),
            "cut {i}"
        );
    }
}

#[test]
fn odd_files_are_refused() {
    let (manifest, good) = (fixture("manifest.json"), fixture("release.minisig"));
    let text = String::from_utf8(good.clone()).unwrap();
    let rest = &text[text.find('\n').unwrap()..];
    let long = "x".repeat(10 << 20);
    for (name, file) in [
        ("10 MB", text.clone() + &"\n".repeat(10 << 20)),
        ("10 MB comment", format!("untrusted comment: {long}{rest}")),
        ("more behind it", text.clone() + "x\n"),
        ("two in one", text.repeat(2)),
        (
            "carriage return",
            text.replacen("manifest.json\n", "manifest.json\r\n", 1),
        ),
        ("no first line", rest[1..].into()),
        (
            "not base64",
            "untrusted comment: x\n%%%\ntrusted comment: x\n%%%\n".into(),
        ),
        ("nothing but line ends", "\n\n\n\n".into()),
        (
            "comment not named",
            text.replacen("\ntrusted comment: ", "\nTrusted comment: ", 1),
        ),
    ] {
        assert_ne!(file, text, "{name}");
        assert_eq!(
            verify(&manifest, &[file.into()], &[key("release")]),
            None,
            "{name}"
        );
    }
    assert!(verify(&manifest, &[good], &[key("release")]).is_some());
    assert!(Key::read(&line("slhdsa.pub")).is_none());
}

#[test]
fn test_keys_are_for_bench_builds_only() {
    let (release, spare, slhdsa) = (line("release.pub"), line("spare.pub"), line("slhdsa.pub"));
    let numbers = |keys: Result<Vec<Key>, String>| {
        keys.map(|keys| keys.into_iter().map(|k| k.number).collect::<Vec<_>>())
    };
    let bench = |list: &str| numbers(built_in("0.2.1-bench", "", list));
    assert_eq!(bench(&format!("{release} {spare}")).unwrap().len(), 2);
    assert_eq!(bench(&release).unwrap(), ["B633F52318D5418D"]);
    assert!(bench("").unwrap().is_empty());
    for bad in [
        "x",
        &format!("{release} x"),
        &format!("{} {spare}", &release[..55]),
        &format!("{release} {slhdsa}"),
    ] {
        assert!(bench(bad).is_err(), "{bad}");
    }
    let other = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3"; // minisign's own
    for version in [
        "1.0.0",
        "1.0.0-beta.1",
        "0.2.1-alpha",
        "dev",
        "",
        "1.0.0-bench.1",
        "1.0.0-benchmark",
    ] {
        assert!(
            numbers(built_in(version, "", &release)).unwrap().is_empty(),
            "{version}"
        );
        for test in [&release, &spare] {
            assert!(
                built_in(version, &format!("{other} {test}"), "").is_err(),
                "{version}"
            );
        }
        assert!(built_in(version, &slhdsa, "").is_err());
        assert_eq!(
            numbers(built_in(version, other, &release)).unwrap(),
            ["E7620F1842B4E81F"]
        );
    }
}
