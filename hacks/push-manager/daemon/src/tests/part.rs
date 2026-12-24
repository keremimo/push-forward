//! For tests of one module, in this process: an `App` and an `Owner` with the real link, and the end
//! of Go to play with. No server: call the functions, or `oneshot` a router.
#![allow(dead_code)] // each test uses its part

use super::go::{Folder, hello, receive_on, send_on, until};
use crate::link::{Hello, Link};
use crate::owner::Owner;
use crate::web::App;
use rustix::net::{Shutdown, shutdown};
use serde_json::{Value, json};
use std::fs;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

/// Each has its own folder, so they can run side by side. All paths of the slice are below it, their
/// folders are there: p, vst3, library, configs, racks, push-display. Go does nothing by itself.
pub struct Part {
    pub app: Arc<App>,
    /// Its start is done.
    pub owner: Owner,
    pub folder: Folder,
    go: Arc<OwnedFd>,
    heard: Arc<Mutex<Vec<String>>>,
}

impl Part {
    pub fn new() -> Part {
        Part::with(|_| {})
    }

    /// `change` gets what Go says in hello.
    pub fn with(change: impl FnOnce(&mut Value)) -> Part {
        let folder = Folder::new();
        let top = fs::canonicalize(&folder.0).unwrap();
        for name in ["p", "vst3", "library", "configs", "racks", "push-display"] {
            fs::create_dir(top.join(name)).unwrap();
        }
        let mut hello: Value = serde_json::from_str(&hello(&top, false)).unwrap();
        let hello = &mut hello["hello"];
        hello["owns"] = json!(["plugins"]);
        hello["plugins"] = json!({
            "dir": top.join("p"),
            "vst3": top.join("vst3"),
            "library": top.join("library"),
            "configs": top.join("configs"),
            "database": top.join("plugins.db"),
            "folders": top.join("plugin-folders.json"),
            "racks": top.join("racks"),
            "push_display": top.join("push-display"),
            "backup": top.join("backup/Preferences.cfg.bak"),
            "marker": top.join("p/live-stopped"),
        });
        change(hello);
        let hello = Hello::read(hello).unwrap();
        let (tmp, _) = crate::tmp::take(&top, Duration::ZERO).unwrap();
        let (link, go) = Link::for_tests();
        let ears = link.clone();
        thread::spawn(move || ears.listen(|_| {}));
        let app = Arc::new(App::for_tests(hello, link, tmp));
        let owner = Owner::new(&app).unwrap();
        owner.started(Ok(()));
        Part {
            app,
            owner,
            folder,
            go: Arc::new(go),
            heard: Arc::default(),
        }
    }

    pub fn send(&self, text: &str) {
        send_on(&self.go, text.as_bytes(), &[]);
    }

    /// Next message, without its descriptor. None: closed, or nothing in 5 s.
    pub fn receive(&self) -> Option<String> {
        receive_on(&self.go).map(|(text, _)| text)
    }

    /// The next message is this one. Gives its descriptors.
    #[track_caller]
    pub fn want(&self, text: &str) -> Vec<OwnedFd> {
        let (got, with) = receive_on(&self.go).expect("no message");
        assert_eq!(got, text);
        with
    }

    /// From now on Go says yes to each turn. Not together with `receive` and `want`: ask `said`.
    pub fn agree(&self) {
        let (go, heard) = (self.go.clone(), self.heard.clone());
        thread::spawn(move || {
            loop {
                let Some((text, _)) = receive_on(&go) else {
                    if Arc::strong_count(&go) == 1 {
                        return; // the test is over
                    }
                    continue;
                };
                let message: Value = serde_json::from_str(&text).unwrap();
                lock(&heard).push(text);
                if let Some(n) = message["turn"]["n"].as_u64() {
                    let yes = json!({ "turn": { "n": n, "refused": "" } });
                    send_on(&go, yes.to_string().as_bytes(), &[]);
                }
            }
        });
    }

    /// Waits until Go has heard this, after `agree`.
    #[track_caller]
    pub fn said(&self, text: &str) {
        until(text, || lock(&self.heard).iter().any(|t| t == text));
    }

    /// All that Go has heard, after `agree`.
    pub fn heard(&self) -> Vec<String> {
        lock(&self.heard).clone()
    }

    /// Go ends. The functions of `App::at_end` run, the process stays.
    pub fn end(&self) {
        let _ = shutdown(&self.go, Shutdown::Both);
        until("closed", || !self.app.link.open());
        self.app.run_ends();
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = shutdown(&self.go, Shutdown::Both); // ends both threads
    }
}

fn lock<T>(all: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    all.lock().unwrap_or_else(PoisonError::into_inner)
}
