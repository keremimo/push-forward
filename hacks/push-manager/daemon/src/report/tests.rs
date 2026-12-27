use super::*;
use crate::tests::part::Part;
use axum::body::{Body, Bytes};
use axum::http::{Request, Response};
use std::net::Ipv6Addr;
use std::process::Command;

struct World {
    part: Part,
    all: Arc<Reports>,
    root: PathBuf,
}

fn world(addresses: fn() -> Vec<String>) -> World {
    let part = Part::new();
    let root = fs::canonicalize(&part.folder.0).unwrap().join("root");
    let at = At {
        root: root.clone(),
        setup: root.join("setup"),
        addresses,
    };
    let all = Arc::new(Reports {
        app: part.app.clone(),
        at,
        now: Mutex::default(),
        turn: tokio::sync::Mutex::default(),
    });
    World { part, all, root }
}

impl World {
    fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// `from`: the address of the Push that the browser came to. None: from the Push itself.
    fn ask(&self, method: &str, path: &str, from: Option<IpAddr>) -> Response<Bytes> {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(from) = from {
            let to = "192.168.1.50".parse().unwrap();
            request = request.extension(Ends { to, from });
        }
        Part::ask(
            routes_of(self.all.clone()),
            request.body(Body::empty()).unwrap(),
        )
    }

    fn json(&self, method: &str, path: &str, from: Option<IpAddr>) -> Value {
        let answer = self.ask(method, path, from);
        assert_eq!(answer.status(), 200, "{path}");
        serde_json::from_slice(answer.body()).unwrap()
    }
}

/// Names of all files, then the text of all of them.
fn unzip(zip: &Path) -> (Vec<String>, String) {
    let code = "import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    assert z.testzip() is None
    print(' '.join(z.namelist()))
    for n in z.namelist(): print('== ' + n + '\\n' + z.read(n).decode())";
    let out = Command::new("python3")
        .args(["-I", "-c", code])
        .arg(zip)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let (names, rest) = text.split_once('\n').unwrap();
    (
        names.split(' ').map(str::to_owned).collect(),
        rest.to_owned(),
    )
}

fn text_of(answer: &Response<Bytes>) -> String {
    String::from_utf8_lossy(answer.body()).into_owned()
}

#[test]
fn a_report_is_made_and_a_phone_can_take_it() {
    let w = world(|| vec!["wlan0: 10.1.2.3".into()]);
    let lines = [
        "2026/12/27 10:00:00Z GET /api/stats 1ms",
        "copied /run/media/STICK/loop.wav",
        "Set \"My Secret Song\" was saved",
        "ssid HomeNet joined",
        "serial 1234567",
        "hook /data/push-hack/hacks/push-display/push_hook.so is fine",
    ];
    w.write("data/push-hack/logs/push-manager.log", &lines.join("\n"));
    w.write("data/push-hack/logs/push-hook.log", "browser: waiting\n");
    w.write(
        "data/push-hack/logs/pung.log",
        "an add-on wrote AddOnWords\n",
    );
    w.write(
        "data/push-hack/hacks/push-manager/hack.json",
        r#"{"version": "1.0.0", "name": "Push Manager"}"#,
    );
    w.write(
        "data/push-hack/hacks/riffs/hack.json",
        r#"{"version": "0.3.1", "description": "RiffWords"}"#,
    );
    w.write(
        "data/push-hack/hacks/odd name/hack.json",
        r#"{"version": "9"}"#,
    );
    // not this list: Prepare keeps it, and on most Pushes it is empty
    w.write("data/push-hack/enabled-hacks", "riffs\n");
    w.write("etc/init.d/push-hack-push-manager", "#!/bin/sh\n");
    w.write("etc/os-release", "VERSION_ID=\"1.0-v3.23\"\n");

    assert_eq!(w.json("GET", "/api/report", None), json!({ "id": "" }));
    assert_eq!(w.ask("GET", "/r/0123456789ab", None).status(), 404);

    let ours: IpAddr = "192.168.1.23".parse().unwrap();
    let made = w.json("POST", "/api/report", Some(ours));
    let id = made["id"].as_str().unwrap();
    assert!(
        id.len() == 12 && id.chars().all(|c| "0123456789abcdef".contains(c)),
        "{id}"
    );
    assert_eq!(made["name"], format!("{}-report-{id}.zip", brand::SLUG));
    assert_eq!(made["path"], format!("/api/report/{id}.zip"));
    assert_eq!(made["short"], format!("/r/{id}"));
    // the address this browser came to: a phone beside it reaches the same one
    assert_eq!(made["link"], format!("http://192.168.1.23:7701/r/{id}"));
    assert!(made["minutes"] == 59 || made["minutes"] == 60, "{made}");
    assert_eq!(w.json("GET", "/api/report", Some(ours)), made);
    // from the Push itself, and over IPv6: the first address of the Push
    for from in [
        None,
        Some(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        Some("fe80::1".parse().unwrap()),
    ] {
        assert_eq!(
            w.json("GET", "/api/report", from)["link"],
            format!("http://10.1.2.3:7701/r/{id}")
        );
    }
    let mapped: IpAddr = "::ffff:192.168.1.23".parse().unwrap();
    assert_eq!(
        w.json("GET", "/api/report", Some(mapped))["link"],
        made["link"]
    );

    let file = w.ask("GET", made["path"].as_str().unwrap(), None);
    assert_eq!(file.status(), 200);
    assert_eq!(file.headers()["content-type"], "application/zip");
    let save = format!("attachment; filename=\"{}-report-{id}.zip\"", brand::SLUG);
    assert_eq!(file.headers()["content-disposition"], *save);
    assert_eq!(file.body().len() as u64, made["size"].as_u64().unwrap());
    // as a code says it
    for path in [format!("/r/{id}"), format!("/R/{}", id.to_uppercase())] {
        let short = w.ask("GET", &path, None);
        assert_eq!(
            (short.status(), short.body()),
            (file.status(), file.body()),
            "{path}"
        );
    }
    let zip = w.root.join("report.zip");
    fs::write(&zip, file.body()).unwrap();
    let (names, text) = unzip(&zip);
    assert_eq!(
        names,
        [
            "report.txt",
            "add-ons.txt",
            "logs/push-manager.log",
            "logs/push-hook.log"
        ]
    );
    for bad in [
        "Secret",
        "STICK",
        "HomeNet",
        "1234567",
        "AddOnWords",
        "RiffWords",
        "odd name",
    ] {
        assert!(!text.contains(bad), "{bad}: {text}");
    }
    for good in [
        "AbletonOS: 3.23",
        "== add-ons.txt\npush-manager 1.0.0, service yes, runs no\nriffs 0.3.1, service no, runs no\n",
        "== logs/push-manager.log\n2026/12/27 10:00:00Z GET /api/stats 1ms\n",
        "push_hook.so is fine",
        "browser: waiting",
    ] {
        assert!(text.contains(good), "{good}: {text}");
    }

    let picture = w.ask("GET", &format!("/api/report/{id}.svg"), Some(ours));
    assert_eq!(picture.status(), 200);
    assert_eq!(picture.headers()["content-type"], "image/svg+xml");
    let want = Code::of(&format!("HTTP://192.168.1.23:7701/R/{}", id.to_uppercase()));
    assert_eq!(text_of(&picture), want.unwrap().svg());

    for path in [
        "/api/report/000000000000.zip",
        "/r/000000000000",
        "/api/report/x",
        &format!("/api/report/{id}.png"),
    ] {
        let answer = w.ask("GET", path, None);
        assert_eq!(
            (answer.status(), text_of(&answer).trim()),
            (StatusCode::NOT_FOUND, GONE),
            "{path}"
        );
    }
    for (method, path) in [
        ("PUT", "/api/report".to_owned()),
        ("POST", format!("/r/{id}")),
        ("DELETE", format!("/api/report/{id}.zip")),
    ] {
        assert_eq!(w.ask(method, &path, None).status(), 405, "{method} {path}");
    }

    // after an hour it is gone, and its address too
    let old = w.all.now().unwrap();
    let old = Made {
        id: old.id.clone(),
        zip: old.zip.clone(),
        until: Instant::now(),
    };
    *w.all.now.lock().unwrap() = Some(Arc::new(old));
    assert_eq!(w.ask("GET", &format!("/r/{id}"), None).status(), 404);
    assert_eq!(w.json("GET", "/api/report", None), json!({ "id": "" }));
    assert!(w.all.now.lock().unwrap().is_none());
    drop(w.part);
}

#[test]
fn a_push_in_no_network_has_no_link() {
    let w = world(Vec::new);
    let made = w.json("POST", "/api/report", None);
    let id = made["id"].as_str().unwrap();
    assert_eq!(made["link"], "");
    // the file is still there for the browser that asked
    assert_eq!(
        w.ask("GET", &format!("/api/report/{id}.zip"), None)
            .status(),
        200
    );
    let picture = w.ask("GET", &format!("/api/report/{id}.svg"), None);
    assert_eq!(
        (picture.status(), text_of(&picture).trim()),
        (StatusCode::SERVICE_UNAVAILABLE, NO_ADDRESS)
    );
    // a new one takes its place
    let next = w.json("POST", "/api/report", None);
    assert_ne!(next["id"], made["id"]);
    assert_eq!(w.ask("GET", &format!("/r/{id}"), None).status(), 404);
}

#[test]
fn only_the_end_of_a_long_log_and_no_half_line() {
    let w = world(Vec::new);
    let line = "0123456789 a line of the log\n";
    let many = (LOG as usize / line.len()) + 50;
    w.write("big.log", &format!("first{}", line.repeat(many)));
    let text = log(&w.root.join("big.log"));
    assert!(text.len() as u64 <= LOG && text.len() as u64 > LOG - 2 * line.len() as u64);
    assert!(
        text.lines().all(|l| l == line.trim_end()),
        "{}",
        &text[..80]
    );
    w.write("small.log", "one\ntwo\n");
    assert_eq!(log(&w.root.join("small.log")), "one\ntwo\n");
    assert_eq!(log(&w.root.join("none.log")), "");
}

#[test]
fn an_address_of_the_push_is_ipv4_without_the_name_of_its_network() {
    assert_eq!(ip("wlan0: 192.168.1.23"), Some("192.168.1.23"));
    assert_eq!(ip("10.0.0.2"), Some("10.0.0.2"));
    assert_eq!(ip("wlan0: fe80::1"), None);
    assert_eq!(ip("wlan0: <b>"), None);
}
