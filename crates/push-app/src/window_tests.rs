//! The line to Push Manager's part for windows, against a made-up Push Manager on a free port of this computer.

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

const WAIT: Duration = Duration::from_secs(5);

/// What was asked: the first line, the head, the body.
type Asked = (String, String, String);

/// Answers each request with the next of `says`, status and body. All over one connection.
fn manager(says: Vec<(u16, &'static str)>) -> (SocketAddr, Receiver<Asked>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let (tx, rx) = channel();
    thread::spawn(move || {
        let mut r = BufReader::new(l.accept().unwrap().0);
        for (status, body) in says {
            let (mut first, mut head, mut n) = (String::new(), String::new(), 0);
            r.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(v) = line.strip_prefix("Content-Length: ") {
                    n = v.trim().parse().unwrap();
                }
                head += &line;
            }
            let mut asked = vec![0; n];
            r.read_exact(&mut asked).unwrap();
            let asked = String::from_utf8(asked).unwrap();
            tx.send((first.trim_end().into(), head, asked)).unwrap();
            let n = body.len();
            let answer = format!("HTTP/1.1 {status} X\r\nContent-Length: {n}\r\n\r\n{body}");
            r.get_mut().write_all(answer.as_bytes()).unwrap();
        }
        thread::sleep(WAIT);
    });
    (addr, rx)
}

#[test]
fn opens_the_window_of_the_plugin_that_is_selected() {
    let (addr, asked) = manager(vec![
        (
            200,
            r#"{"window":"3-9f","bundle":"Vital.vst3","over":true}"#,
        ),
        (200, r#"{"error":"NO WINDOW\nThe plugin is in a rack"}"#),
        (409, "the screen is not this app's for a plugin's window"),
        (500, "oops"),
        (200, "{}"),
    ]);
    let mut host = Host::at(addr, "view");
    let window = Opened::Window {
        window: "3-9f".into(),
        bundle: "Vital.vst3".into(),
        over: true,
    };
    assert_eq!(host.open().unwrap(), window);
    let (first, head, body) = asked.recv_timeout(WAIT).unwrap();
    assert_eq!(first, "POST /api/window/open HTTP/1.1");
    assert!(head.contains("X-Push-Hack-App: view\r\n"), "{head}");
    assert_eq!(body, "{}");
    let no = Opened::No("NO WINDOW\nThe plugin is in a rack".into());
    assert_eq!(host.open().unwrap(), no);
    assert_eq!(host.open().unwrap(), Opened::NotOurs);
    assert!(host.open().is_err());
    assert!(host.open().is_err(), "neither a window nor a reason");
}

#[test]
fn tells_the_lines_and_reads_how_the_window_is() {
    let open = r#"{"phase":"open","step":4,"error":"","width":1190,"height":740,"over":true,"rests":false,
        "look":[30,12],"picture":{"path":"/proc/71/fd/9","device":25,"inode":4411}}"#;
    let (addr, asked) = manager(vec![
        (200, open),
        (200, r#"{"phase":"starts","width":0,"height":0}"#),
        (
            200,
            r#"{"phase":"open","rests":true,"width":-4,"height":"x","look":7,"picture":{"path":"/proc/71/fd/9"}}"#,
        ),
        (
            200,
            r#"{"phase":"ended","error":"WINDOW CLOSED\nSerum 2 has ended"}"#,
        ),
        (200, "no JSON at all"),
        (409, "not shown"),
        (404, "an older Push Manager"),
    ]);
    let mut host = Host::at(addr, "view");
    let said = host.tell("3-9f", "at 10 20\ndown 1\n").unwrap().unwrap();
    let (first, _, body) = asked.recv_timeout(WAIT).unwrap();
    assert_eq!(first, "POST /api/window/tell HTTP/1.1");
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        body,
        json!({"window": "3-9f", "lines": "at 10 20\ndown 1\n"})
    );
    let picture = Picture {
        path: "/proc/71/fd/9".into(),
        device: 25,
        inode: 4411,
    };
    let want = Said {
        phase: Phase::Open,
        rests: false,
        size: (1190, 740),
        over: true,
        look: Some((30, 12)),
        error: String::new(),
        picture: Some(picture),
    };
    assert_eq!(said, want);
    let nothing = Said {
        phase: Phase::Starts,
        rests: false,
        size: (0, 0),
        over: false,
        look: None,
        error: String::new(),
        picture: None,
    };
    assert_eq!(host.tell("3-9f", "").unwrap().unwrap(), nothing);
    // what makes no sense is nothing: no size below 0, no place of one number, no picture without its file
    let rests = Said {
        phase: Phase::Open,
        rests: true,
        ..nothing.clone()
    };
    assert_eq!(host.tell("3-9f", "").unwrap().unwrap(), rests);
    let ended = Said {
        phase: Phase::Ended,
        error: "WINDOW CLOSED\nSerum 2 has ended".into(),
        ..nothing.clone()
    };
    assert_eq!(host.tell("3-9f", "").unwrap().unwrap(), ended);
    let ended = Said {
        phase: Phase::Ended,
        ..nothing
    };
    assert_eq!(host.tell("3-9f", "").unwrap().unwrap(), ended);
    assert_eq!(host.tell("3-9f", "").unwrap(), None, "not ours any more");
    assert!(host.tell("3-9f", "").is_err());
}

#[test]
fn says_that_nobody_looks_at_the_window() {
    let (addr, asked) = manager(vec![(200, r#"{"ok":true}"#), (409, "not shown")]);
    let mut host = Host::at(addr, "view");
    host.rest("3-9f").unwrap();
    let (first, _, body) = asked.recv_timeout(WAIT).unwrap();
    assert_eq!(first, "POST /api/window/rest HTTP/1.1");
    assert_eq!(body, r#"{"window":"3-9f"}"#);
    assert!(host.rest("3-9f").is_err());
}

/// A file of its own for each test, as large as a picture.
fn file(name: &str) -> (PathBuf, File) {
    let path = std::env::temp_dir().join(format!("push-app-window-{}-{name}", std::process::id()));
    let file = File::create(&path).unwrap();
    file.set_len(strip::SIZE).unwrap();
    (path, file)
}

fn picture_of(path: &std::path::Path, file: &File) -> Picture {
    let is = file.metadata().unwrap();
    Picture {
        path: path.to_str().unwrap().into(),
        device: is.dev(),
        inode: is.ino(),
    }
}

#[test]
fn the_picture_is_opened_only_while_it_is_that_file() {
    let (path, file) = file("that");
    let picture = picture_of(&path, &file);
    let opened = picture.open().expect("the file that was said");
    assert_eq!(opened.metadata().unwrap().ino(), picture.inode);
    assert_eq!(strip::head(&opened), None, "empty: no picture yet");
    // another file has that name now
    let (other, _keep) = self::file("other");
    let wrong = Picture {
        path: other.to_str().unwrap().into(),
        ..picture.clone()
    };
    assert!(wrong.open().is_none());
    let wrong = Picture {
        device: picture.device + 1,
        ..picture.clone()
    };
    assert!(wrong.open().is_none());
    // not a whole picture
    file.set_len(strip::SIZE - 1).unwrap();
    assert!(picture.open().is_none());
    file.set_len(strip::SIZE).unwrap();
    assert!(picture.open().is_some());
    // a folder, and nothing at all
    let folder = std::env::temp_dir();
    let is = fs::metadata(&folder).unwrap();
    let wrong = Picture {
        path: folder.to_str().unwrap().into(),
        device: is.dev(),
        inode: is.ino(),
    };
    assert!(wrong.open().is_none());
    fs::remove_file(&path).unwrap();
    fs::remove_file(&other).unwrap();
    assert!(picture.open().is_none());
}

/// As on the Push: the file has no name any more, and is reached through the process that has it open.
#[cfg(target_os = "linux")]
#[test]
fn a_picture_without_a_name_is_read_through_the_process_that_has_it() {
    use std::os::fd::AsRawFd;
    let (path, _) = file("no-name");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    fs::remove_file(&path).unwrap();
    let head = strip::Head {
        count: 4,
        zoom: 100,
        width: 800,
        height: 600,
        ..strip::Head::default()
    };
    strip::show(&file, head, &vec![7; strip::PIXELS]).unwrap();
    let through = format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd());
    let picture = picture_of(std::path::Path::new(&through), &file);
    let opened = picture.open().expect("the file of that process");
    let mut pixels = Vec::new();
    assert_eq!(strip::read(&opened, &mut pixels), Some(head));
    assert_eq!(pixels, vec![7; strip::PIXELS]);
    // we can only read it
    assert!(strip::tell(&opened, head).is_err());
}
