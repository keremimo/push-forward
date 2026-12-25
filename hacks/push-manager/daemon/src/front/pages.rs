//! The page itself, noVNC, pictures of Push's own browser, /api/status.

use super::{Front, file, nothing};
use crate::brand;
use crate::files::drives::{Drives, Names, work_on};
use crate::web::{App, Refused};
use axum::Router;
use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use axum::http::{HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use rustix::fs::{Mode, OFlags, open};
use serde_json::json;
use std::fs::File;
use std::path::{Component, Path};
use std::sync::{Arc, LazyLock};

/// Pictures that hacks and our page show too. Read-only.
const IMAGES: &str = "/opt/push3/products/push3/assets/Images";

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "application/javascript; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";

static INDEX: LazyLock<String> =
    LazyLock::new(|| filled(include_str!("../../../src/ui/index.html")));
static SCRIPT: LazyLock<String> = LazyLock::new(|| filled(include_str!("../../../src/ui/app.js")));
static ABOUT: LazyLock<String> =
    LazyLock::new(|| filled(include_str!("../../../src/ui/about.html")));
/// Made by scripts/third-party.sh.
const THIRD_PARTY: &str = include_str!("../../../../../THIRD-PARTY.txt");

/// Name and addresses in our pages. brand.env allows nothing in them that HTML or a JS text would read.
fn filled(page: &str) -> String {
    let license = include_str!("../../../../../LICENSE");
    page.replace("{{NAME}}", brand::NAME)
        .replace("{{HOME_URL}}", brand::HOME_URL)
        .replace("{{HELP_URL}}", brand::HELP_URL)
        .replace("{{VERSION}}", brand::VERSION)
        .replace("{{LICENSE}}", &license.replace('<', "&lt;"))
}

// NOVNC: name below novnc/, and its text. As it came, see ui/novnc/README.md
include!(concat!(env!("OUT_DIR"), "/novnc.rs"));

pub fn routes(app: &Arc<App>, front: Front) -> Router {
    let app = app.clone();
    let page = |kind, text: &'static str| any(async move || embedded(kind, text));
    Router::new()
        .route("/", page(HTML, &INDEX))
        .route(
            "/app.css",
            page(CSS, include_str!("../../../src/ui/app.css")),
        )
        .route("/app.js", page(JS, &SCRIPT))
        .route("/about", page(HTML, &ABOUT))
        .route("/about/third-party.txt", page(TEXT, THIRD_PARTY))
        .route("/novnc", any(to_novnc))
        .route("/novnc/{*path}", any(novnc))
        .route(
            "/api/assets/{*path}",
            any(async |r| images(Path::new(IMAGES), r).await),
        )
        .route("/api/status", any(async move || status(&app, &front)))
}

fn embedded(kind: &'static str, text: &'static str) -> Response {
    ([(CONTENT_TYPE, kind), (CACHE_CONTROL, "no-store")], text).into_response()
}

async fn to_novnc(request: Request<Body>) -> Response {
    let query = request.uri().query().map(|q| format!("?{q}"));
    let to = format!("/novnc/{}", query.unwrap_or_default());
    (StatusCode::TEMPORARY_REDIRECT, [(LOCATION, to)]).into_response()
}

async fn novnc(request: Request<Body>) -> Response {
    let name = request
        .uri()
        .path()
        .strip_prefix("/novnc/")
        .unwrap_or_default();
    match NOVNC.binary_search_by_key(&name, |(name, _)| name) {
        Ok(at) => embedded(if name.ends_with(".js") { JS } else { TEXT }, NOVNC[at].1),
        Err(_) => nothing().into_response(),
    }
}

async fn images(top: &'static Path, request: Request<Body>) -> Result<Response, Refused> {
    let path = request
        .uri()
        .path()
        .strip_prefix("/api/assets/")
        .unwrap_or_default();
    let path = crate::query::unescaped(path.as_bytes(), false).ok_or_else(nothing)?;
    let path = String::from_utf8(path).map_err(|_| nothing())?;
    // `front::tidy` has no ".." left. Twice is better
    let plain = |part| matches!(part, Component::Normal(_));
    if !Path::new(&path).components().all(plain) {
        return Err(nothing());
    }
    let (drives, names) = (Drives::default(), Names::default());
    let look = move || {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let file = open(top.join(&path), flags, Mode::empty()).map_err(|_| nothing())?;
        let file = File::from(file);
        if !file.metadata().is_ok_and(|about| about.is_file()) {
            return Err(nothing());
        }
        file::Opened::new(file, path.as_bytes()).map_err(|_| nothing())
    };
    let found = work_on(&drives, &names, look).await?;
    let mut answer = found.answer(request.method(), request.headers(), drives, names);
    let long = HeaderValue::from_static("public, max-age=86400");
    answer.headers_mut().insert(CACHE_CONTROL, long);
    Ok(answer)
}

/// The updater of all versions reads hack_version.
fn status(app: &App, front: &Front) -> Response {
    let slices = [
        "files", "live", "picture", "plugins", "presets", "screen", "updates",
    ];
    let parts: serde_json::Map<_, _> = slices
        .map(|name| (name.to_owned(), json!("rust")))
        .into_iter()
        .collect();
    crate::system::json_answer(&json!({
        "status": "ok",
        "name": app.hello.name,
        "version": front.version,
        "hack_version": brand::VERSION,
        "port": front.port,
        "read_only": app.hello.read_only,
        "allowed_roots": app.hello.roots,
        "parts": parts,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::part::Part;

    #[test]
    fn the_page_and_its_files() {
        let part = Part::new();
        let front = Front {
            version: "0.1.0".into(),
            port: 7701,
        };
        let get = |path: &str| {
            let request = Request::get(path).body(Body::empty()).unwrap();
            Part::ask(routes(&part.app, front.clone()), request)
        };
        for (path, kind) in [
            ("/", HTML),
            ("/app.js", JS),
            ("/app.css", CSS),
            ("/about", HTML),
            ("/about/third-party.txt", TEXT),
            ("/novnc/core/rfb.js", JS),
            ("/novnc/LICENSE.txt", TEXT),
        ] {
            let answer = get(path);
            assert_eq!(answer.status(), 200, "{path}");
            assert_eq!(answer.headers()["content-type"], kind);
            assert_eq!(answer.headers()["cache-control"], "no-store");
            assert!(answer.body().len() > 100);
            let left = answer.body().windows(2).any(|two| two == b"{{");
            assert!(
                !left || path.contains("novnc") || path.ends_with(".txt"),
                "{path}"
            );
        }
        assert_eq!(get("/novnc/core").status(), 404);
        assert_eq!(get("/api/assets/none.png").status(), 404);
        let status: serde_json::Value = serde_json::from_slice(get("/api/status").body()).unwrap();
        assert_eq!(status["hack_version"], "dev");
        assert_eq!(status["parts"]["screen"], "rust");
        assert_eq!(
            (&status["version"], &status["port"]),
            (&json!("0.1.0"), &json!(7701))
        );
    }
}
