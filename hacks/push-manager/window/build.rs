//! The Push has no /lib64: its loader for programs is in /lib.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux") {
        println!("cargo::rustc-link-arg-bins=-Wl,--dynamic-linker=/lib/ld-linux-x86-64.so.2");
    }
}
