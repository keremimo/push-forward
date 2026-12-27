//! One gate for all routes: a page of another web site cannot change anything, and cannot read files.
//! Other port = other site, also on the same Push. Hacks and curl send no Origin and no Sec-Fetch-Site:
//! they pass. And no page under a foreign name for this Push: names.rs.

use crate::folders::answer;
use crate::names;
use crate::web::Refused;
use axum::Router;
use axum::extract::Request;
use axum::http::header::{HOST, HeaderName, HeaderValue, ORIGIN, USER_AGENT, VARY};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};

/// Routes that act on GET too: old hacks may use it. A new route that acts asks for POST.
const GET_ACTS: [&str; 5] = [
    "/api/delete",
    "/api/unmount",
    "/api/live/play",
    "/api/live/stop",
    "/api/surface/session", // new session throws out the app's own
];

/// Files, the password of the hotspot, and the address of a support report: who has that can take the
/// report. All other GET routes stay open to every page.
const PRIVATE: [&str; 5] = [
    "/api/roots",
    "/api/list",
    "/api/download",
    "/api/stats",
    "/api/report",
];

const ANY: &str = "GET, POST, DELETE, OPTIONS";
const ALLOW: HeaderName = HeaderName::from_static("access-control-allow-origin");
const METHODS: HeaderName = HeaderName::from_static("access-control-allow-methods");
const HEADERS: HeaderName = HeaderName::from_static("access-control-allow-headers");
const POLICY: HeaderName = HeaderName::from_static("cross-origin-resource-policy");
const SNIFF: HeaderName = HeaderName::from_static("x-content-type-options");

/// For an answer without data that `gate` does not see: pages of hacks may read its status.
pub fn everybody(mut answer: Response) -> Response {
    let out = answer.headers_mut();
    out.insert(ALLOW, HeaderValue::from_static("*"));
    out.insert(METHODS, HeaderValue::from_static(ANY));
    out.insert(HEADERS, HeaderValue::from_static("Content-Type"));
    answer
}

/// Around all routes.
pub fn gate(routes: Router) -> Router {
    routes.layer(from_fn(async |request: Request, next: Next| {
        // %6c is an l for the router too
        let path = crate::query::unescaped(request.uri().path().as_bytes(), false);
        let path = path.unwrap_or_default();
        let is = |all: &[&str]| all.iter().any(|p| p.as_bytes() == path);
        let (method, headers) = (request.method(), request.headers());
        let host = text(headers, HOST);
        if names::foreign_name(text(headers, USER_AGENT), host) {
            let why = names::refusal(names::port(host));
            return (StatusCode::FORBIDDEN, why + "\n").into_response(); // a person reads it
        }
        let acts = is(&GET_ACTS) && matches!(method, &Method::GET | &Method::HEAD);
        let refused = cross_site(method, headers)
            || acts && text(headers, USER_AGENT).starts_with("Mozilla/");
        let (allow, methods) = match is(&PRIVATE) {
            true => (own(headers), "GET, OPTIONS"),
            false => (Ok(Some(HeaderValue::from_static("*"))), ANY),
        };
        let mut answer = match &allow {
            Err(()) => foreign(),
            Ok(_) if method == Method::OPTIONS => StatusCode::NO_CONTENT.into_response(),
            Ok(_) if refused => foreign(),
            Ok(_) => next.run(request).await,
        };
        let out = answer.headers_mut();
        if is(&PRIVATE) {
            // <img> of a foreign page looks like curl here. These two tell the browser to drop it
            out.insert(VARY, HeaderValue::from_static("Origin"));
            out.insert(POLICY, HeaderValue::from_static("same-site"));
            out.insert(SNIFF, HeaderValue::from_static("nosniff"));
        }
        if let Ok(Some(allow)) = allow {
            out.insert(ALLOW, allow);
            out.insert(METHODS, HeaderValue::from_static(methods));
            out.insert(HEADERS, HeaderValue::from_static("Content-Type"));
        }
        answer
    }))
}

fn foreign() -> Response {
    let text = "This request comes from another web site.";
    answer(Err(Refused::new(StatusCode::FORBIDDEN, text)))
}

fn text(headers: &HeaderMap, name: HeaderName) -> &str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

fn site(headers: &HeaderMap) -> &str {
    text(headers, HeaderName::from_static("sec-fetch-site"))
}

/// Same rule as Go's http.CrossOriginProtection.
fn cross_site(method: &Method, headers: &HeaderMap) -> bool {
    if [Method::GET, Method::HEAD, Method::OPTIONS].contains(method) {
        return false;
    }
    match site(headers) {
        "" => {} // old browser, or address without https: Origin decides
        "same-origin" | "none" => return false,
        _ => return true,
    }
    let host = text(headers, HOST);
    let same =
        |(scheme, site): (&str, &str)| !scheme.is_empty() && !host.is_empty() && site == host;
    headers.contains_key(ORIGIN) && !text(headers, ORIGIN).split_once("://").is_some_and(same)
}

/// May this page read? No browser, our own page, and the page of a hack on this Push may: same host,
/// other port. Gives the Origin to allow. Not the page of a plugin: its texts can be from anywhere.
fn own(headers: &HeaderMap) -> Result<Option<HeaderValue>, ()> {
    let Some(origin) = headers.get(ORIGIN).filter(|o| !o.is_empty()) else {
        return if site(headers) == "cross-site" {
            Err(())
        } else {
            Ok(None)
        };
    };
    let from = text(headers, ORIGIN);
    let from = from
        .strip_prefix("http://")
        .or_else(|| from.strip_prefix("https://"));
    let (from, to) = (name(from.unwrap_or_default()), name(text(headers, HOST)));
    let is_plugin =
        text(headers, ORIGIN).ends_with(&format!(":{}", crate::plugins::window::web::PORT));
    match !to.is_empty() && from.eq_ignore_ascii_case(to) && !is_plugin {
        true => Ok(Some(origin.clone())),
        false => Err(()),
    }
}

/// Of host:port or [host]:port. "": something else is in it.
fn name(site: &str) -> &str {
    let (name, port) = match site.find(']') {
        Some(end) => site.split_at(end + 1),
        None => site.split_at(site.find(':').unwrap_or(site.len())),
    };
    let is_port = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit()));
    if is_port && !name.contains(['/', '@', '?', '#', '%']) {
        name
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::part::Part;
    use axum::body::{Body, Bytes};
    use axum::http::Request;
    use axum::routing::any;

    const HOME: &str = "push.local:7701";
    const BROWSER: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36";

    /// 200: the route ran.
    fn send(
        method: &str,
        path: &str,
        host: &str,
        headers: &[(&str, &str)],
    ) -> axum::http::Response<Bytes> {
        let routes = Router::new().fallback(any(|| async { "ran" }));
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", host);
        for (name, value) in headers.iter().filter(|(_, value)| !value.is_empty()) {
            request = request.header(*name, *value);
        }
        Part::ask(gate(routes), request.body(Body::empty()).unwrap())
    }

    #[test]
    fn another_site_changes_nothing() {
        for (method, path) in [
            ("POST", "/api/vst3"),
            ("DELETE", "/api/delete?path=/data/x"),
            ("PUT", "/api/live/plugin-folders"),
            ("POST", "/api/update/apply"),
            ("POST", "/api/route/of/tomorrow"),
        ] {
            for headers in [
                &[("origin", "https://evil.example")][..],
                &[
                    ("origin", "https://evil.example"),
                    ("sec-fetch-site", "cross-site"),
                ],
                &[("origin", "null")],
                &[("origin", "http://push.local:7702")],
                &[
                    ("origin", "http://push.local:7711"),
                    ("sec-fetch-site", "same-site"),
                ],
            ] {
                let answer = send(method, path, HOME, headers);
                assert_eq!(answer.status(), 403, "{method} {path} {headers:?}");
                let text =
                    "{\"error\":\"This request comes from another web site.\",\"ok\":false}\n";
                assert_eq!(answer.body(), text);
            }
            for headers in [
                &[
                    ("origin", "http://push.local:7701"),
                    ("user-agent", BROWSER),
                ][..],
                &[
                    ("origin", "http://push.local:7701"),
                    ("sec-fetch-site", "same-origin"),
                ],
                &[],
                &[
                    ("x-push-hack-app", "stacks"),
                    ("user-agent", "Go-http-client/1.1"),
                ],
            ] {
                assert_eq!(
                    send(method, path, HOME, headers).status(),
                    200,
                    "{method} {path} {headers:?}"
                );
            }
        }
    }

    #[test]
    fn a_foreign_name_gets_nothing() {
        for (method, path) in [("GET", "/"), ("GET", "/api/list"), ("POST", "/api/vst3")] {
            let by = |host, agent| send(method, path, host, &[("user-agent", agent)]);
            let answer = by("evil.example:7701", BROWSER);
            assert_eq!(answer.status(), 403, "{method} {path}");
            assert!(!answer.headers().contains_key(ALLOW));
            let text = String::from_utf8_lossy(answer.body());
            assert!(text.contains("http://push.local:7701"), "{text}");
            assert_eq!(by("evil.example:7701", "curl/8.7.1").status(), 200);
            assert_eq!(by("192.168.1.5:7701", BROWSER).status(), 200);
        }
    }

    #[test]
    fn a_picture_of_a_foreign_page_cannot_act() {
        for path in GET_ACTS {
            for method in ["GET", "HEAD"] {
                let by = |agent| send(method, path, HOME, &[("user-agent", agent)]).status();
                assert!(
                    by(BROWSER) == 403 && by("Go-http-client/1.1") == 200,
                    "{method} {path}"
                );
            }
        }
        for path in ["/", "/api/status", "/api/vst3", "/api/surface"] {
            let headers = [
                ("user-agent", BROWSER),
                ("origin", "http://push.local:7711"),
            ];
            let answer = send("GET", path, HOME, &headers);
            assert!(answer.status() == 200 && answer.headers()[ALLOW] == "*");
        }
    }

    #[test]
    fn a_foreign_page_cannot_read_files() {
        for (host, origin, site, ok) in [
            (HOME, "", "", true), // curl, hack, own page and its links
            (HOME, "", "same-origin", true),
            (HOME, "", "none", true),
            (HOME, "", "same-site", true),
            (HOME, "http://push.local:7711", "", true),
            (HOME, "http://push.local", "", true),
            (HOME, "http://push.local:7711", "same-site", true),
            ("Push.Local:7701", "http://push.local:7711", "", true),
            ("push.local", "http://push.local:7711", "", true),
            ("192.168.1.5:7701", "http://192.168.1.5:7711", "", true),
            ("[fe80::1]:7701", "http://[fe80::1]:7711", "", true),
            ("[fe80::1]", "http://[fe80::1]:7711", "", true),
            (HOME, "", "cross-site", false), // <img>, form, link of a foreign page
            (HOME, "null", "", false),
            (HOME, "https://evil.example", "", false),
            (HOME, "https://evil.example", "same-origin", false),
            (HOME, "http://evil.local:7701", "", false),
            (HOME, "http://push.local.evil.example", "", false),
            (HOME, "http://push.local@evil.example", "", false),
            (HOME, "http://192.168.1.5:7711", "", false), // same Push, other name
            (HOME, "chrome-extension://push.local", "", false),
            (HOME, "file://", "", false),
            (HOME, "http://", "", false),
            (HOME, "%", "", false),
            ("[fe80::1]:7701", "http://[fe80::2]:7711", "", false),
            ("", "http://", "", false),
        ] {
            for path in PRIVATE.into_iter().chain(["/api/%6cist?path=/data"]) {
                for method in ["GET", "HEAD", "OPTIONS"] {
                    let headers = [
                        ("user-agent", BROWSER),
                        ("origin", origin),
                        ("sec-fetch-site", site),
                    ];
                    let answer = send(method, path, host, &headers);
                    let want = match (ok, method) {
                        (false, _) => 403,
                        (_, "OPTIONS") => 204,
                        _ => 200,
                    };
                    assert_eq!(
                        answer.status(),
                        want,
                        "{method} {path} {host} {origin} {site}"
                    );
                    let get = |name| {
                        answer
                            .headers()
                            .get(name)
                            .map_or("", |v: &HeaderValue| v.to_str().unwrap())
                    };
                    assert_eq!(get(ALLOW), if ok { origin } else { "" });
                    assert_eq!(
                        [get(VARY), get(POLICY), get(SNIFF)],
                        ["Origin", "same-site", "nosniff"]
                    );
                }
            }
        }
        // changing stays closed to the page of a hack
        let headers = [("origin", "http://push.local:7711")];
        assert_eq!(send("POST", "/api/list", HOME, &headers).status(), 403);
    }
}
