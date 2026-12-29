//! Name and addresses come from brand.env, as in all our programs.
use std::fs::read_to_string;

fn main() {
    let brand = "../../brand.env";
    println!("cargo:rerun-if-changed={brand}");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let policy = read_to_string("tauri.conf.json").unwrap();
    for line in read_to_string(brand).unwrap().lines() {
        if let Some((key @ ("NAME" | "SLUG" | "HELP_URL" | "HOME_URL" | "UPDATE_URL"), value)) =
            line.split_once('=')
        {
            let value = value.trim_matches('"');
            println!("cargo:rustc-env=APP_{key}={value}");
            // the page asks there if this app is old, and may ask nobody else
            let server: Vec<&str> = value.splitn(4, '/').take(3).collect();
            assert!(
                key != "UPDATE_URL" || policy.contains(&server.join("/")),
                "tauri.conf.json, csp: connect-src must have the server of UPDATE_URL in brand.env"
            );
        }
    }
    // the page may call these and no others
    const COMMANDS: &[&str] = &[
        "brand",
        "newest",
        "begin",
        "trust",
        "ask_code",
        "answer",
        "add_key",
        "start",
        "watch",
        "report",
        "forget",
        "show",
        "sign_ins",
        "stop_sign_ins",
    ];
    let app = tauri_build::AppManifest::new().commands(COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(app)).unwrap();
}
