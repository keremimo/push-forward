//! Is this manifest signed by a key that is built into this program?
//!
//! The signature covers the bytes of the loose manifest.json, and the manifest has the hash of all
//! else. minisign, Ed25519, hashed format only. How we make and keep keys: keys/README.md.
//! Every doubt = refused. No setting, file or header can change that.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minisign_verify::{PublicKey, Signature};

/// Users see these.
pub const NOT_SIGNED: &str =
    "This update is not signed by us, so it was not installed. Nothing was changed.";
pub const OLDER: &str = "This update is older than one this Push has seen. Nothing was changed.";

/// Private halves of these are in src/update/testdata/sign: everybody has them.
const TEST_ONLY: [&str; 2] = [
    "RWSNQdUYI/UztobgALmW+YpxMHn9b7BS3GXKW/rENfpmy9CNskB1CNbq",
    "RWT1QLF3Vnevn3M2xzZbNTKLyBLW2GE/HtkQGMKYr+CsyEz/O5kVhnhP",
];

/// Both comments at their longest fit.
pub const MOST: u64 = 16 << 10;

pub const MANIFEST: &str = "manifest.json";

#[derive(Clone)]
pub struct Key {
    /// As minisign prints it, always 16 characters.
    pub number: String,
    raw: Vec<u8>,
    key: PublicKey,
}

impl Key {
    pub fn read(text: &str) -> Option<Key> {
        let raw = STANDARD.decode(text).ok()?;
        if raw.len() != 2 + 8 + 32 || !raw.starts_with(b"Ed") {
            return None;
        }
        Some(Key {
            number: number(&raw[2..10]),
            key: PublicKey::from_base64(text).ok()?,
            raw,
        })
    }

    /// File in the release with the signature by this key.
    pub fn asset(&self) -> String {
        format!("{MANIFEST}.{}.minisig", self.number)
    }
}

fn number(id: &[u8]) -> String {
    id.iter().rev().map(|b| format!("{b:02X}")).collect()
}

/// Of a bench build: own address, own key, own releases. Never published.
pub fn is_bench(version: &str) -> bool {
    version.ends_with("-bench")
}

/// The keys that this build trusts. Lists with space between, from Go's Makefile. Err: none.
pub fn built_in(version: &str, release: &str, bench: &str) -> Result<Vec<Key>, String> {
    if is_bench(version) {
        return read(bench);
    }
    let keys = read(release)?;
    let tests: Vec<_> = TEST_ONLY
        .iter()
        .filter_map(|text| Key::read(text))
        .collect();
    if tests.len() != TEST_ONLY.len() {
        return Err("the keys for tests cannot be read".into());
    }
    let for_tests = |key: &&Key| tests.iter().any(|test| test.raw[10..] == key.raw[10..]);
    match keys.iter().find(for_tests) {
        Some(key) => Err(format!("key {} is for tests only", key.number)),
        None => Ok(keys),
    }
}

/// One bad key: no keys.
fn read(list: &str) -> Result<Vec<Key>, String> {
    let read = |text: &str| {
        let bad = || format!("built-in key {text:?} is not a minisign Ed25519 key");
        Key::read(text).ok_or_else(bad)
    };
    list.split_ascii_whitespace().map(read).collect()
}

/// One good signature of the manifest by one of the keys: the number of that key.
pub fn verify(manifest: &[u8], signatures: &[Vec<u8>], keys: &[Key]) -> Option<String> {
    signatures.iter().find_map(|file| {
        let (id, signature) = signature(file)?;
        let good = |key: &&Key| {
            // checks file and signed comment. false: not the old format
            key.raw[2..10] == id && key.key.verify(manifest, &signature, false).is_ok()
        };
        keys.iter().find(good).map(|key| key.number.clone())
    })
}

/// Number of its key, and the signature. Hashed Ed25519 ("ED") only. We look first, and strictly:
/// a library may take the old format, sloppy base64 or \r.
fn signature(file: &[u8]) -> Option<(Vec<u8>, Signature)> {
    if file.len() as u64 > MOST || file.contains(&b'\r') {
        return None;
    }
    let text = std::str::from_utf8(file).ok()?;
    let lines: Vec<_> = text
        .strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect();
    let [comment, signature, signed, global] = lines[..] else {
        return None;
    };
    if !comment.starts_with("untrusted comment: ") || !signed.starts_with("trusted comment: ") {
        return None;
    }
    let raw = STANDARD.decode(signature).ok()?;
    if raw.len() != 2 + 8 + 64
        || !raw.starts_with(b"ED")
        || STANDARD.decode(global).ok()?.len() != 64
    {
        return None;
    }
    Some((raw[2..10].into(), Signature::decode(text).ok()?))
}

#[cfg(test)]
#[path = "tests/sign.rs"]
pub mod tests;
