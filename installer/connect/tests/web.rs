//! Pairing with a made-up Push.
use push_connect::{Code, Error, Keys, Pairing};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};

/// Answers one request after the other: status, more headers. Gives what was asked.
fn push(answers: &'static [(&'static str, &'static str)]) -> (String, Receiver<String>) {
    let port = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = port.local_addr().unwrap().to_string();
    let (to, asked) = channel();
    std::thread::spawn(move || {
        for (status, headers) in answers {
            let mut from = BufReader::new(port.accept().unwrap().0);
            let (mut all, mut length) = (String::new(), 0);
            loop {
                let at = all.len();
                from.read_line(&mut all).unwrap();
                let line = all[at..].to_lowercase();
                if let Some(n) = line.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            from.read_exact(&mut body).unwrap();
            to.send(all + &String::from_utf8(body).unwrap()).unwrap();
            write!(
                from.get_mut(),
                "HTTP/1.1 {status}\r\n{headers}Connection: close\r\nContent-Length: 2\r\n\r\n{{}}"
            )
            .unwrap();
        }
    });
    (host, asked)
}

#[test]
fn pairs() {
    let (host, asked) = push(&[
        ("401 Unauthorized", ""),
        ("200 OK", "Set-Cookie: session=old; Path=/\r\n"),
        ("401 Unauthorized", "X-Retries-Left: 2\r\n"),
        (
            "200 OK",
            "Set-Cookie: session=a=b; Secure; HttpOnly; Domain=push.local\r\n",
        ),
        ("200 OK", ""),
        ("200 OK", ""),
    ]);
    let mut push = Pairing::new(&host);
    assert_eq!(push.allowed(), Ok(false));
    push.ask().unwrap();
    assert_eq!(push.answer("111111"), Ok(Code::Wrong(Some(2))));
    assert_eq!(push.answer("no\" }"), Ok(Code::Wrong(None))); // not sent
    assert_eq!(push.answer(" 123 456\n"), Ok(Code::Right));
    assert_eq!(push.allowed(), Ok(true));
    assert_eq!(push.add_key("ssh-ed25519 AAAA us\n"), Ok(true));
    let asked: Vec<_> = asked.iter().collect();
    let begins = |n: usize, what: &str| assert!(asked[n].starts_with(what), "{}", asked[n]);
    begins(0, "POST /api/v1/access-allowed ");
    begins(1, "POST /api/v1/challenge ");
    begins(3, "POST /api/v1/challenge-response ");
    assert!(
        asked[3].ends_with("\r\n\r\n{ \"secret\": \"123456\" }"),
        "{}",
        asked[3]
    );
    begins(5, "POST /api/v1/add-ssh-key ");
    let key = "\r\nContent-Disposition: form-data; name=\"key\"\r\n\r\nssh-ed25519 AAAA us\r\n--";
    assert!(
        asked[5].contains(key) && asked[5].contains("session=a=b\r\n"),
        "{}",
        asked[5]
    );
}

#[test]
fn says_no() {
    let (host, _asked) = push(&[
        ("429 Too Many Requests", ""),
        ("401 Unauthorized", ""),
        ("500 Internal Server Error", ""),
        ("302 Found", "Location: http://example.invalid/\r\n"),
    ]);
    let mut push = Pairing::new(&host);
    assert_eq!(push.answer("1"), Ok(Code::Locked));
    assert_eq!(push.add_key("k"), Err(Error::NotPaired));
    assert_eq!(push.add_key("k"), Ok(false));
    assert!(matches!(push.allowed(), Err(Error::NotAPush(_))));
    let nobody = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
    assert_eq!(Pairing::new(&nobody).allowed(), Err(Error::NotFound));
}

#[test]
fn keeps_its_key() {
    let dir = std::env::temp_dir().join(format!("push-connect-key-{}", std::process::id()));
    let first = Keys::open(&dir, "us").unwrap().public().unwrap();
    assert!(
        first.starts_with("ssh-ed25519 ") && first.ends_with(" us"),
        "{first}"
    );
    assert_eq!(Keys::open(&dir, "other").unwrap().public().unwrap(), first);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            dir.join("key").metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    std::fs::write(dir.join("key"), "broken").unwrap();
    assert!(matches!(Keys::open(&dir, "us"), Err(Error::Folder(_)))); // never a new one over it
    std::fs::remove_dir_all(dir).unwrap();
}
