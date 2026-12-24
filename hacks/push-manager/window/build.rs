//! The Push has no /lib64: its loader for programs is in /lib. Not for tests, they run elsewhere.

use std::env::var;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let is = |key: &str, what: &str| var(key).is_ok_and(|now| now == what);
    if is("CARGO_CFG_TARGET_OS", "linux") && is("PROFILE", "release") {
        println!("cargo::rustc-link-arg-bins=-Wl,--dynamic-linker=/lib/ld-linux-x86-64.so.2");
    }
}
