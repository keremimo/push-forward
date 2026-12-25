use super::*;
use crate::link::Asks;
use crate::tests::part::Part;

fn windows(part: &Part) -> Arc<Windows> {
    Windows::new(&part.owner, Live::new(part.owner.clone()))
}

fn with_pin(all: &Windows, digits: &str) {
    all.all().pin = Some(Pin {
        ask: "mine".into(),
        digits: digits.into(),
        plugin: "A.vst3".into(),
        until: Instant::now() + PIN,
    });
}

pub fn store(part: &Part) -> Arc<Store> {
    Store::open(
        &part.owner.paths,
        Vec::new(),
        &part.app.link,
        part.app.steps(),
    )
    .unwrap()
}

#[test]
fn a_right_pin_is_asked_once() {
    let part = Part::new();
    let all = windows(&part);
    let store = store(&part);
    let bundle = part.owner.paths.vst3.join("A.vst3/Contents/x86_64-linux");
    std::fs::create_dir_all(bundle).unwrap();
    let open = |pin: &str, secret: Option<&str>| {
        all.open(
            &store,
            ["A.vst3".into(), pin.into(), "".into(), "".into()],
            secret,
        )
    };
    assert!(open("", None).is_err());
    assert!(open("", Some(&"0".repeat(64))).is_err());
    assert_eq!(all.all().wrong, 0);
    with_pin(&all, "123456");
    let (_, secret) = open("123 456", None).unwrap();
    let secret = secret.unwrap();
    let (session, again) = open("", Some(&secret)).unwrap();
    assert_eq!(again.as_ref(), Some(&secret));
    // our own window stays, the one of another browser does not
    let session = session["session"].as_str().unwrap().to_owned();
    all.forget(&store, [session.clone()]).unwrap();
    assert!(all.mine(&session, |_| ()).is_ok());
    assert!(open("", Some(&secret)).is_err());
    all.forget(&store, ["".into()]).unwrap();
    assert!(all.mine(&session, |_| ()).is_err());
}

#[test]
fn a_pin_can_be_guessed_five_times() {
    let part = Part::new();
    let all = windows(&part);
    let store = store(&part);
    let open = |plugin: &str, pin: &str| {
        all.open(
            &store,
            [plugin.into(), pin.into(), "".into(), "".into()],
            None,
        )
    };
    assert!(
        open("A.vst3", "123456")
            .unwrap_err()
            .text
            .contains("too old")
    );
    with_pin(&all, "123456");
    assert!(
        open("B.vst3", "123456")
            .unwrap_err()
            .text
            .contains("too old")
    );
    for _ in 1..TRIES {
        assert!(
            open("A.vst3", "1")
                .unwrap_err()
                .text
                .contains("not the PIN")
        );
    }
    assert!(
        open("A.vst3", "123457")
            .unwrap_err()
            .text
            .contains("Too many")
    );
    // the right one comes too late
    assert!(open("A.vst3", "123456").is_err());
    assert!(all.all().session.is_none());
}

#[test]
fn a_token_is_for_one_socket_and_a_secret_for_one_page() {
    let part = Part::new();
    let all = windows(&part);
    let mut session = Session::new("A.vst3".into(), None);
    session.phase = Phase::Open;
    let secret = session.secret.clone();
    all.all().session = Some(session);
    assert!(all.mine("", |_| ()).is_err());
    assert!(all.mine(&secret[1..], |_| ()).is_err());
    assert!(
        all.mine(&secret, |s| s.token =
            Some(("t".into(), Instant::now() + TOKEN)))
            .is_ok()
    );
    let asks = Asks {
        host: "push".into(),
        origin: "http://push".into(),
        key: String::new(),
        token: "wrong".into(),
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut page = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    socket::serve(&all, &asks, listener.accept().unwrap().0);
    let mut said = String::new();
    std::io::Read::read_to_string(&mut page, &mut said).unwrap();
    assert!(said.starts_with("HTTP/1.1 403"), "{said}");
    assert!(all.all().session.as_ref().unwrap().token.is_none());
}

#[test]
fn only_the_page_of_a_window_gets_an_address() {
    let part = Part::new();
    let (all, store) = (windows(&part), store(&part));
    let mut session = Session::new("A.vst3".into(), None);
    session.page = Some(pages::Page::new(3, "https://a.example/?t=secret".into()));
    let secret = session.secret.clone();
    let everybody = session.json();
    assert_eq!(everybody["page"], 3);
    assert!(!everybody.to_string().contains("a.example"));
    all.all().session = Some(session);
    assert!(all.page(&store, ["".into()]).is_err());
    assert!(all.page_done(&store, ["".into()]).is_err());
    let page = all.page(&store, [secret.clone()]).unwrap();
    assert_eq!(page["address"], "https://a.example/?t=secret");
    all.page_done(&store, [secret.clone()]).unwrap();
    assert!(all.page(&store, [secret]).unwrap()["address"].is_null());
}

#[test]
fn the_app_hears_only_on_the_push_where_a_plugin_waits() {
    use axum::body::Body;
    let part = Part::new();
    let all = windows(&part);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let input = std::os::fd::OwnedFd::from(listener);
    let mut plugin = std::process::Command::new("sleep");
    plugin.arg("60").env("PUSH_TEST", format!("sign-in-{port}"));
    let mut plugin = plugin.stdin(input).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let mut session = Session::new("A.vst3".into(), None);
    session.phase = Phase::Open;
    session.mark = format!("PUSH_TEST=sign-in-{port}").into_bytes();
    let address = format!("https://a.example/?t=secret&r=http://localhost:{port}/");
    session.page = Some(pages::Page::new(1, address));
    let secret = session.secret.clone();
    all.all().session = Some(session);

    let page = |all: &Arc<Windows>| all.page(&store(&part), [secret.clone()]).unwrap();
    let now = page(&all);
    assert_eq!(
        (&now["port"], &now["waits"], &now["app"]),
        (&json!(port), &json!(true), &json!(false))
    );
    let ask = |from: Option<&str>| {
        let mut request = axum::http::Request::builder().uri("/api/plugins/window/sign-in");
        if let Some(from) = from {
            let from = from.parse().unwrap();
            request = request.extension(Ends { to: from, from });
        }
        let answer = Part::ask(
            all.clone().router(|| None),
            request.body(Body::empty()).unwrap(),
        );
        (
            answer.status(),
            String::from_utf8_lossy(answer.body()).into_owned(),
        )
    };
    for other in [None, Some("192.168.1.5"), Some("::ffff:192.168.1.5")] {
        assert_eq!(ask(other).0, StatusCode::FORBIDDEN);
    }
    assert_eq!(page(&all)["app"], false);
    for here in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
        let (status, said) = ask(Some(here));
        assert_eq!(status, StatusCode::OK);
        let said: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(
            said,
            json!({ "plugin": "A", "port": port, "at": "127.0.0.1" })
        );
    }
    assert_eq!(page(&all)["app"], true);
    plugin.kill().unwrap();
    plugin.wait().unwrap();
    let said: Value = serde_json::from_str(&ask(Some("127.0.0.1")).1).unwrap();
    assert_eq!(said, json!({ "plugin": null, "port": null, "at": null }));
}

#[test]
fn an_answer_goes_only_to_the_plugin_of_the_window() {
    let part = Part::new();
    let (all, store) = (windows(&part), store(&part));
    let mut session = Session::new("A.vst3".into(), None);
    session.phase = Phase::Open;
    session.mark = b"PUSH_TEST=nobody has this".to_vec();
    let secret = session.secret.clone();
    all.all().session = Some(session);
    // somebody listens there, but it is not the plugin
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let to = format!("http://{}/cb", listener.local_addr().unwrap());
    let status = |secret: &str, to: &str| {
        let answer = all.answer(&store, [secret.into(), to.into()]);
        answer.unwrap_err().status
    };
    assert_eq!(status("", &to), StatusCode::FORBIDDEN);
    assert_eq!(status(&secret, &to), StatusCode::CONFLICT);
    assert_eq!(
        status(&secret, "http://localhost:7701/"),
        StatusCode::CONFLICT
    );
    assert_eq!(
        status(&secret, "http://a.example:80/"),
        StatusCode::BAD_REQUEST
    );
    assert!(listener.accept().is_err());
}

#[test]
fn only_devices_of_this_live_in_their_order() {
    let top = std::env::temp_dir().join(format!("window-devices-{}", std::process::id()));
    fs::create_dir_all(&top).unwrap();
    for name in [
        "link-7-10.sock",
        "link-7-2.sock",
        "link-77-0.sock",
        "link-7-x.sock",
    ] {
        fs::write(top.join(name), "").unwrap();
    }
    let numbers = |live| -> Vec<u32> {
        let all = devices_in(&top, live).into_iter();
        all.map(|(number, _)| number).collect()
    };
    assert_eq!(numbers(Some(7)), [2, 10]);
    assert!(numbers(None).is_empty());
    fs::remove_dir_all(&top).unwrap();
}

#[test]
fn the_room_of_a_page() {
    let room = Room::read("2614 1464.5 2").unwrap();
    assert_eq!(room.text(), "2560 1464 2.000");
    for bad in ["", "1", "1 2", "a b c", "NaN 5 1", "-1 5 1", "9 9 0"] {
        assert_eq!(Room::read(bad), None, "{bad}");
    }
}

#[test]
fn a_windows_plugin_has_a_window_with_wine() {
    let part = Part::new();
    let store = store(&part);
    let bundle = part.owner.paths.vst3.join("Win.vst3/Contents");
    std::fs::create_dir_all(bundle.join("x86_64-linux")).unwrap();
    std::fs::write(bundle.join(crate::plugins::windows::MARK), "").unwrap();
    let e = store.can_open("Win.vst3").unwrap_err();
    assert_eq!(e.status, StatusCode::NOT_FOUND);
    let wine = home(&part.owner.paths).with_file_name("windows-plugins");
    for path in ["runtime/bin/wine", "runtime/yabridge", "prefix/drive_c"] {
        std::fs::create_dir_all(wine.join(path)).unwrap();
    }
    assert!(store.can_open("Win.vst3").is_ok());
    assert!(store.can_open("Other.vst3").is_err());
}
