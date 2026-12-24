//! Rust part of Push Manager. Go starts it from memory and passes it single HTTP connections, over
//! standard input. Messages: plans/2026-12-23-rust-push-manager-files.md, "Interfaces".
#![deny(unsafe_code)] // allowed only in files/steps/range.rs

#[cfg(target_os = "linux")]
mod files;
#[cfg(target_os = "linux")]
mod link;
#[cfg(target_os = "linux")]
mod log;
#[cfg(target_os = "linux")]
mod picture;
#[cfg(target_os = "linux")]
mod query;
#[cfg(target_os = "linux")]
mod rest;
#[cfg(target_os = "linux")]
mod system;
#[cfg(all(test, target_os = "linux"))]
mod tests;
#[cfg(target_os = "linux")]
mod tmp;
#[cfg(target_os = "linux")]
mod web;

#[cfg(target_os = "linux")]
fn main() {
    // else it is the number in /proc/self/fd/N. pkill and /api/stats of others look at it
    let _ = rustix::thread::set_name(c"pm-parts");
    let mut ready = Vec::new();
    // system belongs to files: go-parts knows no name of its own for it
    if files::READY && system::READY {
        ready.push("files");
    }
    if picture::READY {
        ready.push("picture");
    }
    let routes = |app: std::sync::Arc<web::App>| {
        files::routes(app.clone())
            .merge(system::routes(app.clone()))
            .merge(picture::routes(app))
    };
    let e = web::run(&ready, routes);
    log::line(&format!("ends: {e}"));
    std::process::exit(1);
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("only for Linux");
    std::process::exit(1);
}
