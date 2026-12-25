//! With the real `Download`. The test is the server.

use super::super::helper::Tools;
use super::super::job::tests::{Bench, sum};
use super::super::job::{Order, run};
use super::super::store::tests::shop::tree;
use super::*;
use crate::link::Wanted as Asked;
use crate::run::Stop;
use crate::tests::part::Part;
use std::io::Write;
use std::sync::Mutex;
use std::thread;

const DATA: &[u8] = b"the file";

/// The other side of one download.
struct Server(Asked);

impl Server {
    fn sends(mut self, data: &[u8], error: &str) {
        self.0.to.write_all(data).unwrap();
        self.says(error);
    }

    fn says(self, error: &str) {
        let word = match error {
            "" => Ok(()),
            error => Err(error.into()),
        };
        self.0.word.send(word).unwrap();
    }
}

/// Downloads one file of 8 bytes. Gives what was told on the way too.
fn fetch(
    sha256: &str,
    stop: &Stop,
    go: impl FnOnce(Server) + Send,
) -> (Result<(), String>, Vec<u64>) {
    let (bench, part) = (Bench::new(), Part::new());
    let told = Mutex::new(Vec::new());
    let done = thread::scope(|all| {
        all.spawn(|| {
            let asked = part.asked();
            assert_eq!((&*asked.url, asked.size), ("https://a/b", 8));
            go(Server(asked));
        });
        let order = Order {
            tools: Tools {
                source: Box::new(part.app.link.clone()),
                ..bench.tools(stop)
            },
            ..bench.order(stop)
        };
        run(order, None, |work| {
            let folder = work.store.in_tmp(&work.job.dir)?;
            let wanted = Wanted {
                url: "https://a/b",
                sha256,
                size: 8,
            };
            let tell = |n| told.lock().unwrap().push(n);
            let done = work.fetch(wanted, &folder, "f".as_ref(), tell);
            let path = work.job.dir.join("f");
            match &done {
                Ok(()) => assert_eq!(std::fs::read(path).unwrap(), DATA),
                Err(_) => assert_eq!(tree(&work.job.dir), ["work"]),
            }
            done
        })
    });
    (done.map(drop), told.into_inner().unwrap())
}

/// With the right hash of the 8 bytes.
fn fetched(go: impl FnOnce(Server) + Send) -> Result<(), String> {
    fetch(&sum(DATA), &Stop::default(), go).0
}

#[test]
fn exactly_the_file() {
    assert_eq!(fetched(|go| go.sends(DATA, "")), Ok(()));
    let want = "the download ended early, at 7 of 8 bytes";
    assert_eq!(fetched(|go| go.sends(&DATA[..7], "")), Err(want.into()));
    let want = "the file changed: it has more than 8 bytes";
    assert_eq!(fetched(|go| go.sends(b"the file!", "")), Err(want.into()));
    let (done, _) = fetch(&sum(b"x"), &Stop::default(), |go| go.sends(DATA, ""));
    let want = "the file is not the one we tested (wrong SHA-256)";
    assert_eq!(done, Err(want.into()));
}

#[test]
fn trouble_of_the_server_is_on_the_page() {
    let why = "the server answered 404 Not Found";
    assert_eq!(fetched(|go| go.says(why)), Err(why.into()));
    // all bytes came, and still
    assert_eq!(fetched(|go| go.sends(DATA, why)), Err(why.into()));
}

#[test]
fn a_stop_closes_the_socket() {
    let stop = Stop::default();
    let (done, _) = fetch(&sum(DATA), &stop, |mut go| {
        go.0.to.write_all(b"the").unwrap();
        thread::sleep(Duration::from_millis(100));
        go.0.to
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let start = Instant::now();
        stop.stop();
        assert_eq!(go.0.to.read(&mut [0]).unwrap(), 0);
        assert!(start.elapsed() < Duration::from_millis(200));
    });
    assert_eq!(done, Err("stopped".into()));
}

#[test]
fn tells_how_far_it_is() {
    let (done, told) = fetch(&sum(DATA), &Stop::default(), |mut go| {
        for b in DATA {
            go.0.to.write_all(&[*b]).unwrap();
            thread::sleep(Duration::from_millis(100));
        }
        go.says("");
    });
    assert_eq!(done, Ok(()));
    assert!(
        (1..=3).contains(&told.len()) && told.is_sorted(),
        "{told:?}"
    );
}

/// 60 s without a byte, in tests 1.
#[test]
fn silence_ends_it() {
    let start = Instant::now();
    let done = fetched(|mut go| {
        go.0.to.write_all(b"the").unwrap();
        assert_eq!(go.0.to.read(&mut [0]).unwrap(), 0); // we have closed it
    });
    assert!(done.is_err(), "{done:?}");
    assert!(start.elapsed() < Duration::from_secs(20));
    assert_eq!(done, Err("no data came for too long".into()));
}
