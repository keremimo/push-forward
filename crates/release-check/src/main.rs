//! For scripts/sign-release.sh, on the owner's computer: do the files of a release fit together, and
//! would a Push with this version take it? The signature is checked by push-manager's own code, with the
//! keys that the Makefile builds into both.
//!
//!     release-check DIST NUMBER             archive and manifest in DIST, keys in the program
//!     release-check DIST NUMBER SIGNATURE   and is this signature by one of the keys?
//!
//! NUMBER is the one that package-release.sh prints. Everything is read from the archive, not from files
//! beside it. Prints the numbers of the keys, or the number of the one that signed.

#[allow(dead_code)] // push-manager uses all of it
#[path = "../../../hacks/push-manager/daemon/src/update/sign.rs"]
mod sign;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::read::MultiGzDecoder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sign::{Key, MANIFEST};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

const VERSION: Option<&str> = option_env!("PUSH_HACK_VERSION");
/// As brand.env and keys/ say. The program in the archive must have the same.
const KEYS: Option<&str> = option_env!("PUSH_HACK_RELEASE_KEYS");

const PROGRAM: &str = "push-manager/push-manager";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let done = match &args[..] {
        [dist, number] => check(dist.as_ref(), number, None),
        [dist, number, signature] => check(dist.as_ref(), number, Some(signature.as_ref())),
        _ => Err("usage: release-check DIST NUMBER [SIGNATURE]".into()),
    };
    match done {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("release-check: {why}");
            ExitCode::FAILURE
        }
    }
}

fn check(dist: &Path, number: &str, signature: Option<&Path>) -> Result<String, String> {
    let version = VERSION.unwrap_or_default();
    if version.is_empty() || sign::is_bench(version) {
        return Err(format!("version {version:?} is not for a release"));
    }
    let texts = KEYS.unwrap_or_default();
    let keys = sign::built_in(version, texts, "")?;
    if keys.is_empty() {
        let why = "this version has no keys built in, so it can never update (keys/README.md)";
        return Err(why.into());
    }
    let manifest = read(&dist.join(MANIFEST))?;
    let program = files(dist, &manifest, number, version)?;
    for (text, key) in texts.split_ascii_whitespace().zip(&keys) {
        let has = |part: &[u8]| part == text.as_bytes();
        if !program.windows(text.len()).any(has) {
            let number = &key.number;
            return Err(format!("key {number} is not in the push-manager of the archive"));
        }
    }
    let Some(signature) = signature else {
        let numbers: Vec<_> = keys.iter().map(|key| &*key.number).collect();
        return Ok(numbers.join("\n"));
    };
    let signature = read(signature)?;
    sign::verify(&manifest, &[signature.clone()], &keys).ok_or_else(|| why(&signature, &keys))
}

/// Is `manifest` of this version, for the archive in `dist`, and are the files in there the ones with this
/// number? Gives push-manager out of the archive.
fn files(dist: &Path, manifest: &[u8], number: &str, version: &str) -> Result<Vec<u8>, String> {
    let all: Value = serde_json::from_slice(manifest).map_err(|e| format!("{MANIFEST}: {e}"))?;
    if all["version"] != version {
        let has = &all["version"];
        return Err(format!("{MANIFEST} is for version {has}, not {version}"));
    }
    if all["layout"].as_u64().is_none_or(|n| n < 1) {
        return Err(format!("{MANIFEST} does not say which layout it needs"));
    }
    let name = all["tarball"]["name"].as_str().unwrap_or_default();
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err(format!("bad name of the archive: {name:?}"));
    }
    let archive = read(&dist.join(name))?;
    if !is(&archive, &all["tarball"]) {
        return Err(format!("the archive is not the one in {MANIFEST}"));
    }
    let mut files = unpack(&archive).map_err(|e| format!("archive: {e}"))?;
    files.remove(MANIFEST); // cannot be in its own list
    let line = |(name, data): (&String, &Vec<u8>)| format!("{}  {name}\n", hash(data));
    let mut lines: Vec<_> = files.iter().map(line).collect();
    lines.sort(); // as package-release.sh
    let got = hash(lines.concat().as_bytes());
    if got != number {
        return Err(format!(
            "the files in the archive have the number {got}, not {number}"
        ));
    }
    let listed = all["files"].as_array().map_or(&[][..], |all| all);
    if listed.len() != files.len() {
        return Err(format!("{MANIFEST} lists other files than the archive has"));
    }
    for one in listed {
        let path = one["path"].as_str().unwrap_or_default();
        if !files.get(path).is_some_and(|data| is(data, one)) {
            return Err(format!("{path} in the archive is not the one in {MANIFEST}"));
        }
    }
    files
        .remove(PROGRAM)
        .ok_or_else(|| format!("{PROGRAM} is not in the archive"))
}

/// Size and hash as this entry says.
fn is(data: &[u8], entry: &Value) -> bool {
    entry["sha256"] == *hash(data) && entry["size"] == data.len()
}

/// The files by their path below the one top folder.
fn unpack(archive: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    let mut from = tar::Archive::new(MultiGzDecoder::new(archive));
    for one in from.entries().map_err(|e| e.to_string())? {
        let mut one = one.map_err(|e| e.to_string())?;
        let kind = one.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        let whole = String::from_utf8_lossy(&one.path_bytes()).into_owned();
        let name = whole.split_once('/').map_or("", |(_, name)| name);
        if name.is_empty() || !kind.is_file() || files.contains_key(name) {
            return Err(format!("{whole:?} does not belong there"));
        }
        let mut data = Vec::new();
        one.read_to_end(&mut data).map_err(|e| e.to_string())?;
        files.insert(name.to_owned(), data);
    }
    Ok(files)
}

fn hash(data: &[u8]) -> String {
    let sum = Sha256::digest(data);
    sum.iter().map(|b| format!("{b:02x}")).collect()
}

/// Words for the owner. The answer is no already.
fn why(file: &[u8], keys: &[Key]) -> String {
    let text = String::from_utf8_lossy(file);
    let raw = text.lines().nth(1).and_then(|l| STANDARD.decode(l).ok());
    let Some(id) = raw.as_ref().and_then(|raw| raw.get(2..10)) else {
        return "not a signature".into();
    };
    let number: String = id.iter().rev().map(|b| format!("{b:02X}")).collect();
    match keys.iter().any(|key| key.number == number) {
        true => format!("the signature by key {number} is not good"),
        false => format!(
            "key {number} is not built into this version, so no Push would take the release"
        ),
    }
}

fn read(file: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))
}
