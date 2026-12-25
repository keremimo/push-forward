//! Push Manager. Who is who: watch.rs. The old way works too: Go starts this program from memory and passes
//! it single HTTP connections, over standard input (link/go.rs). Messages:
//! plans/2026-12-23-rust-push-manager-files.md, "Interfaces".
#![deny(unsafe_code)] // allowed only in files/steps/range.rs

#[cfg(target_os = "linux")]
mod brand;
#[cfg(target_os = "linux")]
mod clock;
#[cfg(target_os = "linux")]
mod files;
#[cfg(target_os = "linux")]
mod flags;
#[cfg(target_os = "linux")]
mod folders;
#[cfg(target_os = "linux")]
mod front;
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
mod screen;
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
mod turns;
#[cfg(target_os = "linux")]
mod update;
#[cfg(target_os = "linux")]
mod watch;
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
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if link::from_go() {
        // else it is the number in /proc/self/fd/N. pkill and /api/stats of others look at it
        let _ = rustix::thread::set_name(c"pm-parts");
        web::exit(web::run(&ready(), routes));
    }
    if args.first().is_some_and(|arg| arg == flags::WORKER) {
        let _ = rustix::thread::set_name(c"pm-parts");
        web::exit(watch::worker(routes));
    }
    let code = match flags::read(&args) {
        flags::Do::Run(config, port) => watch::main(&config, port),
        flags::Do::Say(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            0
        }
        flags::Do::Finish(dir) => {
            let _ = rustix::thread::set_name(c"pm-update");
            update::finish::main(&dir)
        }
        flags::Do::End(code, text) => {
            eprintln!("{text}");
            code
        }
    };
    std::process::exit(code)
}

/// For Go: the slices that are finished.
#[cfg(target_os = "linux")]
fn ready() -> Vec<&'static str> {
    let mut ready = Vec::new();
    // system belongs to files: go-parts knows no name of its own for it
    if files::READY && system::READY {
        ready.push("files");
    }
    if picture::READY {
        ready.push("picture");
    }
    if screen::READY {
        ready.push("screen");
    }
    // one name for all: they share Live, the turn and the lock
    if plugins::READY && racks::READY && folders::READY && live::READY {
        ready.push("plugins");
    }
    // update and safe start: both change what the next start of Push finds
    if update::READY && safestart::READY {
        ready.push("updates");
    }
    if presets::READY {
        ready.push("presets");
    }
    if script::READY {
        ready.push("live");
    }
    ready
}

/// Of all slices.
#[cfg(target_os = "linux")]
fn routes(app: std::sync::Arc<web::App>) -> axum::Router {
    let mut routes = files::routes(app.clone())
        .merge(system::routes(app.clone()))
        .merge(front::pin::hides(
            app.pin.clone(),
            picture::routes(app.clone()),
        ))
        .merge(screen::routes(app.clone()));
    if let Some(script) = script::Script::new(&app.hello) {
        routes = routes.merge(script::routes(script));
    }
    if app.owns("updates") {
        routes = routes.merge(updates(&app));
    }
    if app.owns("presets") {
        routes = routes.merge(list_of_presets(&app));
    }
    let Some(owner) = owner::Owner::new(&app) else {
        return routes;
    };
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
}

/// Comes back when an update that was cut off is ended: before that nobody may ask.
#[cfg(target_os = "linux")]
fn updates(app: &std::sync::Arc<web::App>) -> axum::Router {
    let mut routes = axum::Router::new();
    if let Some(updates) = update::Updates::new(app) {
        updates.begin();
        routes = routes.merge(update::routes(updates));
    }
    if let Some(paths) = &app.hello.plugins {
        let asks = app.clone();
        let quiet = move || asks.quiet();
        let environment = app.hello.environment.clone();
        let guard = safestart::Guard::new(&paths.push_display, environment, quiet);
        let guard = std::sync::Arc::new(guard);
        let newest = guard.clone();
        let text = |e: safestart::Trouble| e.text().to_owned();
        app.link
            .on_newest(move |names| newest.set_newest(names).map_err(text));
        let changes = safestart::Changes::new(guard, app.link.clone());
        routes = routes.merge(safestart::routes(changes));
    }
    routes
}

/// And the line in Live's log.
#[cfg(target_os = "linux")]
fn list_of_presets(app: &std::sync::Arc<web::App>) -> axum::Router {
    let hello = &app.hello;
    if let (Some(plugins), Some(updates)) = (&hello.plugins, &hello.updates) {
        let (configs, hacks) = (plugins.configs.clone(), updates.hacks.clone());
        live_log::begin(configs, hacks, hello.version.clone());
    }
    let Some(paths) = hello.presets.clone() else {
        return axum::Router::new();
    };
    let presets = presets::Presets::new(paths);
    presets.begin();
    presets::routes(presets)
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("only for Linux");
    std::process::exit(1);
}
