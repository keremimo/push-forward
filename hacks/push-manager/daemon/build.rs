//! The name of the product for `env!("PRODUCT")`. Builds in noVNC, and the program for plugin windows. scripts/rust-program.sh makes it first: it needs glibc,
//! we do not. Without it (tests) it is empty, and no window opens.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    // Set by the Makefile, from brand.env. Without it, in tests: the name in crates/compare/rec
    println!("cargo::rerun-if-env-changed=PUSH_HACK_NAME");
    let name = env::var("PUSH_HACK_NAME").unwrap_or("Push Hack".into());
    println!("cargo::rustc-env=PRODUCT={name}");
    println!("cargo::rerun-if-env-changed=PLUGIN_WINDOW");
    let program = env::var_os("PLUGIN_WINDOW").map(|path| {
        println!("cargo::rerun-if-changed={}", PathBuf::from(&path).display());
        fs::read(&path).expect("PLUGIN_WINDOW can be read")
    });
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it"));
    fs::write(out.join("plugin-window"), program.unwrap_or_default()).expect("OUT_DIR is ours");
    fs::write(out.join("novnc.rs"), novnc()).expect("OUT_DIR is ours");
}

/// `NOVNC`: name and text of each file, sorted. See front/pages.rs.
fn novnc() -> String {
    let here = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let top = here.join("../src/ui/novnc");
    println!("cargo::rerun-if-changed={}", top.display());
    let (mut folders, mut names) = (vec![top.clone()], Vec::new());
    while let Some(folder) = folders.pop() {
        for one in fs::read_dir(&folder).expect("noVNC is there") {
            let one = one.expect("noVNC can be read");
            if one.file_name().as_encoded_bytes().starts_with(b".") {
                continue; // of a Mac
            }
            let path = one.path();
            match path.is_dir() {
                true => folders.push(path),
                false => names.push(path),
            }
        }
    }
    let mut lines: Vec<_> = (names.iter())
        .map(|path| (path.strip_prefix(&top).expect("below it"), path))
        .collect();
    lines.sort_by_key(|(name, _)| name.to_string_lossy().into_owned());
    let line = |(name, path): &(&Path, &PathBuf)| format!("({name:?}, include_str!({path:?})),\n");
    let all: String = lines.iter().map(line).collect();
    format!("static NOVNC: &[(&str, &str)] = &[\n{all}];\n")
}
