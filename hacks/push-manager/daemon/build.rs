//! Builds in the program for plugin windows. scripts/rust-program.sh makes it first: it needs glibc,
//! we do not. Without it (tests) it is empty, and no window opens.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-env-changed=PLUGIN_WINDOW");
    let program = env::var_os("PLUGIN_WINDOW").map(|path| {
        println!("cargo::rerun-if-changed={}", PathBuf::from(&path).display());
        fs::read(&path).expect("PLUGIN_WINDOW can be read")
    });
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it"));
    fs::write(out.join("plugin-window"), program.unwrap_or_default()).expect("OUT_DIR is ours");
}
