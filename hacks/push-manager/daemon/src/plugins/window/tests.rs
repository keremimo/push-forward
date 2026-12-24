use super::*;
use crate::tests::part::Part;

fn windows(part: &Part) -> Arc<Windows> {
    Windows::new(&part.owner, Live::new(part.owner.clone()))
}

fn with_pin(all: &Windows, digits: &str) {
    all.all().pin = Some(Pin {
        digits: digits.into(),
        plugin: "A.vst3".into(),
        until: Instant::now() + PIN,
    });
}

#[test]
fn a_pin_can_be_guessed_five_times() {
    let part = Part::new();
    let all = windows(&part);
    let store = Store::open(
        &part.owner.paths,
        Vec::new(),
        &part.app.link,
        part.app.steps(),
    );
    let store = store.unwrap();
    let open = |plugin: &str, pin: &str| all.open(&store, [plugin.into(), pin.into()]);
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
        assert!(open("A.vst3", "").unwrap_err().text.contains("not the PIN"));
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
    let mut session = Session::new("A.vst3".into());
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
use crate::link::Asks;
