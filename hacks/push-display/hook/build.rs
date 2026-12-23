//! keep the hook's needed libraries to those of the C hook. linker looks in our folder first,
//! and finds two scripts there:
//! - libgcc_s.so: std wants it for stack unwinding. not every program of push3 surely has it.
//!   take the static twin into our file.
//! - libc.so: Debian's script without the loader (ld-linux). std's thread locals use
//!   __tls_get_addr from it. libc needs the loader anyway, so the name is always found.

use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let is = |key, want| env::var(key).is_ok_and(|v| v == want);
    if is("CARGO_CFG_TARGET_OS", "linux") && is("CARGO_CFG_TARGET_ENV", "gnu") {
        let out = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
        let script = |name, text| fs::write(Path::new(&out).join(name), text).expect("write");
        script("libgcc_s.so", "INPUT(-lgcc_eh)\n");
        script("libc.so", "GROUP(libc.so.6 libc_nonshared.a)\n");
        println!("cargo:rustc-link-search=native={out}");
    }
}
