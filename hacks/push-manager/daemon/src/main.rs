//! Rust part of Push Manager. Go starts it from memory and passes it single HTTP connections, over
//! standard input. Messages: plans/2026-12-23-rust-push-manager-files.md, "Interfaces".
#![deny(unsafe_code)] // allowed only in files/steps/range.rs

#[cfg(target_os = "linux")]
mod clock;
#[cfg(target_os = "linux")]
mod files;
#[cfg(target_os = "linux")]
mod folders;
#[cfg(target_os = "linux")]
mod helpers;
#[cfg(target_os = "linux")]
mod https;
#[cfg(target_os = "linux")]
mod link;
#[cfg(target_os = "linux")]
mod live;
#[cfg(target_os = "linux")]
mod live_log;
#[cfg(target_os = "linux")]
mod log;
#[cfg(target_os = "linux")]
mod origin;
#[cfg(target_os = "linux")]
mod owner;
#[cfg(target_os = "linux")]
mod picture;
#[cfg(target_os = "linux")]
mod plugins;
#[cfg(target_os = "linux")]
mod presets;
#[cfg(target_os = "linux")]
mod query;
#[cfg(target_os = "linux")]
mod racks;
#[cfg(target_os = "linux")]
mod rest;
#[cfg(target_os = "linux")]
mod run;
#[cfg(target_os = "linux")]
mod safestart;
#[cfg(target_os = "linux")]
mod script;
#[cfg(target_os = "linux")]
mod semver;
#[cfg(target_os = "linux")]
mod short;
#[cfg(target_os = "linux")]
mod system;
#[cfg(all(test, target_os = "linux"))]
mod tests;
#[cfg(target_os = "linux")]
mod tmp;
#[cfg(target_os = "linux")]
mod update;
#[cfg(target_os = "linux")]
mod web;
#[cfg(target_os = "linux")]
mod whole;
#[cfg(target_os = "linux")]
mod winplugins;

#[cfg(target_os = "linux")]
fn main() {
    // before all else: it is no Rust part
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == live::GUARD)
    {
        std::process::exit(live::guard());
    }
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
    // one name for all: they share Live, the turn and the lock
    let plugins = plugins::READY && racks::READY && folders::READY && live::READY;
    if plugins {
        ready.push("plugins");
    }
    let routes = |app: std::sync::Arc<web::App>| {
        let routes = files::routes(app.clone())
            .merge(system::routes(app.clone()))
            .merge(picture::routes(app.clone()));
        let owner = owner::Owner::new(&app).filter(|_| plugins);
        let Some(owner) = owner else { return routes };
        let wine = winplugins::Host::new(&owner.app, std::path::Path::new("/data/push-hack"));
        let (live, racks) = (
            live::Live::new(owner.clone()),
            racks::Racks::new(owner.clone()),
        );
        routes
            .merge(live::routes(live.clone()))
            .merge(racks::routes(racks.clone()))
            .merge(folders::routes(owner.clone()))
            .merge(plugins::routes(
                owner,
                live,
                racks,
                Some(std::sync::Arc::new(wine)),
            ))
    };
    web::exit(web::run(&ready, routes))
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("only for Linux");
    std::process::exit(1);
}
