//! Push Catalog: installs hacks on the Push and turns them on and off. Web page on port 7702,
//! and three commands for an update of the system: -repair, -suspend, -resume.
#![forbid(unsafe_code)]

mod archive;
mod catalog;
mod config;
mod fetch;
mod file;
mod flags;
mod hack_json;
mod live_devices;
mod lock;
mod log;
#[path = "../../../push-manager/daemon/src/names.rs"]
mod names; // one rule for both programs
mod origin;
mod places;
mod service;
mod store;
mod web;

use flags::{Run, Verb};
use lock::LockError;
use places::Places;
use std::ffi::OsString;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;
use web::{Say, Store};

/// Set by the Makefile, from VERSION and brand.env.
const VERSION: &str = match option_env!("PUSH_HACK_VERSION") {
    Some(v) => v,
    None => "dev",
};
const NAME: &str = match option_env!("PUSH_HACK_NAME") {
    Some(n) => n,
    None => "dev",
};

/// Exit code when another one has the lock (EX_TEMPFAIL): Push Manager can tell it from a failure.
const EXIT_BUSY: i32 = 75;

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(run(&args));
}

fn run(args: &[OsString]) -> i32 {
    let (out, err) = (&mut std::io::stdout(), &mut std::io::stderr());
    let (config, addr) = match flags::parse(args) {
        Ok(Run::Daemon { config, addr }) => (config, addr),
        Ok(Run::Version) => {
            let _ = writeln!(out, "{VERSION}");
            return 0;
        }
        Ok(Run::Help) => {
            let _ = err.write_all(usage().as_bytes());
            return 0;
        }
        Ok(Run::Once(verb)) => {
            let work = match verb {
                Verb::Repair => store::repair,
                Verb::Suspend => store::suspend,
                Verb::Resume => store::resume,
            };
            let places = Places::from_env();
            return once(
                verb,
                &places.push_hack,
                web::LOCK_WAIT,
                |say| work(&places, say),
                out,
                err,
            );
        }
        Err((code, text)) => {
            let _ = write!(
                err,
                "{text}\n{}",
                if code == 2 { usage() } else { String::new() }
            );
            return code;
        }
    };
    let config = match config::load(&config) {
        Ok((config, note)) => {
            note.iter().for_each(|n| log::line(n));
            config
        }
        Err(e) => {
            log::line(&e);
            return 1;
        }
    };
    let mut places = Places::from_env();
    let mut registry = config.registry;
    if registry.is_empty() {
        registry = std::env::var("PUSH_CATALOG_REGISTRY").unwrap_or_default();
    } else {
        places.env.push(("PUSH_CATALOG_REGISTRY", registry.clone()));
    }
    remember(&places.push_hack, |say| {
        if let Err(e) = store::install::clean(&places, say) {
            log::line(&format!("catalog-tmp: {e}"));
        }
        store::remember(&places, say)
    });
    let addr = addr.unwrap_or_else(|| format!(":{}", config.port));
    let end = web::listen(&addr).and_then(|listener| {
        log::line(&format!(
            "push-catalog listening on {addr} (registry: {registry})"
        ));
        web::serve(listener, Store::new(places, registry))
    });
    if let Err(e) = end {
        log::line(&format!("listen {addr}: {e}"));
        return 1;
    }
    0 // TERM
}

fn usage() -> String {
    format!(
        "Usage of push-catalog:
  -config FILE   path to hack.json (default hack.json)
  -addr ADDRESS  listen here (default :PORT, with the port from the config)
  -version       print the {NAME} release this program is from and exit
  -repair        after a system update: bring back the services of the add-ons and exit (run as root)
  -suspend       before a system update: turn off the add-ons, keep the list, and exit (run as root)
  -resume        turn the listed add-ons on again and exit (run as root)
"
    )
}

/// -repair, -suspend, -resume. Gives the exit code.
fn once(
    verb: Verb,
    dir: &Path,
    wait: Duration,
    work: impl FnOnce(Say) -> Result<(), ()>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let _lock = match lock::take(dir, wait) {
        Ok(lock) => lock,
        Err(LockError::Busy) => {
            let _ = writeln!(err, "{}", LockError::Busy);
            return EXIT_BUSY;
        }
        Err(e) => {
            log::line(&format!("{}: {e}", verb.name()));
            return 1;
        }
    };
    let mut say = |line: &str| {
        let _ = writeln!(out, "{line}");
    };
    if careful(work, &mut say).is_err() {
        1
    } else {
        0
    }
}

/// A panic is one more failure with an `error:` line.
fn careful(work: impl FnOnce(Say) -> Result<(), ()>, say: Say) -> Result<(), ()> {
    catch_unwind(AssertUnwindSafe(|| work(&mut *say))).unwrap_or_else(|_| {
        say(web::BUG);
        Err(())
    })
}

/// At the start of the daemon: no list of hacks that are on yet: make it now, before a system
/// update can. Lock taken: skip, next start does it.
fn remember(dir: &Path, work: impl FnOnce(Say) -> Result<(), ()>) {
    let _lock = match lock::take(dir, Duration::ZERO) {
        Ok(lock) => lock,
        Err(LockError::Busy) => return,
        Err(e) => return log::line(&format!("remember: {e}")),
    };
    let mut said = Vec::new();
    let done = careful(work, &mut |line| said.push(line.to_string()));
    if done.is_err() || !said.is_empty() {
        log::line(&format!("remember: {}", said.join(" | ")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lock::tests::Folder;
    use std::cell::Cell;

    const SHORT: Duration = Duration::from_millis(200);

    // lock_test.go, TestFlagExitCodes
    #[test]
    fn exit_codes_and_output() {
        let t = Folder::new();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let good = |say: Say| {
            say(">> a: on");
            say("error: b");
            Ok(())
        };
        assert_eq!(once(Verb::Resume, &t.0, SHORT, good, &mut out, &mut err), 0);
        assert_eq!(
            (String::from_utf8(out).unwrap(), err.len()),
            (">> a: on\nerror: b\n".into(), 0)
        ); // all on stdout
        assert_eq!(
            once(
                Verb::Repair,
                &t.0,
                SHORT,
                |_| Err(()),
                &mut Vec::new(),
                &mut err
            ),
            1
        );

        let _held = lock::take(&t.0, Duration::from_secs(5)).unwrap();
        for verb in [Verb::Repair, Verb::Suspend, Verb::Resume] {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            assert_eq!(
                once(verb, &t.0, SHORT, |_| panic!("ran"), &mut out, &mut err),
                75
            );
            assert_eq!(
                (out.len(), String::from_utf8(err).unwrap()),
                (0, "Something else is running in Push Catalog.\n".into())
            );
        }
    }

    #[test]
    fn no_lock_to_be_had_ends_with_1() {
        let t = Folder::new();
        let file = t.0.join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(
            once(
                Verb::Resume,
                &file,
                SHORT,
                |_| panic!("ran"),
                &mut Vec::new(),
                &mut Vec::new()
            ),
            1
        );
        let seen = log::SEEN.lock().unwrap();
        assert!(
            seen.iter()
                .any(|l| l.starts_with("resume: ") && l.contains(file.to_str().unwrap())),
            "{seen:?}"
        );
    }

    // lock_test.go, TestRememberAtStartSkipsQuietly
    #[test]
    fn remember_at_the_start_does_not_wait() {
        let t = Folder::new();
        let held = lock::take(&t.0, Duration::ZERO).unwrap();
        let start = std::time::Instant::now();
        remember(&t.0, |_| panic!("ran"));
        assert!(start.elapsed() < Duration::from_secs(1), "waited");
        drop(held);

        let t = Folder::new();
        let ran = Cell::new(false);
        remember(&t.0, |say| {
            ran.set(true);
            say(&format!("error: {}", t.0.display()));
            Err(())
        });
        assert!(ran.get());
        let seen = log::SEEN.lock().unwrap();
        let mine: Vec<_> = seen
            .iter()
            .filter(|l| l.contains(t.0.to_str().unwrap()))
            .collect();
        assert_eq!(mine, [&format!("remember: error: {}", t.0.display())]);
    }

    #[test]
    fn remember_at_the_start_logs_what_went_well_too() {
        let t = Folder::new();
        remember(&t.0, |say| {
            say(&format!("error: {}", t.0.display()));
            Ok(())
        });
        let seen = log::SEEN.lock().unwrap();
        assert!(seen.contains(&format!("remember: error: {}", t.0.display())));
    }

    #[test]
    fn a_panic_ends_with_1() {
        let t = Folder::new();
        let mut out = Vec::new();
        let work = |say: Say| -> Result<(), ()> {
            say(">> a: on");
            panic!("asked for")
        };
        assert_eq!(
            once(Verb::Repair, &t.0, SHORT, work, &mut out, &mut Vec::new()),
            1
        );
        let bug = "error: Push Catalog has a bug here, see its log\n";
        assert_eq!(String::from_utf8(out).unwrap(), format!(">> a: on\n{bug}"));
        remember(&t.0, |_| panic!("asked for")); // daemon goes on
        lock::take(&t.0, Duration::from_secs(5)).expect("lock is free again");
    }

    #[test]
    fn wrong_flags_and_configs_end() {
        let run = |args: &[&str]| run(&args.iter().map(OsString::from).collect::<Vec<_>>());
        assert_eq!(run(&["-version"]), 0);
        assert_eq!(run(&["-h"]), 0);
        assert_eq!(run(&["-x"]), 2);
        assert_eq!(run(&["word"]), 2);
        assert_eq!(run(&["-repair", "-suspend"]), 1);
        let t = Folder::new();
        let file = t.0.join("hack.json");
        std::fs::write(&file, "broken").unwrap();
        assert_eq!(run(&["-config", file.to_str().unwrap()]), 1);
    }
}
