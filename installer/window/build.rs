//! Name and addresses come from brand.env, as in all our programs.
use std::fs::read_to_string;

fn main() {
    let brand = "../../brand.env";
    println!("cargo:rerun-if-changed={brand}");
    for line in read_to_string(brand).unwrap().lines() {
        if let Some((key @ ("NAME" | "SLUG" | "INSTALLER_HELP_URL"), value)) = line.split_once('=')
        {
            println!("cargo:rustc-env=APP_{key}={}", value.trim_matches('"'));
        }
    }
    // the page may call these and no others
    const COMMANDS: &[&str] = &[
        "brand",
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
