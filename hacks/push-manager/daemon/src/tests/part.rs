//! For tests of one module, in this process: an `App` and an `Owner` with the real turns. No server: call
//! the functions, or `Part::ask` a router. Downloads come from the test.
#![allow(dead_code)] // each test uses its part

use super::go::{Folder, hello, until};
use crate::link::{Hello, Link, Wanted};
use crate::owner::Owner;
use crate::turns::Turns;
use crate::web::App;
use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::http::{Request, Response};
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use serde_json::{Value, json};
use std::fs;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Each has its own folder, so they can run side by side. All paths of the slice are below it, their
/// folders are there: p, vst3, library, configs, racks, push-display.
pub struct Part {
    pub app: Arc<App>,
    /// Its start is done.
    pub owner: Owner,
    pub folder: Folder,
    pub turns: Turns,
    asked: Mutex<Receiver<Wanted>>,
    newest: Arc<Mutex<Vec<String>>>,
}

impl Part {
    pub fn new() -> Part {
        Part::with(|_| {})
    }

    /// `change` gets the settings.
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
        let link = Link::here(&hello);
        let (turns, asked) = link.played();
        let newest = Arc::<Mutex<Vec<String>>>::default();
        let to = newest.clone();
        link.on_newest(move |names| {
            lock(&to).extend_from_slice(names);
            Ok(())
        });
        let app = Arc::new(App::for_tests(hello, link, tmp));
        let owner = Owner::new(&app).unwrap();
        owner.started(Ok(()));
        Part {
            app,
            owner,
            folder,
            turns,
            asked: Mutex::new(asked),
            newest,
        }
    }

    /// Asks a router, without a connection. Not from async code.
    pub fn ask(router: Router, request: Request<Body>) -> Response<Bytes> {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        runtime.enable_all().build().unwrap().block_on(async {
            let answer = TowerToHyperService::new(router).call(request).await;
            let (head, body) = answer.unwrap().into_parts();
            Response::from_parts(head, to_bytes(body, usize::MAX).await.unwrap())
        })
    }

    /// The next download, within 5 s.
    #[track_caller]
    pub fn asked(&self) -> Wanted {
        let next = lock(&self.asked).recv_timeout(Duration::from_secs(5));
        next.expect("no download")
    }

    /// Waits until these turns began and ended, in this order, and no others.
    #[track_caller]
    pub fn took(&self, turns: &[&str]) {
        until(&format!("{turns:?}"), || {
            self.turns.log().len() >= turns.len()
        });
        assert_eq!(*self.turns.log(), turns);
    }

    /// Plugins that Live loaded for the first time.
    pub fn newest(&self) -> Vec<String> {
        lock(&self.newest).clone()
    }

    /// The program ends. The functions of `App::at_end` run, the process stays.
    pub fn end(&self) {
        self.app.link.close();
        self.app.run_ends();
    }
}

#[test]
fn asks_a_router_while_quiet_ends() {
    use crate::web::work;
    use axum::routing::post;
    let part = Part::with(|hello| hello["quiet"] = json!(true));
    let app = part.app.clone();
    let quiet = async move |body: String| work(move || Ok(format!("{body} {}", app.quiet()))).await;
    let router = Router::new().route("/quiet", post(quiet));
    let ask = || {
        let request = Request::post("/quiet").body("is it".into()).unwrap();
        let answer = Part::ask(router.clone(), request);
        assert_eq!(answer.status(), 200);
        String::from_utf8(answer.into_body().to_vec()).unwrap()
    };
    assert_eq!(ask(), "is it true");
    part.app.set_quiet(false);
    assert_eq!(ask(), "is it false");
}

fn lock<T>(all: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    all.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Only a link, for what needs no `App`.
pub fn link() -> Link {
    let hello: Value = serde_json::from_str(&hello(std::path::Path::new("/tmp"), false)).unwrap();
    Link::here(&Hello::read(&hello["hello"]).unwrap())
}
